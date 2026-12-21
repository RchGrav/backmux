"""Run the Symphony workflow against Backmux ACP in disposable Git repositories."""
import json
import os
from pathlib import Path
import subprocess
import select
import sys
import tempfile
import symphony_parity
from todo_service import supervise, until, check_companions, verify_recovery, check_retry_slot, project_setup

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


driver = fake + ["--todo-driver", str(binary)]


def run_until(*expected, **args):
    return supervise(binary, api, expected, **args)


def ticket(title):
    return api("todo.create", title=title, note="Preserve the complete request")["issue"]["id"]


def state(issue, value):
    cli("todo", "state", str(issue), value)


def test():
    symphony_parity.check()
    for options in [[], ["--broker"]]:
        for role in ["symphony", "operator"]:
            init = {"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}
            out = subprocess.check_output([binary,"mcp",*options],text=True, input=json.dumps(init)+"\n",
                                          env=dict(os.environ,BACKMUX_ROLE=role),timeout=5)
            instructions = json.loads(out.splitlines()[0])["result"]["instructions"]
            assert ("Record each confirmed defect directly with todo.create" in instructions) == (role=="operator")
            assert "private credential" in instructions
    assert api("todo.status")["issues"] == []
    result=json.loads(cli("api","todo.run",json.dumps(dict(command=fake)),ok=False))
    assert result["error"]["code"]=="missing_workflow_file"
    cli("todo", "init")
    cli("todo", "init", ok=False)
    a = ticket("Reproduce the problem")
    b = ticket("Check the fix")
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
    assert "Current status: Todo" in prompt
    assert "Preserve the complete request" in prompt and "## Codex Workpad" in prompt
    assert "linear_graphql" not in prompt and "Follow-up context" not in prompt
    assert "Follow-up context" in api("todo.preview", id=a, attempt=1)["prompt"]
    assert api("script.run", source="todo.status()['issues'][0]['id']")["value"] == a
    rid = api("request.id")["id"]
    request = dict(id=rid, method="todo.create", arguments={"title": "Finding", "state": "Backlog", "related": a, "blockedBy": a})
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
    assert (checkout / ".git").is_dir() and checkout != Path.cwd() and not Path(".agents").exists()
    check_companions(binary,api,checkout,a)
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
    adapter = driver + ["--system-prompts", "--skills-log", str(log), "--log", str(prompts), "--context-only"]
    print("Monty bundle, deployment, collision and symlink checks passed", flush=True)
    follow = api("todo.show", id=3)
    assert follow["issue"]["state"] == "Backlog" and follow["related"] == [a] and follow["blocked_by"] == [a]
    run = run_until("released", command=adapter, jobs=2)
    runs = api("todo.runs")["runs"]
    assert run["released"] == 1 and run["attempts"] == 1, (run, [r["output"] for r in runs])
    first, second = [json.loads(line)["prompt"] for line in prompts.read_text().splitlines()]
    assert any("Current status: Todo" in block.get("text", "") for block in first)
    assert any("continuation turn #2" in block.get("text", "") for block in second)
    session, = [json.loads(line) for line in log.read_text().splitlines()]
    assert session["cwd"] == str(checkout) and len(session["skills"]) == 21
    impl, = runs
    assert impl["tokens"]["context_used"] == 42
    for key in ("input_tokens", "output_tokens", "total_tokens"):
        assert impl["tokens"][key] is None, impl["tokens"]
    if impl["status"] == "handoff":
        assert impl["output"] == "Submitted for review."
    else:
        assert impl["status"] == impl["steps"][-1]["status"] == "stopped"
    events = api("task.activity", task=impl["task"])["events"]
    assert [e["action"] for e in events] == ["todo.run", "todo.execution", "todo.session", "todo.result"], events
    for e in events:
        detail = e["detail"]
        assert detail["issue_id"] == a and detail["issue_identifier"] == f"BM-{a}"
        assert detail["execution"] == impl["execution"]
    assert events[-1]["detail"]["session_id"] == impl["session"]
    ticket_data = api("todo.show", id=a)
    assert ticket_data["issue"]["state"] == "Human Review"
    assert [e["action"] for e in ticket_data["events"]] == ["create","state","comment","edit-comment","attach","state"]
    original, = ticket_data["comments"]
    assert original["body"] == "## Codex Workpad\nValidated"
    assert ticket_data["attachments"][0]["url"].endswith("/pull/1")
    assert api("todo.show", id=b)["issue"]["state"] == "Todo"
    assert run_until(command=fake)["attempts"] == 0
    state(a, "Rework")
    assert run_until("released", command=driver)["released"] == 1
    fresh, = api("todo.show", id=a)["comments"]
    assert fresh["id"] != original["id"]
    assert api("todo.runs", limit=1)["next"] == 1
    state(b,"Backlog")
    state(a, "Merging")
    assert run_until("released", command=driver)["released"] == 1
    assert api("todo.show", id=a)["issue"]["state"] == "Done"
    assert api("todo.show", id=b)["normalized"]["dispatchable"]
    assert all(r["workspace"] == str(checkout) for r in api("todo.runs", id=a)["runs"])
    print("Agent-driven workpad, review, rework, simulated landing and task activity passed", flush=True)
    state(b,"Todo")
    a = b
    Path("WORKFLOW.md").write_text("---\ntracker: {kind: backmux}\n---\nCheck {{ issue.title }} in a slow turn.")
    run = run_until("retry",command=fake,timeout_ms=250)
    assert run["attempts"] == 1, run
    assert "deadline" in api("todo.runs", id=a)["runs"][-1]["output"]
    failed = api("todo.runs", id=a)["runs"][-1]
    detail = api("task.activity", task=failed["task"])["events"][-1]["detail"]
    assert detail["reason"] == failed["output"] and detail["session_id"] == failed["session"]
    assert api("todo.status")["issues"][0]["next_action"] == "ready"
    cli("todo", "retry", str(a), ok=False)
    fifo = Path.cwd() / "turn"
    os.mkfifo(fifo)
    with os.fdopen(os.open(fifo, os.O_RDWR | os.O_NONBLOCK), "rb") as marker:
        proc = subprocess.Popen([binary, "api", "todo.run", json.dumps(dict(
            command=fake + ["--log", str(fifo)], jobs=1))],
            text=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        try:
            assert select.select([marker], [], [], 10)[0], "watch did not start a turn"
            assert api("todo.status")["supervisor"]["active"]
            cli("todo", "run", "--command", json.dumps(fake), ok=False)
            assert api("todo.stop")["stop_requested"]
            out, err = proc.communicate(timeout=10)
            assert not proc.returncode and json.loads(out)["data"]["stopped"] == 1, (out, err)
        finally:
            if proc.poll() is None:
                proc.kill()
                proc.wait()
    assert not api("todo.status")["supervisor"]["active"]
    Path("WORKFLOW.md").write_text("---\ntracker: {kind: backmux}\n---\n{{ issue.unknown }}")
    cli("todo", "preview", str(a), ok=False)
    print("ACP timeout, stop and strict workflow passed")


def agent_reports():
    for report in ["TODO_BLOCKED Needs a decision.", "TODO_CONTINUE Check again.",
                   "The example contains TODO_CONTINUE.", "TODO_BLOCKEDNESS is a longer word."]:
        issue = ticket("Check report routing")
        Path("WORKFLOW.md").write_text("---\ntracker: {kind: backmux}\nagent: {max_turns: 2}\n---\nreport-test " + report)
        run_until("continuation",command=fake)
        state(issue,"Backlog")
        row, = api("todo.runs", id=issue)["runs"]
        assert row["status"] == "continuation" and len(row["steps"]) == 2, row
        assert row["steps"][0]["output"] == report, row["steps"]
        assert "continuation turn #2" in row["output"], row
    print("Final messages exclude progress and never control tracker routing")


def reload_and_reconcile():
    a = ticket("Watch first checkout")
    b = ticket("Use last good workflow")
    c = ticket("Watch next checkout")
    workflow = Path("WORKFLOW.md")
    workflow.write_text("---\ntracker: {kind: backmux}\nhooks:\n  after_run: echo cancelled >> finished\n---\nslow first workflow")
    fifo = Path.cwd() / "watch"
    os.mkfifo(fifo)
    with os.fdopen(os.open(fifo, os.O_RDWR | os.O_NONBLOCK), "rb") as marker:
        proc = subprocess.Popen([binary, "api", "todo.run", json.dumps(dict(
            command=fake + ["--log", str(fifo)], jobs=1))],
            text=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        try:
            assert select.select([marker], [], [], 10)[0]
            assert b"first workflow" in marker.readline()
            workflow.write_text("---\ntracker: {kind: backmux}\nbroken: [\n---\nx")
            until(lambda: api("todo.status")["supervisor"]["workflow_error"])
            state(a, "Backlog")
            assert select.select([marker], [], [], 10)[0]
            assert b"first workflow" in marker.readline()
            assert api("todo.runs", id=b)["runs"][-1]["status"] == "running"
            Path("next.md").write_text("---\ntracker: {kind: backmux}\nhooks:\n  after_run: echo reloaded >> finished\n---\nslow second workflow")
            Path("next.md").replace(workflow)
            until(lambda: not api("todo.status")["supervisor"]["workflow_error"])
            state(b, "Backlog")
            assert select.select([marker], [], [], 10)[0]
            assert b"second workflow" in marker.readline()
            stopped = api("todo.runs", id=b)["runs"][-1]
            assert stopped["status"] == "stopped" and stopped["steps"][-1]["phase"] == "after_run"
            assert (Path(stopped["workspace"]) / "finished").read_text() == "reloaded\n"
            assert api("todo.runs", id=c)["runs"][-1]["status"] == "running"
            api("todo.stop")
            out, err = proc.communicate(timeout=10)
            assert not proc.returncode and json.loads(out)["data"]["stopped"] == 3, (out, err)
        finally:
            if proc.poll() is None:
                proc.kill()
                proc.wait()
    print("Workflow reload and eligibility cancellation passed", flush=True)


def hooks_and_retry():
    a = ticket("Check lifecycle hooks")
    b = ticket("Concurrent second checkout")
    Path("WORKFLOW.md").write_text("""---
tracker: {kind: backmux}
agent:
  max_retry_backoff_ms: 100
  max_turns: 2
hooks:
  after_create: echo created >> evidence
  before_run: echo "$BACKMUX_TODO_ROLE" >> evidence
  after_run: echo finished >> evidence
  timeout_ms: 5000
---
continue-test""")
    run = run_until("continuation","continuation",jobs=2,command=fake)
    rows = [api("todo.runs", id=i)["runs"][-1] for i in (a, b)]
    assert run["continuation"] == 2, (run, [(r["output"], r["steps"]) for r in rows])
    assert rows[0]["workspace"] != rows[1]["workspace"]
    for row in rows:
        assert "continuation turn #2" in row["output"], row["output"]
        assert [s["phase"] for s in row["steps"]] == [
            "after_create", "before_run", "turn", "turn", "after_run"]
        assert all(s["status"] == "ok" for s in row["steps"]), row["steps"]
        path = Path(row["workspace"])
        assert (path / "evidence").read_text() == "created\nimplementation\nfinished\n"
        assert (path / ".agents/skills/backmux-debug/SKILL.md").is_file()
    state(b,"Backlog")
    Path("WORKFLOW.md").write_text("""---
tracker: {kind: backmux}
agent:
  max_retry_backoff_ms: 1500
  max_turns: 2
hooks:
  after_create: exit 1
  before_run: exit 4
---
test""")
    result = run_until("retry","retry",command=fake)
    assert result["attempts"] == 2, result
    attempts = api("todo.runs", id=a)["runs"][-2:]
    assert [r["status"] for r in attempts] == ["retry", "retry"]
    assert [r["attempt"] for r in attempts] == [0, 1]
    assert attempts[1]["started_ms"] >= attempts[0]["finished_ms"] + 1490
    assert attempts[1]["due_ms"] <= attempts[1]["finished_ms"] + 1500
    assert all(r["steps"][0]["phase"] == "before_run" for r in attempts)
    assert all(r["execution"] is None for r in attempts)
    print("Parallel jobs, managed hooks, continuation and retry backoff passed", flush=True)


def conformance():
    flow = Path("WORKFLOW.md")
    id1 = ticket("Route by label")
    id2 = ticket("Invalid template data")
    id3 = ticket("Wrong label")
    cli("todo", "labels", str(id1), " Bug ", "TERMINAL", "bug")
    assert api("todo.show", id=id1)["issue"]["labels"] == ["bug", "terminal"]
    api("todo.update", id=id2, action="labels", labels=["bug", "terminal"])
    flow.write_text("""---
tracker:
  kind: backmux
  required_labels: [" BUG", Terminal]
  provider: {extension: 42}
  active_states: [TODO, " In Progress "]
agent:
  max_concurrent_agents_by_state: {" TODO ": 1, bad: nope, ignored: 0}
polling:
  interval_ms: 500
workspace:
  root: $TODO_TEST_WORKSPACES
acp:
  stall_timeout_ms: 0
  future_option: true
  command: """ + json.dumps(driver + ["--todo-usage"]) + """
extra_setting: yes
hooks: {future_option: test}
---
{% if issue.title == "Invalid template data" %}{{ issue.unknown }}{% else %}{{ issue.identifier }}{% endif %}""")
    os.environ["TODO_TEST_WORKSPACES"] = str(Path.home() / "custom")
    settings = api("todo.preview", id=id1)["settings"]
    assert settings["max_concurrent_agents_by_state"] == {"todo": 1}
    assert settings["stall_timeout_ms"] == 0
    assert not api("todo.show",id=id3)["eligible"]
    assert api("todo.status")["issues"][2]["next_action"] == "inactive"
    result = run_until("released","retry")
    assert result["released"] == 1, result
    run, = api("todo.runs", id=id1)["runs"]
    assert Path(run["workspace"]).parent == Path(os.environ["TODO_TEST_WORKSPACES"])
    assert api("todo.runs", id=id3)["runs"] == []
    state(id3, "Backlog")
    assert api("todo.runs", id=id2)["runs"][0]["execution"]
    status = api("todo.status")
    assert status["agent_totals"]["total_tokens"] == 100, (status["agent_totals"], run["tokens"])
    assert run["tokens"]["context_used"] == 42
    assert status["rate_limits"]["remaining"] == 9
    assert "BM-" in cli("todo", "preview", "WORKFLOW.md", str(id1))
    flow.write_text('---\ntracker: {kind: backmux, terminal_states: [" BACKLOG ", "human review"]}\nworkspace: {root: $TODO_TEST_WORKSPACES}\n---\nx')
    for method in ["todo.status","todo.list"]:
        assert [r["id"] for r in api(method)["issues"]] == [id2]
    assert len(api("todo.list", state="all")["issues"]) == 3
    state(id2, "Backlog")
    run_until(command=fake, cleanup=True)
    assert api("todo.status")["agent_totals"]["total_tokens"] == 0
    for text, code in [("---\n[1,2]\n---\nx","workflow_front_matter_not_a_map"),
                       ("---\nbroken: [\n---\nx","workflow_parse_error"),
                       ("---\ntracker: {kind: backmux}\n---\n{{ issue.unknown }}","template_render_error"),
                       ("---\ntracker: {kind: backmux}\n---\n{{ issue.title | bad_filter }}","template_parse_error")]:
        flow.write_text(text)
        error = json.loads(cli("api", "todo.preview", json.dumps(dict(id=id1)), ok=False))["error"]
        assert error["code"] == code, error
    print("Typed workflow errors, label routing, isolated render failures, workspace root and usage passed", flush=True)


def cleanup():
    clean_id = ticket("Remove clean checkout")
    changed_id = ticket("Remove ignored files")
    commit_id = ticket("Remove unpublished commits")
    Path("WORKFLOW.md").write_text("""---
tracker: {kind: backmux}
hooks:
  before_remove: exit 6
  after_create: git init -q
---
Check {{ issue.identifier }}""")
    for iid in (clean_id, changed_id, commit_id):
        first = api("todo.deploy", id=iid)
        path = Path(first["workspace"])
        if iid == clean_id:
            clean_path = path
        elif iid == changed_id:
            preserved = path / ".agents/skills/backmux-debug/NOTICE"
            preserved.write_text("preserve a local edit")
        else:
            detached = path
            subprocess.run(["git", "-C", path, "-c", "user.name=Test", "-c", "user.email=test@example.org",
                            "commit", "-qm", "private", "--allow-empty"], check=True)
        state(iid, "Done")
    assert run_until(command=fake, cleanup=True)["attempts"] == 0
    assert not clean_path.exists() and not preserved.exists() and not detached.exists()
    snap = api("todo.status")
    by_id = {r["id"]: r for r in snap["workspaces"]}
    assert by_id[changed_id]["status"] == by_id[commit_id]["status"] == "removed"
    assert by_id[clean_id]["status"] == "removed"
    assert [r["status"] for r in snap["lifecycle"] if r["phase"] == "before_remove"] == ["failed"] * 3
    print("Startup cleanup, failed pre-removal hook, ignored files and unmerged history passed")


def terminal_reconcile():
    id1 = ticket("Close in flight")
    id2 = ticket("Defer in flight")
    flow = Path("WORKFLOW.md")
    flow.write_text("""---
tracker: {kind: backmux}
hooks:
  after_run: exit 3
  before_remove: test -d .agents
agent:
  max_concurrent_agents_by_state:
    TODO: 1
polling: {interval_ms: 100}
---
slow reconciliation""")
    fifo = Path.cwd() / "terminal"
    os.mkfifo(fifo)
    with os.fdopen(os.open(fifo, os.O_RDWR | os.O_NONBLOCK), "rb") as marker:
        proc = subprocess.Popen([binary, "api", "todo.run", json.dumps(dict(
            jobs=2, command=fake + ["--log", str(fifo)]))],
            text=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        try:
            assert select.select([marker], [], [], 10)[0]
            marker.readline()
            current = api("todo.status")
            assert len(current["running"]) == 1
            assert current["running"][0]["issue_identifier"] == f"BM-{id1}"
            assert current["running"][0]["issue_url"] == api("todo.show",id=id1)["normalized"]["url"]
            state(id1, "Cancelled")
            assert select.select([marker], [], [], 10)[0]
            marker.readline()
            state(id2, "Backlog")
            until(lambda: not api("todo.status")["running"])
            api("todo.stop")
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
    iid = ticket("Continue in a new session")
    Path("WORKFLOW.md").write_text(
        "---\ntracker: {kind: backmux}\nagent: {max_turns: 1}\n---\nresume-test {{ issue.state }} {{ attempt }}")
    result = run_until("continuation","continuation","released",command=driver)
    assert result["attempts"] == 3 and result["released"] == 1
    runs = api("todo.runs", id=iid)["runs"]
    assert [r["prompt"].strip() for r in runs] == [
        "resume-test Todo", "resume-test In Progress 1", "resume-test In Progress 1"]
    for first, second in zip(runs, runs[1:]):
        assert first["status"] == "continuation"
        assert second["started_ms"] - first["finished_ms"] >= 990
        assert second["workspace"] == first["workspace"]
        assert second["execution"] != first["execution"]
    print("Normal continuations reset attempt to 1 and refresh the prompt without a session cap")


def workflow_routing():
    dep = ticket("Dependency outside the default terminal states")
    state(dep, "Backlog")
    target = ticket("Uses the configured terminal states")
    cli("todo", "block", str(target), str(dep))
    assert not api("todo.show", id=target)["eligible"]
    Path("WORKFLOW.md").write_text("""---
tracker: {kind: backmux, terminal_states: [Backlog]}
acp: {stall_timeout_ms: 250}
---
slow {{ issue.dispatchable }}""")
    assert api("todo.show", id=target)["eligible"]
    prompt = api("todo.preview", id=target)["prompt"]
    assert prompt == "slow true"
    run_until("retry", command=fake)
    row, = api("todo.runs", id=target)["runs"]
    assert row["prompt"] == prompt and "inactivity" in row["output"]
    assert 9900 <= row["due_ms"] - row["finished_ms"] <= 10000
    print("Configured blockers, matching dispatch prompts, stall detection and initial backoff passed")


def failed_creation():
    issue = ticket("Retry checkout initialization")
    Path("WORKFLOW.md").write_text("""---
tracker: {kind: backmux}
agent: {max_retry_backoff_ms: 100}
hooks:
  after_create: |
    if [ ! -f ../retried ]; then
      touch ../retried
      echo evidence > partial
      exit 4
    fi
    test ! -e partial
---
Check {{ issue.identifier }}""")
    result = run_until("retry","released",command=driver)
    assert result["attempts"] == 2 and result["released"] == 1, result
    first, second = api("todo.runs", id=issue)["runs"]
    assert first["execution"] is None and second["execution"]
    assert [r["steps"][0]["status"] for r in (first, second)] == ["failed", "ok"]
    assert not (Path(second["workspace"]) / "partial").exists()
    print("Failed after_create removes partial files and retries in a fresh workspace")


def recovery():
    a = ticket("Recover interrupted attempt")
    Path("WORKFLOW.md").write_text("---\ntracker: {kind: backmux}\n---\nslow")
    fifo = Path.cwd() / "recover"
    os.mkfifo(fifo)
    with os.fdopen(os.open(fifo, os.O_RDWR | os.O_NONBLOCK), "rb") as marker:
        proc = subprocess.Popen([binary, "api", "todo.run", json.dumps(dict(
            command=fake + ["--log", str(fifo)]))], stdout=subprocess.DEVNULL)
        try:
            assert select.select([marker], [], [], 10)[0], "no first prompt"
        finally:
            proc.kill()
            proc.wait()
    assert api("todo.status")["supervisor"]["recovery_needed"]
    Path("WORKFLOW.md").write_text("---\ntracker: {kind: backmux}\n---\nResume {{ issue.identifier }}")
    assert run_until("released",command=driver)["released"] == 1
    run, resumed = api("todo.runs", id=a)["runs"]
    assert run["status"] == run["steps"][-1]["status"] == "interrupted"
    assert run["workspace"] == resumed["workspace"]
    print("Crash recovery stopped the recorded execution and resumed active work")


def remote_workers():
    for host in ("copper", "iron"):
        remote = Path.cwd() / host
        remote.mkdir()
        (remote / "backmux").symlink_to(binary)
        (wrap := remote / "run").write_text(f"#!/bin/sh\nexport PATH={str(remote)!r}:\"$PATH\"\nexec \"$@\"\n")
        wrap.chmod(0o700)
        cli("remote", "add", host, "--", str(wrap), "env", f"HOME={remote}", f"BACKMUX_ACTOR_HOME={remote}", f"XDG_STATE_HOME={remote}/state", f"XDG_CONFIG_HOME={remote}/config", "sh", "-c")
    Path("WORKFLOW.md").write_text("""---
tracker: {kind: backmux}
worker:
  ssh_hosts: [copper, iron]
  max_concurrent_agents_per_host: 1
workspace:
  root: "~/work spaces"
hooks:
  after_create: echo created > workspace
  before_run: test -e workspace
  after_run: echo finished >> workspace
  before_remove: test -e workspace
---
Work on {{ issue.identifier }}""")
    ids = [ticket("Remote ticket " + str(i)) for i in range(3)]
    run_until("released", "released", "released", command=driver)
    runs = api("todo.runs")["runs"]
    assert {r["worker_host"] for r in runs} == {"copper", "iron"}
    previous = {}
    for row in runs:
        host = row["worker_host"]
        assert row["started_ms"] >= previous.get(host, 0)
        previous[host] = row["finished_ms"]
        checkout = Path(row["workspace"])
        assert checkout == Path.cwd() / host / "work spaces" / f'BM-{row["id"]}'
        assert (checkout / "workspace").read_text() == "created\nfinished\n"
        assert (checkout / ".agents/skills/backmux-land/land_watch.py").exists()
        assert api("todo.show",id=row["id"])["issue"]["state"] == "Human Review"
    for i in ids:
        state(i,"Done")
    run_until(command=fake, cleanup=True)
    assert not any(Path(row["workspace"]).exists() for row in runs)
    print("Two remote transports, host slots, hooks, tracker relay and cleanup passed")


def retry_slot():
    check_retry_slot(binary, api, ticket, fake)


def parity():
    verify_recovery(binary, api, ticket, state, fake, run_until)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="bm-todo-", dir="/tmp") as raw_home:
        home = str(Path(raw_home).resolve())
        os.environ.update(HOME=home, BACKMUX_ACTOR_HOME=home, XDG_STATE_HOME=home + "/.local/state", XDG_CONFIG_HOME=home + "/.config", BACKMUX_TEST_HELP_READER="person")
        for case in [test, reload_and_reconcile, hooks_and_retry, recovery, conformance, cleanup,
                     terminal_reconcile, continuation_retry, failed_creation, agent_reports, workflow_routing, parity, retry_slot, remote_workers]:
            project = Path(home) / case.__name__
            project.mkdir()
            os.chdir(project)
            os.environ["TMPDIR"]=str(project)
            project_setup()
            case()
