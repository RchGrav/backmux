"""Task identity belongs to a managed execution or an outside caller."""
import json
import os
import sys
import subprocess
from pathlib import Path
from mcp_driver import Client, binary, cli
from script_host import local


def identity(client):
    outside = client.action("access.self")["data"]
    actor = outside["participant"]
    assert actor["kind"] == "connection", outside
    assert client.action("script.run", source="access.self()")["data"]["value"] == outside
    account = local("access.self")
    assert account["participant"]["kind"] == "account", account
    assert outside["project"] == account["project"] == local("project.current")
    gate = Path.cwd() / "ready"
    result = Path.cwd() / "result"
    paused = Path.cwd() / "checkpoint"
    source = Path.cwd() / "report.py"
    source.write_text('wait(target=access.self()["participant"]["execution"])')
    os.mkfifo(gate)
    target = cli("server", "-w", "--name", "inside", "--", "sh", "-c",
                 'read x < "$1"; BACKMUX_ID=111111111111 "$2" bmux access.self > "$3"; '
                 '"$2" bmux script.run - "$4" < "$5" > "$6"',
                 "sh", str(gate), binary, str(result), '{"pause_before":"wait"}', str(source), str(paused))
    observed = local("process.observe", target=target)
    forged = Client("--session", target)
    try:
        other = forged.action("access.self")["data"]["participant"]
        assert other["kind"] == "connection" and other["id"] != actor["id"], other
    finally:
        forged.close()
        gate.write_text("ready\n")
    assert cli("wait", target, "--timeout", "5s") == "0"
    managed = json.loads(result.read_text())["data"]["participant"]
    assert managed["kind"] == "process" and managed["process"] == target, managed
    assert managed["execution"] == observed["execution"], managed
    checkpoint = json.loads(paused.read_text())["data"]["checkpoint"]
    outside = subprocess.run([binary, "bmux", "script.resume", json.dumps({"checkpoint": checkpoint})],
                             capture_output=True, timeout=10, text=True)
    assert outside.returncode == 1, outside
    assert json.loads(outside.stdout)["error"]["code"] == "checkpoint_denied", outside


def selections(client):
    assert client.action("task.current")["data"]["task"] is None
    assert local("task.list") == {"tasks": [], "next": None}
    first = client.action("task.create", title="Check recording", select=True)
    task = first["data"]["task"]
    assert client.action("task.current")["data"]["task"] == task
    assert client.action("script.run", source="task.current()")["data"]["value"]["task"] == task
    assert local("task.current")["task"] is None
    assert local("task.select", task=task["id"])["selected"]
    second = local("task.create", title="Run checks")["task"]
    assert local("task.current")["task"] == task
    page = client.action("task.list", limit=1)["data"]
    assert page["tasks"] == [task] and page["next"] == task["seq"]
    assert local("task.list", after=page["next"])["tasks"] == [second]
    client.invalid(action="task.select", arguments={"task": second["id"], "participant": "outside"})
    client.action("task.select", task=task["id"])
    client.action("task.select", task=second["id"])
    stale = client.action("task.leave", task=task["id"], expect="error")
    assert stale["error"]["code"] == "task_changed", stale
    assert client.action("task.current")["data"]["task"] == second
    assert local("task.current")["task"] == task
    local("task.leave", task=task["id"])
    events = client.linked_action("task.create", first, "task.activity", "project")["data"]["events"]
    assert [e["action"] for e in events] == [
        "task.create", "task.select", "task.select", "task.leave", "task.leave"], events
    for start, end in ((events[1], events[3]), (events[2], events[4])):
        assert start["participant"] == end["participant"]
        assert end["detail"]["since"] == start["seq"]
    assert local("task.activity", task=task["id"], after=events[2]["seq"])["events"] == events[3:]
    os.chdir(Path.home())
    try:
        assert not local("task.list")["tasks"]
        assert local("task.current")["task"] is None
    finally:
        os.chdir(project)


