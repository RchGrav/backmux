"""Observe real supervisor effects without timer-based polling."""
import ctypes
import json
import os
from pathlib import Path
import select
import subprocess
import sys
import time


def project_setup():
    subprocess.run(["git", "init", "-q"], check=True)
    subprocess.run(["git", "-c", "user.name=Test", "-c", "user.email=test@example.org",
                    "commit", "-qm", "initial", "--allow-empty"], check=True)


def until(predicate):
    directories = list(Path(os.environ["XDG_STATE_HOME"]).rglob("tasks"))
    assert directories
    if sys.platform.startswith("linux"):
        libc = ctypes.CDLL(None)
        fd = libc.inotify_init1(os.O_NONBLOCK | os.O_CLOEXEC)
        assert fd >= 0
        for path in directories:
            assert libc.inotify_add_watch(fd, bytes(path), 0x000003C6) >= 0
        def consume():
            os.read(fd, 65536)
        close = lambda: os.close(fd)
    else:
        queue = select.kqueue()
        handles = [os.open(d, os.O_RDONLY) for d in directories]
        queue.control([select.kevent(h, filter=select.KQ_FILTER_VNODE,
                       flags=select.KQ_EV_ADD | select.KQ_EV_CLEAR,
                       fflags=select.KQ_NOTE_WRITE) for h in handles], 0)
        fd = queue.fileno()
        def consume():
            queue.control(None, 10, 0)
        def close():
            queue.close()
            for h in handles:
                os.close(h)
    try:
        end = time.monotonic() + 15
        while not predicate():
            assert select.select([fd], [], [], max(0, end - time.monotonic()))[0], "Missing journal event"
            consume()
    finally:
        close()


def supervise(binary, api, expected, cleanup=False, **args):
    baseline = len(api("todo.runs")["runs"])
    proc = subprocess.Popen([binary, "api", "todo.run", json.dumps(args)],
                            stdout=subprocess.PIPE, text=True)
    def finished():
        assert proc.poll() is None
        rows = api("todo.runs")["runs"][baseline:]
        if not expected:
            status = api("todo.status")
            return status["supervisor"]["active"] and (not cleanup or all(
                row["status"] == "removed" for row in status["workspaces"]))
        # After a tracker handoff, reconciliation can stop the turn before
        # the adapter emits its final reply. Both paths must release the claim.
        def status(row):
            if "released" in expected and row["status"] in ("handoff", "stopped"):
                assert api("todo.show", id=row["id"])["issue"]["state"] in ("Human Review", "Done")
                return "released"
            return row["status"]
        return sorted(status(row) for row in rows) == sorted(expected)
    try:
        until(finished)
        api("todo.stop")
        out, _ = proc.communicate(timeout=10)
        assert not proc.returncode, out
        result = json.loads(out)["data"]
        result["released"] = result["handoff"] + result["stopped"]
        return result
    except Exception:
        print([(r["id"],r["status"],r["output"] and r["output"][:100])
               for r in api("todo.runs")["runs"][baseline:]], file=sys.stderr)
        raise
    finally:
        if proc.poll() is None:
            proc.kill()
            proc.wait()


def check_companions(binary, api, checkout, issue):
    import base64
    skills = checkout / ".agents/skills"
    checker = skills / "backmux-push/pr_body.py"
    body = Path("body.md").resolve()
    valid = "#### Context\n\nContext\n\n#### TL;DR\n\nChange\n\n#### Summary\n\n- Item\n\n#### Alternatives\n\n- Other\n\n#### Test Plan\n\n- [x] Checked"
    for sample in [valid, valid.replace("#### Summary", "### Summary"), valid + "\n<!-- -->",
                   valid.replace("- Item", "Item"), valid.replace("[x] ", ""),
                   valid.replace("\n\nContext", "\n\n"), valid.replace("#### Summary", "#### Alternatives")
                   .replace("#### Alternatives\n\n- Other", "#### Summary\n\n- Other")]:
        body.write_text(sample)
        result = subprocess.run([sys.executable, checker, "--file", body], cwd=checkout, capture_output=True)
        assert (result.returncode == 0) == (sample == valid), (sample, result.stderr)
    tools = Path("tools").resolve()
    tools.mkdir()
    (tools / "backmux").symlink_to(binary)
    clip = Path("clip.mp4").resolve()
    clip.write_bytes(bytes(range(256)) * 110)
    url = subprocess.check_output([sys.executable, skills / "backmux-todo/media.py", str(issue), clip],
                                  cwd=checkout, text=True, env=dict(os.environ, PATH=f"{tools}:{os.environ['PATH']}"))
    key = url.strip().split("/")[-1]
    assert url.strip() == f"backmux://todo/{issue}/assets/{key}"
    data = bytearray()
    while True:
        row = api("todo.asset", id=issue, asset=key, offset=len(data))
        data.extend(base64.b64decode(row["content"]))
        if row["next"] is None:
            break
        assert row["next"] == len(data)
    assert data == clip.read_bytes()
    assert api("script.run",source=f'todo.asset(id={issue},asset="{key}")["size"]')["value"] == len(data)
    print("PR template validation, media upload and Monty retrieval passed")


