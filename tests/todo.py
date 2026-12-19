"""Run a local ACP implementation and review in a disposable Git repository."""
import json
import os
from pathlib import Path
import subprocess
import select
import sys
import tempfile

root = Path(__file__).resolve().parents[1]
binary = Path(os.environ.get("BACKMUX_TEST_BIN", root / "backmux-test")).resolve()
fake = [sys.executable, str(root / "tests/fake_acp_agent.py")]


def cli(*args, ok=True):
    r = subprocess.run([binary, *args], text=True, capture_output=True, timeout=40)
    assert (r.returncode == 0) == ok, (args, r.returncode, r.stdout[:600], r.stderr[:600])
    return r.stdout


def api(name, **args):
    result = json.loads(cli("api", name, json.dumps(args)))
    assert result["status"] == "ok", result
    return result["data"]


def approve(title):
    issue = api("todo.create", title=title)["issue"]["id"]
    cli("todo", "investigate", str(issue), "A repeatable example")
    cli("todo", "propose", str(issue), "Preserve the complete request")
    cli("todo", "approve", str(issue), "1")
    return issue


def test():
    subprocess.run(["git", "init", "-q"], check=True)
    subprocess.run(["git", "-c", "user.name=Test", "-c", "user.email=test@example.org",
                    "commit", "-qm", "initial", "--allow-empty"], check=True)
    assert api("todo.status")["issues"] == []
    result=json.loads(cli("api","todo.run",json.dumps(dict(all=True,command=fake)),ok=False))
    assert result["error"]["code"]=="missing_workflow_file"
    cli("todo", "init")
    cli("todo", "init", ok=False)
    a = approve("Reproduce the problem")
    b = approve("Check the fix")
    cli("todo", "block", str(b), str(a))
    assert api("issue.show", id=b)["blocked_by"] == [a]
    issue=api("todo.show", id=b)["normalized"]
    assert issue["id"] == str(b) and issue["native_ref"]["id"] == b
    assert not issue["dispatchable"] and issue["priority"] == 3
    assert issue["blocked_by"][0]["identifier"] == f"BM-{a}"
    assert issue == api("todo.preview", id=b)["issue"]
    rows = api("todo.status")["issues"]
    assert [r["next_action"] for r in rows] == ["ready", "blocked"], rows
    assert "Reproduce" in cli("todo")
    prompt = api("todo.preview", id=a)["prompt"]
    assert "Current status: approved" in prompt
    assert "Preserve the complete request" in prompt and "## Codex Workpad" in prompt
    assert "linear_graphql" not in prompt and "Follow-up context" not in prompt
    assert "Follow-up context" in api("todo.preview", id=a, attempt=1)["prompt"]
    assert api("script.run", source="todo.status()['issues'][0]['id']")["value"] == a
    rid = api("request.id")["id"]
    request = dict(id=rid, method="todo.create", arguments={"title": "Finding"})
    script = dict(source='request.submit(id=inputs["id"])', inputs={"id": rid},
                  requests=[request], allow=["request.submit"])
    assert api("script.run", **script)["value"]["issue"]["title"] == "Finding"
    cli("api", "script.run", json.dumps(script), ok=False)
    assert api("request.read", id=rid)["result"]["data"]["issue"]["id"] == 3
    bundle = api("todo.skills", skills_dir=".example/skills")
    assert bundle["roots"] == [".agents/skills", ".claude/skills", ".example/skills"]
    assert len(bundle["skills"]) == 7
    assert api("script.run", source="len(todo.skills()['skills'])")["value"] == 7
    assert "backmux-todo/SKILL.md" in cli("todo", "skills")
    cli("todo", "deploy", str(b), ok=False)
    cli("todo", "deploy", str(a), "--skills-dir", "../escape/skills", ok=False)
    cli("todo", "deploy", str(a), "--skills-dir", ".git/skills", ok=False)
    deploy_id = api("request.id")["id"]
    deploy = dict(id=deploy_id, method="todo.deploy", arguments=dict(id=a, skills_dir=".example/skills"))
    deployed = api("script.run", source='request.submit(id=inputs["id"])',
                   inputs={"id": deploy_id}, allow=["request.submit"], requests=[deploy])["value"]
    receipt = api("request.read", id=deploy_id)["result"]
    assert receipt["data"]["workspace"] == deployed["workspace"]
    checkout = Path(deployed["workspace"])
    assert checkout != Path.cwd() and not Path(".agents").exists()
    for skill in bundle["skills"]:
        source = root / "third_party/symphony/.codex/skills" / skill["source"] / "SKILL.md"
        assert source.is_file() and skill["content"] != source.read_text()
        assert "OpenAI Symphony" in skill["content"]
        assert "linear_graphql" not in skill["content"] and "mix pr_body" not in skill["content"]
        for prefix in bundle["roots"]:
            target = checkout / prefix / skill["name"]
            assert (target / "SKILL.md").read_text() == skill["content"]
            assert (target / "NOTICE").is_file() and (target / "LICENSE").is_file()
    assert (checkout / ".agents/skills/backmux-land/land_watch.py").is_file()
    assert not subprocess.check_output(["git", "-C", checkout, "status", "--porcelain"])
    local = checkout / ".agents/skills/backmux-todo/SKILL.md"
    original = local.read_text()
    local.write_text("user changes")
    cli("todo", "deploy", str(a), ok=False)
    assert local.read_text() == "user changes"
    local.write_text(original)
    (checkout / ".other").symlink_to(Path.cwd())
    cli("todo", "deploy", str(a), "--skills-dir", ".other/skills", ok=False)
    assert not Path("skills").exists()
    (checkout / ".other").unlink()
    log = Path.cwd() / "discovery.jsonl"
    prompts = Path.cwd() / "prompts.jsonl"
    adapter = fake + ["--skills-log", str(log), "--log", str(prompts), "--context-only"]
    print("Monty bundle, deployment, collision and symlink checks passed", flush=True)
    print("Tracker, approval, dependencies, preview and Monty passed", flush=True)
    run = api("todo.run", all=True, command=adapter, review_command=adapter, jobs=2, max_attempts=1)
    runs = api("todo.runs")["runs"]
    assert run["handoff"] == 1 and run["attempts"] == 2
    first = json.loads(prompts.read_text().splitlines()[0])["prompt"]
    assert any("Current status: in-progress" in block.get("text", "") for block in first)
    sessions = [json.loads(line) for line in log.read_text().splitlines()]
    assert len(sessions) == 2
    for session in sessions:
        assert session["cwd"] == str(checkout), session["cwd"]
        assert len(session["skills"]) == 21
    impl, review = runs
    assert impl["role"] == "implementation" and review["role"] == "review"
    for attempt in runs:
        assert attempt["tokens"]["context_used"] == 42
        for key in ("input_tokens", "output_tokens", "total_tokens"):
            assert attempt["tokens"][key] is None, attempt["tokens"]
    assert impl["workspace"] == review["workspace"] != os.getcwd()
    assert impl["execution"]["process"] != review["execution"]["process"]
    assert impl["session"] and review["session"] and impl["task"] == review["task"]
    assert api("todo.show", id=a)["issue"]["state"] == "in-progress"
    assert api("todo.show", id=b)["issue"]["state"] == "approved"
    assert api("todo.run", all=True, command=fake)["attempts"] == 0
    assert api("todo.runs", limit=1)["next"] == 1
    cli("todo", "retry", str(a))
    Path("WORKFLOW.md").write_text("Check {{ issue.title }} in a slow turn.")
    run = api("todo.run", id=a, command=fake, timeout_ms=250, max_attempts=1)
    assert run["failed"] == 1, run
    assert "deadline" in api("todo.runs", id=a)["runs"][-1]["output"]
    assert api("todo.status")["issues"][0]["next_action"] == "failed"
    cli("todo", "retry", str(a))
    assert api("todo.status")["issues"][0]["next_action"] == "queued"
    cli("todo", "retry", str(a), ok=False)
    fifo = Path.cwd() / "turn"
    os.mkfifo(fifo)
    with os.fdopen(os.open(fifo, os.O_RDWR | os.O_NONBLOCK), "rb") as marker:
        proc = subprocess.Popen([binary, "api", "todo.run", json.dumps(dict(
            all=True, command=fake + ["--log", str(fifo)], watch=True, jobs=1, hooks=True))],
            text=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        try:
            assert select.select([marker], [], [], 10)[0], "watch did not start a turn"
            assert api("todo.status")["supervisor"]["active"]
            cli("todo", "run", "--all", "--command", json.dumps(fake), ok=False)
            assert api("todo.stop")["stop_requested"]
            out, err = proc.communicate(timeout=10)
            assert not proc.returncode and json.loads(out)["data"]["stopped"] == 1, (out, err)
        finally:
            if proc.poll() is None:
                proc.kill()
                proc.wait()
    assert not api("todo.status")["supervisor"]["active"]
    Path("WORKFLOW.md").write_text("{{ issue.unknown }}")
    cli("todo", "preview", str(a), ok=False)
    print("ACP implementation, independent review, timeout, stop and strict workflow passed")
    reload_and_reconcile()
    hooks_and_retry()
    recovery()
    conformance()
    cleanup()
    terminal_reconcile()
    continuation_retry()
    agent_reports()


def agent_reports():
    for report, status, turns in [
        ("TODO_BLOCKED Needs a decision.", "failed", 1),
        ("TODO_CONTINUE Check again.", "handoff", 2),
        ("The example contains TODO_CONTINUE.", "handoff", 1),
        ("TODO_BLOCKEDNESS is a longer word.", "handoff", 1),
    ]:
        issue = approve("Check report routing")
        Path("WORKFLOW.md").write_text("report-test " + report)
        api("todo.run", id=issue, command=fake, max_attempts=1)
        row, = api("todo.runs", id=issue)["runs"]
        assert row["status"] == status and len(row["steps"]) == turns, row
        assert row["steps"][0]["output"] == report, row["steps"]
        if turns == 2:
            assert "continuation turn #2" in row["output"], row
    print("Todo routed the final agent message after progress updates")


def reload_and_reconcile():
    a = approve("Watch first checkout")
    b = approve("Watch next checkout")
    workflow = Path("WORKFLOW.md")
    workflow.write_text("---\nhooks:\n  after_run: echo cancelled >> finished\n---\nslow first workflow")
    fifo = Path.cwd() / "watch"
    os.mkfifo(fifo)
    with os.fdopen(os.open(fifo, os.O_RDWR | os.O_NONBLOCK), "rb") as marker:
        proc = subprocess.Popen([binary, "api", "todo.run", json.dumps(dict(
            all=True, command=fake + ["--log", str(fifo)], watch=True, jobs=1, hooks=True))],
            text=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        try:
            assert select.select([marker], [], [], 10)[0]
            assert b"first workflow" in marker.readline()
            Path("next.md").write_text("slow second workflow")
            Path("next.md").replace(workflow)
            cli("todo", "defer", str(a), "hold this change")
            assert select.select([marker], [], [], 10)[0]
            assert b"second workflow" in marker.readline()
            stopped = api("todo.runs", id=a)["runs"][-1]
            assert stopped["status"] == "stopped" and stopped["steps"][-1]["phase"] == "after_run"
            assert (Path(stopped["workspace"]) / "finished").read_text() == "cancelled\n"
            assert api("todo.runs", id=b)["runs"][-1]["status"] == "running"
            api("todo.stop")
            out, err = proc.communicate(timeout=10)
            assert not proc.returncode and json.loads(out)["data"]["stopped"] == 2, (out, err)
        finally:
            if proc.poll() is None:
                proc.kill()
                proc.wait()
    print("Workflow reload and eligibility cancellation passed", flush=True)


def hooks_and_retry():
    a = approve("Check lifecycle hooks")
    b = approve("Concurrent second checkout")
    Path("WORKFLOW.md").write_text("""---
agent:
  max_retry_backoff_ms: 100
hooks:
  after_create: echo created >> evidence
  before_run: echo "$BACKMUX_TODO_ROLE" >> evidence
  after_run: echo finished >> evidence
  timeout_ms: 5000
---
continue-test""")
    cli("todo", "run", str(a), "--command", json.dumps(fake), ok=False)
    run = api("todo.run", all=True, jobs=2, command=fake, hooks=True, max_attempts=1)
    rows = [api("todo.runs", id=i)["runs"][-1] for i in (a, b)]
    assert run["handoff"] == 2, (run, [(r["output"], r["steps"]) for r in rows])
    assert rows[0]["workspace"] != rows[1]["workspace"]
    for row in rows:
        assert "continuation turn #2" in row["output"], row["output"]
        assert [s["phase"] for s in row["steps"]] == [
            "after_create", "before_run", "turn", "turn", "after_run"]
        assert all(s["status"] == "ok" for s in row["steps"]), row["steps"]
        path = Path(row["workspace"])
        assert (path / "evidence").read_text() == "created\nimplementation\nfinished\n"
        assert (path / ".agents/skills/backmux-debug/SKILL.md").is_file()
    cli("todo", "retry", str(a))
    Path("WORKFLOW.md").write_text("""---
agent:
  max_retry_backoff_ms: 100
hooks:
  after_create: exit 1
  before_run: exit 4
---
test""")
    result = api("todo.run", id=a, hooks=True, command=fake)
    assert result["attempts"] == 2 and result["failed"] == 1, result
    attempts = api("todo.runs", id=a)["runs"][-2:]
    assert [r["status"] for r in attempts] == ["retry", "failed"]
    assert all(r["steps"][0]["phase"] == "before_run" for r in attempts)
    assert all(r["execution"] is None for r in attempts)
    print("Parallel jobs, managed hooks, continuation and bounded retries passed", flush=True)


def conformance():
    flow = Path("WORKFLOW.md")
    id1 = approve("Route by label")
    id2 = approve("Invalid template data")
    id3 = approve("Wrong label")
    cli("todo", "labels", str(id1), " Bug ", "TERMINAL", "bug")
    assert api("todo.show", id=id1)["issue"]["labels"] == ["bug", "terminal"]
    api("todo.update", id=id2, action="labels", labels=["bug", "terminal"])
    flow.write_text("""---
tracker:
  kind: backmux
  required_labels: [" BUG", Terminal]
  provider: {extension: 42}
  active_states: [APPROVED, " In-Progress "]
agent:
  max_concurrent_agents_by_state: {" APPROVED ": 1, bad: nope, ignored: 0}
  max_attempts: 1
polling:
  interval_ms: 500
workspace:
  root: $TODO_TEST_WORKSPACES
acp:
  stall_timeout_ms: 0
  command: """ + json.dumps(fake + ["--todo-usage"]) + """
extra_setting: yes
---
{% if issue.title == "Invalid template data" %}{{ issue.unknown }}{% else %}{{ issue.identifier }}{% endif %}""")
    os.environ["TODO_TEST_WORKSPACES"] = str(Path.home() / "custom")
    settings = api("todo.preview", id=id1)["settings"]
    assert settings["max_concurrent_agents_by_state"] == {"approved": 1}
    assert settings["stall_timeout_ms"] == 0
    result = api("todo.run", all=True, hooks=True)
    assert (result["failed"], result["handoff"]) == (1, 1), result
    run, = api("todo.runs", id=id1)["runs"]
    assert Path(run["workspace"]).parent == Path(os.environ["TODO_TEST_WORKSPACES"])
    assert api("todo.runs", id=id3)["runs"] == []
    cli("todo", "defer", str(id3), "Out of scope")
    assert api("todo.runs", id=id2)["runs"][0]["execution"] is None
    status = api("todo.status")
    assert status["agent_totals"]["total_tokens"] == 100, (status["agent_totals"], run["tokens"])
    assert run["tokens"]["context_used"] == 42
    assert status["rate_limits"]["remaining"] == 9
    assert "BM-" in cli("todo", "preview", "WORKFLOW.md", str(id1))
    for text, code in [("---\n[1,2]\n---\nx","workflow_front_matter_not_a_map"),
                       ("---\nbroken: [\n---\nx","workflow_parse_error"),
                       ("{{ issue.unknown }}","template_render_error"),
                       ("{{ issue.title | bad_filter }}","template_parse_error")]:
        flow.write_text(text)
        error = json.loads(cli("api", "todo.preview", json.dumps(dict(id=id1)), ok=False))["error"]
        assert error["code"] == code, error
    print("Typed workflow errors, label routing, isolated render failures, workspace root and usage passed", flush=True)


def cleanup():
    clean_id = approve("Remove clean checkout")
    changed_id = approve("Keep ignored files")
    commit_id = approve("Keep detached work")
    Path("WORKFLOW.md").write_text("""---
hooks:
  before_remove: exit 6
  after_create: test -d .
---
Check {{ issue.identifier }}""")
    for iid in (clean_id, changed_id, commit_id):
        first = api("todo.deploy", id=iid, hooks=True)
        path = Path(first["workspace"])
        assert api("todo.run", id=iid, command=fake, hooks=True)["handoff"] == 1
        if iid == clean_id:
            clean_path = path
        elif iid == changed_id:
            preserved = path / ".agents/skills/backmux-debug/NOTICE"
            preserved.write_text("preserve a local edit")
        else:
            detached = path
            subprocess.run(["git", "-C", path, "-c", "user.name=Test", "-c", "user.email=test@example.org",
                            "commit", "-qm", "private", "--allow-empty"], check=True)
        cli("todo", "verify", str(iid), "Checked")
        cli("todo", "close", str(iid), "Complete")
    assert api("todo.run", all=True, command=fake, hooks=True)["attempts"] == 0
    assert not clean_path.exists() and preserved.read_text() == "preserve a local edit"
    assert detached.exists()
    snap = api("todo.status")
    by_id = {r["id"]: r for r in snap["workspaces"]}
    assert by_id[changed_id]["status"] == by_id[commit_id]["status"] == "retained"
    assert by_id[clean_id]["status"] == "removed"
    assert [r["status"] for r in snap["lifecycle"] if r["phase"] == "before_remove"] == ["failed"] * 3
    print("Startup cleanup, failed pre-removal hook, ignored files and unmerged history passed")


def terminal_reconcile():
    id1 = approve("Close in flight")
    id2 = approve("Defer in flight")
    flow = Path("WORKFLOW.md")
    flow.write_text("""---
hooks:
  after_run: exit 3
  before_remove: test -d .agents
agent:
  max_concurrent_agents_by_state:
    APPROVED: 1
---
slow reconciliation""")
    fifo = Path.cwd() / "terminal"
    os.mkfifo(fifo)
    with os.fdopen(os.open(fifo, os.O_RDWR | os.O_NONBLOCK), "rb") as marker:
        proc = subprocess.Popen([binary, "api", "todo.run", json.dumps(dict(
            all=True, jobs=2, command=fake + ["--log", str(fifo)], hooks=True))],
            text=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        try:
            assert select.select([marker], [], [], 10)[0]
            marker.readline()
            current = api("todo.status")
            assert len(current["running"]) == 1
            assert current["running"][0]["issue_identifier"] == f"BM-{id1}"
            cli("todo", "wont-fix", str(id1), "No longer needed")
            assert select.select([marker], [], [], 10)[0]
            marker.readline()
            cli("todo", "defer", str(id2), "Wait for evidence")
            out, err = proc.communicate(timeout=10)
            assert not proc.returncode and json.loads(out)["data"]["stopped"] == 2, (out, err)
        finally:
            if proc.poll() is None:
                proc.kill()
                proc.wait()
    for issue, exists in [(id1, False), (id2, True)]:
        run, = api("todo.runs", id=issue)["runs"]
        assert Path(run["workspace"]).exists() == exists
        assert run["steps"][-1]["phase"] == "after_run" and run["steps"][-1]["status"] == "failed"
    print("Live terminal cleanup, nonterminal retention, after_run failure and per-state slots passed")


def continuation_retry():
    iid = approve("Continue in a new session")
    Path("WORKFLOW.md").write_text("---\nagent:\n  max_turns: 1\n  max_attempts: 2\n---\ncontinue-test")
    result = api("todo.run", id=iid, command=fake)
    assert result["attempts"] == 2 and result["failed"] == 1
    first, second = api("todo.runs", id=iid)["runs"]
    assert first["status"] == "continuation"
    assert second["started_ms"] - first["finished_ms"] >= 990
    assert second["workspace"] == first["workspace"]
    assert second["execution"] != first["execution"]
    print("Normal continuation restarted after one second in the same checkout")


def recovery():
    a = approve("Recover interrupted attempt")
    Path("WORKFLOW.md").write_text("slow")
    fifo = Path.cwd() / "recover"
    os.mkfifo(fifo)
    with os.fdopen(os.open(fifo, os.O_RDWR | os.O_NONBLOCK), "rb") as marker:
        proc = subprocess.Popen([binary, "api", "todo.run", json.dumps(dict(
            id=a, command=fake + ["--log", str(fifo)]))], stdout=subprocess.DEVNULL)
        try:
            assert select.select([marker], [], [], 10)[0], "no first prompt"
        finally:
            proc.kill()
            proc.wait()
    assert api("todo.status")["supervisor"]["recovery_needed"]
    assert api("todo.run", all=True, command=fake)["attempts"] == 0
    run, = api("todo.runs", id=a)["runs"]
    assert run["status"] == run["steps"][-1]["status"] == "interrupted"
    print("Crash recovery stopped the recorded execution without replaying it")


with tempfile.TemporaryDirectory(prefix="bm-todo-") as home:
    os.environ.update(HOME=home, BACKMUX_ACTOR_HOME=home, XDG_STATE_HOME=home + "/.local/state",
                      XDG_CONFIG_HOME=home + "/.config", BACKMUX_TEST_HELP_READER="person")
    project = Path(home) / "project"
    project.mkdir()
    os.chdir(project)
    test()