def receipts(client):
    first = client.action("task.current")["data"]["task"]["id"]
    second = local("task.list")["tasks"][0]["id"]
    marker = "task-recording-unique"
    job = client.action("process.launch", mode="pty", name="tasklaunch",
                        argv=[sys.executable, "-c", f"print('{marker}')"], cols=80, rows=24,
                        background=True, expect="accepted")["data"]["id"]
    client.action("task.select", task=second)
    launch = client.follow(job)
    assert launch["task"]["id"] == first, launch
    cli("wait", launch["data"]["target"], "--exit", "--timeout", "5s")
    activity = local("task.activity", task=first)
    event, = [e for e in activity["events"] if e["action"] == "process.launch"]
    assert event["seq"] == launch["task"]["event"]
    assert event["detail"]["execution"] == launch["data"]["execution"]
    assert marker not in str(activity)
    hits = local("history.search", task=first, query=marker)["matches"]
    assert hits and hits[0]["process"] == launch["data"]["target"], hits
    assert not local("history.list", task=second)["sessions"]
    hit = hits[0]
    client.action("task.link", task=second, session=hit["session"], occurrence=hit["occurrence"])
    data = client.action("script.run", inputs={"id": second, "q": marker},
                         source='history.search(task=inputs["id"], query=inputs["q"])')["data"]
    assert data["value"]["matches"] == hits, data
    bad = client.action("task.link", task=first, session="acp:codex-acp:not-local", expect="error")
    assert bad["error"]["code"] == "invalid_source", bad
    assert not Path("calls").exists()
    broken = client.action("message.send", target="no-such-agent", text="private message",
                           expect="error")
    assert broken["task"]["id"] == second, broken
    activity = local("task.activity", task=second)
    assert "private message" not in str(activity)
    assert activity["events"][-1]["detail"]["error"] == broken["error"]["code"]


def agent_history(client):
    task = client.action("task.create", title="Inspect sessions", select=True)["data"]["task"]["id"]
    fixture = Path(__file__).resolve().with_name("fake_acp_agent.py")
    broker = cli("acp", "--serve", "--cwd", str(project), "--", sys.executable, str(fixture))
    try:
        client.action("agent.attach", broker=broker)
        job = client.action("agent.prompt", broker=broker, text="firsttaskmarker", expect="accepted")
        result = client.follow(job["data"]["id"])
        assert result["status"] == "ok" and result["task"]["id"] == task, result
        client.action("agent.clear", broker=broker)
        client.action("task.leave", task=task)
        job = client.action("agent.prompt", broker=broker, text="aftertaskmarker", expect="accepted")
        assert "task" not in client.follow(job["data"]["id"])
        entry = local("task.activity", task=task)["events"][2]
        assert entry["detail"]["session"] == f"backmux:{broker}:1", entry
        assert "firsttaskmarker" not in str(entry)
        assert local("history.search", task=task, query="firsttaskmarker")["matches"]
        assert not local("history.search", task=task, query="aftertaskmarker")["matches"]
        client.action("task.select", task=task)
        sent = client.action("agent.delegate", agent=broker, message="delegated work")
        event = local("task.activity", task=task)["events"][-1]
        assert event["detail"]["delivery"]["id"] == sent["data"]["delivery"]["id"], event
        assert "delegated work" not in str(event)
    finally:
        cli("end", broker)


def activity(client):
    task = local("task.create", title="Observe task activity")["task"]["id"]
    cursor = local("task.activity", task=task)["events"][-1]["seq"]
    request = dict(task=task, after=cursor, wait_ms=5000)
    script = 'task.activity(task=inputs["task"], after=inputs["after"], wait_ms=5000)'
    job = client.action("script.run", source=script, inputs=request, background=True,
                        expect="accepted")["data"]["id"]
    started = client.action("operation.read", id=job, cursor="1", wait_ms=5000)
    assert "task.activity" in str(started), started
    local("task.select", task=task)
    result = client.follow(job)
    assert result["status"] == "ok", result
    selected, = result["data"]["value"]["events"]
    assert selected["action"] == "task.select" and selected["seq"] > cursor, selected
    request["after"] = selected["seq"]
    pending = client.action("task.activity", background=True, expect="accepted", **request)
    handle = pending["data"]["id"]
    client.action("operation.cancel", id=handle)
    assert client.follow(handle)["status"] == "cancelled"
    assert not local("task.activity", task=task, after=selected["seq"], wait_ms=1)["events"]
    local("task.leave", task=task)
    assert local("task.activity", **request)["events"][0]["action"] == "task.leave"


project = Path.home() / "tasks"
project.mkdir()
os.chdir(project)
host = Client("--broker")
try:
    identity(host)
    selections(host)
    receipts(host)
    agent_history(host)
    activity(host)
finally:
    host.close()
print("project task checks passed")