def verify_recovery(binary, api, ticket, state, fake, run_until):
    issue = ticket("Restore a pre-existing checkout")
    other = ticket("Terminal at startup")
    state(other, "Done")
    flow = Path("WORKFLOW.md")
    root = Path.cwd() / "workspaces"
    old, terminal = root / "BM-1", root / "BM-2"
    old.mkdir(parents=True)
    terminal.mkdir()
    (old / "kept").write_text("original")
    config = """---
tracker: {kind: backmux}
workspace: {root: workspaces}
polling: {interval_ms: 99999999}
hooks: {after_create: exit 1, timeout_ms: 99999999}
agent: {max_turns: 1, max_retry_backoff_ms: 99999999}
acp: {stall_timeout_ms: 0, turn_timeout_ms: 650, read_timeout_ms: 99999999}
---
"""
    flow.write_text(config + "progress-test")
    run_until("continuation", command=fake)
    row, = api("todo.runs", id=issue)["runs"]
    assert row["finished_ms"] - row["started_ms"] >= 1400
    assert row["steps"][0]["phase"] == "turn"
    assert row["steps"][0]["session_id"] == row["session"]
    assert row["steps"][0]["issue_identifier"] == "BM-1"
    assert (old / "kept").read_text() == "original" and not terminal.exists()
    flow.write_text(config.replace("650", "5000") + "mark-done-test")
    run_until("stopped", command=fake + [str(binary)])
    _, row = api("todo.runs", id=issue)["runs"]
    assert row["attempt"] == 0 and row["steps"][-1]["status"] == "stopped"
    assert api("todo.show", id=issue)["issue"]["state"] == "Done"
    assert not old.exists()
    previous = ticket("Workspace created under the prior root")
    flow.write_text(config.replace("after_create: exit 1, ", "") + "unused")
    path = Path(api("todo.deploy", id=previous)["workspace"])
    state(previous, "Done")
    flow.write_text(config.replace("root: workspaces", "root: next") + "unused")
    new = Path.cwd() / "next"
    new.mkdir()
    untouched = Path.cwd() / "keep"
    untouched.mkdir()
    (new / "BM-2").symlink_to(untouched)
    run_until(command=fake)
    assert not path.exists() and untouched.exists() and (new / "BM-2").is_symlink()
    (new / "BM-2").unlink()
    closing = ticket("Close while the agent is attaching")
    flow.write_text(config.replace("after_create: exit 1, ", "") + "never submit this")
    run_until("stopped", command=fake + ["--close-on-attach", str(binary)])
    row, = api("todo.runs", id=closing)["runs"]
    assert api("todo.show", id=closing)["issue"]["state"] == "Done"
    assert row["due_ms"] is None and not row["prompt"] and not row["steps"]
    print("Workspace recovery, root changes, silence timeout reset and same-agent reconciliation passed")


def check_retry_slot(binary, api, ticket, fake):
    first = ticket("Ready")
    second = ticket("slow")
    Path("WORKFLOW.md").write_text(
        "---\ntracker: {kind: backmux}\nagent: {max_turns: 1}\n---\n{{ issue.title }}")
    proc = subprocess.Popen([binary, "api", "todo.run", json.dumps(dict(command=fake, jobs=1))],
                            stdout=subprocess.PIPE, text=True)
    try:
        def deferred():
            status = api("todo.status")
            for retry in status["retrying"]:
                if retry["issue_id"] == first and retry["attempt"] == 2:
                    assert retry["error"] == "no available orchestrator slots"
                    assert [r["issue_id"] for r in status["running"]] == [second]
                    return True
            return False
        until(deferred)
        assert len(api("todo.runs", id=first)["runs"]) == 1
        api("todo.stop")
        out, _ = proc.communicate(timeout=10)
        assert not proc.returncode and json.loads(out)["data"]["attempts"] == 2
    finally:
        if proc.poll() is None:
            proc.kill()
            proc.wait()
    print("A due continuation requeues independently when another worker occupies its slot")
