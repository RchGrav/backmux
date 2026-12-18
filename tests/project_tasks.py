"""Task identity belongs to a managed execution or an outside caller."""
import json
import os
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
    os.mkfifo(gate)
    target = cli("server", "-w", "--name", "inside", "--", "sh", "-c",
                 'read x < "$1"; BACKMUX_ID=111111111111 "$2" bmux access.self > "$3"',
                 "sh", str(gate), binary, str(result))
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


project = Path.home() / "tasks"
project.mkdir()
os.chdir(project)
host = Client("--broker")
try:
    identity(host)
    selections(host)
finally:
    host.close()
print("project task checks passed")
