"""Join a project task from the recipient's own process."""
import json
import os
from pathlib import Path
import sys

from mcp_driver import Client, binary, cli
from script_host import local


def recipient():
    host = Client("--broker")
    try:
        pending = host.action("task.inbox", wait_ms=15000, background=True, expect="accepted")
        print("waiting for work", flush=True)
        page = host.follow(pending["data"]["id"])["data"]
        row = page["events"][0]
        assert row["task"]["title"] == "Run fixture", row
        assert row["detail"]["delivery"]["process"] == page["participant"]["process"]
        assert "private handoff" not in str(page)
        assert local("task.current")["task"] is None
        assert local("task.inbox") == page
        assert host.action("script.run", source="task.inbox()")["data"]["value"] == page
        assert not local("task.inbox", after=row["seq"], wait_ms=1)["events"]
        read = host.action("task.inbox", after=row["seq"], wait_ms=60000,
                           background=True, expect="accepted")
        host.action("operation.cancel", id=read["data"]["id"])
        assert host.follow(read["data"]["id"])["status"] == "cancelled"
        received = host.linked_action("task.inbox", {"data": page}, "message.received", "process")
        assert "private handoff" in received["data"]["message"]["text"]
        host.linked_action("task.inbox", {"data": page}, "task.select", "project")
        assert local("task.current")["task"] == row["task"]
        Path("receipt").write_text(json.dumps(page))
    finally:
        host.close()


def send(host):
    target = cli("detach", "--name", "receiver", "--size", "80", "24", "--",
                 sys.executable, str(Path(__file__).resolve()), binary, "receive")
    try:
        cli("wait", target, "--match", "waiting for work", "--timeout", "8s")
        task = host.action("task.create", title="Run fixture", select=True)["data"]["task"]
        forged = Client("--session", target)
        try:
            error = forged.action("task.inbox", expect="error")
            assert error["error"]["code"] == "unmanaged_caller", error
            forged.invalid(action="task.inbox", arguments={"process": target})
        finally:
            forged.close()
        host.action("message.send", target=target, text="ordinary message")
        sent = host.action("agent.delegate", agent=target, message="private handoff")
        rc = cli("wait", target, "--exit", "--timeout", "8s")
        assert rc == "0", cli("peek", target)
        page = json.loads(Path("receipt").read_text())
        row, = page["events"]
        assert row["seq"] == sent["task"]["event"] and row["task"] == task
        assert row["detail"]["delivery"]["id"] == sent["data"]["delivery"]["id"]
        activity = host.linked_action("agent.delegate", sent, "task.activity", "project")
        event = activity["data"]["events"][0]
        assert event["action"] == "task.select" and event["detail"] == page["participant"]
    finally:
        if host.action("process.observe", target=target)["data"]["state"] == "running":
            cli("end", target)


if sys.argv[2:] == ["receive"]:
    recipient()
else:
    project = Path.home() / "handoff"
    project.mkdir()
    os.chdir(project)
    client = Client("--broker")
    try:
        send(client)
    finally:
        client.close()
    print("project handoff checks passed")
