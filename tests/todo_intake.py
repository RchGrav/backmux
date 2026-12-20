"""Exercise ordinary ACP review intake and approved revisions through the live supervisor."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

from todo import api, binary, cli, driver, fake, project_setup, state, until


def git(*args):
    return subprocess.check_output(["git", "-c", "user.name=Test", "-c", "user.email=review@example.org",
                                    *args], text=True, stderr=subprocess.STDOUT, timeout=10).strip()


def prepare_branch(stage):
    # This runs inside the simulated ACP worker. The only remote is a disposable
    # local bare repository. Exercise real edits, tests and Git operations.
    if stage == "Todo":
        assert git("branch", "--show-current") == "dev"
        git("switch", "-qc", "fix/resize")
    elif stage == "Rework":
        assert git("branch", "--show-current") == "fix/resize"
        git("switch", "-qc", "fix/resize-v2", "origin/dev")


def fixture_change(stage):
    if stage in ("Todo", "Rework"):
        assert subprocess.run([sys.executable, "check.py"]).returncode == 1
        result = "str(text)" if stage == "Todo" else "text"
        Path("resize.py").write_text(f"def resize(text): return {result}\n")
    else:
        assert stage == "Merging"
        git("switch", "dev")
        git("merge", "--ff-only", "fix/resize-v2")
    subprocess.run([sys.executable, "check.py"], check=True)
    if stage != "Merging":
        git("commit", "-qm", stage, "resize.py")
    git("push", "origin", "HEAD")


def reviewer(project, capture_only=False):
    # Use the MCP server actually advertised to an ordinary ACP session.
    sys.argv[1:] = [str(binary)]
    from mcp_driver import Client
    host = Client("--broker")
    log = project / "review.jsonl"
    broker = host.action("agent.start", cwd=str(project),
                         command=fake + ["--log", str(log)])["data"]["broker"]

    def call(action, **args):
        path = project / "answer"
        path.unlink(missing_ok=True)
        request = dict(jsonrpc="2.0", id=1, method="tools/call", params=dict(
            name="backmux_call", arguments=dict(target="backmux", action=action, arguments=args)))
        prompt = f"mcp-call {path} " + json.dumps(request)
        job = host.action("agent.prompt", broker=broker, text=prompt, expect="accepted")
        result = host.follow(job["data"]["id"])
        assert result["status"] == "ok", result
        answer = json.loads(path.read_text())["result"]
        payload = json.loads(answer["content"][0]["text"])
        assert payload["status"] == "ok", payload
        return payload["data"]

    try:
        host.action("agent.attach", broker=broker)
        assert not call("todo.list", query="Resize")["issues"]
        instructions = log.read_text()
        assert "Record each confirmed defect directly with todo.create" in instructions
        assert "Wait for the user's approval" not in instructions
        report = "Resize at 80x24 loses edits. Validation: preserve the buffer."
        ticket = call("todo.create", title="Resize loses edits", note=report)["issue"]
        assert ticket["state"] == "Todo" and ticket["revision"] == 0
        issue = ticket["id"]
        if capture_only:
            assert not call("todo.status")["supervisor"]["active"]
            assert not call("todo.runs", id=issue)["runs"]
            assert report in call("todo.preview", id=issue, workflow="builtin")["prompt"]
            assert call("todo.show", id=issue)["eligible"]
            print("ACP review → MCP finding → eligible ticket with evidence, supervisor inactive")
            return
        wait_review(issue)
        assert report in api("todo.runs", id=issue)["runs"][0]["prompt"]
        data = call("todo.show", id=issue)
        assert data["attachments"] and len(data["comments"]) == 1
        assert not any(e["action"] in ("propose", "approve") for e in data["events"])
        remote = Path.home() / "origin.git"
        assert git("-C", remote, "show", "dev:resize.py").endswith("return None")
        assert git("-C", remote, "show", "fix/resize:resize.py").endswith("return str(text)")
        first_pad = data["comments"][0]["id"]
        state(issue, "Rework")
        wait_review(issue)
        assert git("-C", remote, "show", "dev:resize.py").endswith("return None")
        assert git("-C", remote, "show", "fix/resize-v2:resize.py").endswith("return text")
        assert git("-C", remote, "rev-parse", "fix/resize-v2^") == git("-C", remote, "rev-parse", "dev")
        revised = call("todo.show", id=issue)
        assert len(revised["comments"]) == 1 and revised["comments"][0]["id"] != first_pad
        assert any(a["url"].endswith("/pull/2") for a in revised["attachments"])
        state(issue, "Merging")
        until(lambda: api("todo.show", id=issue)["issue"]["state"] == "Done")
        until(lambda: api("todo.status")["supervisor"]["running"] == 0)
        runs = api("todo.runs", id=issue)["runs"]
        assert len(runs) == 3 and len({r["workspace"] for r in runs}) == 1
        assert git("-C", remote, "show", "dev:resize.py").endswith("return text")
        print("ACP review → MCP finding → failing check → fix → Human Review → Rework → Human Review → local Git merge → Done")
    finally:
        cli("end", broker)
        host.close()


def wait_review(issue):
    until(lambda: api("todo.show", id=issue)["issue"]["state"] == "Human Review")
    until(lambda: api("todo.status")["supervisor"]["running"] == 0)


def proposal():
    a = api("issue.create", title="Missing help", note="Original report")["issue"]["id"]
    finding = "Investigation B23"
    proposal = "Add one sample C41"
    cli("issue", "investigate", str(a), finding)
    cli("issue", "propose", str(a), "Superseded A17")
    cli("issue", "propose", str(a), proposal)
    row = next(row for row in api("todo.status")["issues"] if row["id"] == a)
    assert row["proposal"] == proposal and not row["eligible"]
    assert f"backmux issue approve {a} 2" in cli("todo")
    assert proposal in api("todo.preview", id=a)["prompt"]
    cli("issue", "approve", str(a), "1", ok=False)
    assert not api("todo.runs", id=a)["runs"]
    dependency = api("todo.create", title="Prerequisite", state="Backlog")["issue"]["id"]
    cli("issue", "block", str(a), str(dependency))
    cli("issue", "approve", str(a), "2")
    assert not api("todo.show", id=a)["eligible"]
    assert not api("todo.runs", id=a)["runs"]
    state(dependency, "Done")
    wait_review(a)
    run, = api("todo.runs", id=a)["runs"]
    assert run["revision"] == 2
    for marker in ("Original report", finding, "Proposal (revision 2)", proposal, "Current status: Todo"):
        assert marker in run["prompt"], marker
    assert "Superseded A17" not in run["prompt"]
    events = api("todo.show", id=a)["events"]
    assert sum(e["action"] == "approve" for e in events) == 1
    assert sum(e["state"] == "Todo" for e in events) == 1
    print("Stale revision refused, blocked approval held, current findings and proposal delivered once")


def test(home):
    project = Path(home) / "project"
    project.mkdir()
    os.chdir(project)
    project_setup()
    if sys.argv[1:] == ["--capture-only"]:
        return reviewer(project, capture_only=True)
    git("branch", "-M", "dev")
    Path(".backmux").mkdir(exist_ok=True)
    Path(".backmux/project.toml").write_text('id = "intake-test"\nintegration_branch = "dev"\n')
    Path("resize.py").write_text("def resize(text): return None\n")
    Path("check.py").write_text("import runpy\nraise SystemExit(int(runpy.run_path('resize.py')['resize']('edits') != 'edits'))\n")
    git("add", ".backmux/project.toml", "resize.py", "check.py")
    git("commit", "-qm", "Broken resize")
    remote = Path(home) / "origin.git"
    git("clone", "--bare", ".", str(remote))
    git("remote", "add", "origin", str(remote))
    cli("todo", "init")
    api("todo.create", title="Deferred work", state="Backlog")
    assert "Supervisor inactive" in cli("todo")
    args = dict(command=driver + ["--fixture-change"], jobs=1)
    proc = subprocess.Popen([binary, "api", "todo.run", json.dumps(args)],
                            stdout=subprocess.PIPE, text=True)
    try:
        until(lambda: api("todo.status")["supervisor"]["active"])
        reviewer(project)
        proposal()
    finally:
        if proc.poll() is None:
            cli("todo", "stop")
            proc.communicate(timeout=15)
        assert proc.returncode == 0
    assert not api("todo.status")["supervisor"]["active"]
    assert api("todo.show", id=1)["issue"]["state"] == "Backlog"
    # A supervisor can also start after approval. No second state command is needed.
    item = api("issue.create", title="Approval before startup")["issue"]["id"]
    cli("issue", "investigate", str(item), "Confirmed")
    cli("issue", "propose", str(item), "Verify startup pickup")
    cli("issue", "approve", str(item), "1")
    row = next(r for r in api("todo.status")["issues"] if r["id"] == item)
    assert row["eligible"] and row["next_action"] == "ready" and not row["blocked"]
    assert api("script.run", source=f"todo.show(id={item})['eligible']")["value"]
    from todo import run_until
    assert run_until("released", command=driver)["attempts"] == 1
    assert api("todo.show", id=item)["issue"]["state"] == "Human Review"
    print("Startup picked up an approved revision exactly once. Backlog remained idle.")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="bm-review-") as home:
        os.environ.update(HOME=home, BACKMUX_ACTOR_HOME=home, TEST_ROOT=home, TMPDIR=home,
                          XDG_STATE_HOME=home + "/.local/state", XDG_CONFIG_HOME=home + "/.config",
                          BACKMUX_TEST_HELP_READER="person")
        test(home)
