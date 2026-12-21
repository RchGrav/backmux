"""Join a project task from the recipient's own process."""
import json
import os
from pathlib import Path
import sys
import time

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
        source = """
d = task.inbox()["events"][0]["detail"]["delivery"]
message.received(target=d["process"], id=d["id"])
"""
        assert local("script.run", source=source)["value"] == received["data"]
        assert local("message.received", target=page["participant"]["process"],
                     id=row["detail"]["delivery"]["id"]) == received["data"]
        host.action("script.run", source='message.received(target="somebody")', expect="error")
        args = dict(task=row["task"]["id"], handoff=row["seq"], revision=row["revision"])
        assert args["revision"] == row["seq"] and row["response"] is None
        denied = host.action("task.respond", **args, status="accepted", expect="error")
        assert denied["error"]["code"] == "not_selected", denied
        other = host.action("task.respond", **(args | {"handoff": row["seq"] - 1}),
                            status="declined", expect="error")
        assert other["error"]["code"] == "handoff_missing", other
        host.linked_action("task.inbox", {"data": page}, "task.select", "project")
        accepted = host.action("task.respond", **args, status="accepted")["data"]
        assert local("task.respond", **args, status="accepted") == accepted
        stale = host.action("task.respond", **args, status="blocked", expect="error")
        assert stale["error"]["code"] == "handoff_changed", stale
        args["revision"] = accepted["revision"]
        complete = local("task.respond", **args, status="completed")
        assert local("task.respond", **args, status="completed") == complete
        args["revision"] = complete["revision"]
        closed = host.action("task.respond", **args, status="accepted", expect="error")
        assert closed["error"]["code"] == "handoff_changed", closed
        answered = local("task.inbox")["events"][0]
        assert answered["response"]["detail"]["status"] == "completed"
        assert answered["revision"] == complete["revision"]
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
        key = host.action("request.id")["data"]["id"]
        grant = dict(id=key, method="agent.delegate", arguments=dict(agent=target, message="private handoff"))
        source = """
request.submit(id=inputs["id"])
receipt = request.read(id=inputs["id"])["result"]
selection = receipt["task"]
task.activity(task=selection["id"], handoff=selection["event"], wait_ms=5000)
"""
        job = host.action("script.run", source=source, requests=[grant], inputs={"id": key},
                          allow=["request.submit","request.read","task.activity"],
                          background=True, expect="accepted")
        result = host.follow(job["data"]["id"])
        sent = host.action("request.read", id=key)["data"]["result"]
        rc = cli("wait", target, "--exit", "--timeout", "8s")
        assert rc == "0", cli("screenshot", target)
        page = json.loads(Path("receipt").read_text())
        row, = page["events"]
        assert row["seq"] == sent["task"]["event"] and row["task"] == task
        assert row["detail"]["delivery"]["id"] == sent["data"]["delivery"]["id"]
        activity = host.linked_action("agent.delegate", sent, "task.activity", "project")
        first, final = activity["data"]["events"]
        assert result["status"] == "ok" and result["data"]["value"]["events"][0] == first, result
        events = local("task.activity", task=task["id"], after=row["seq"])["events"]
        event, = [e for e in events if e["action"] == "task.select"]
        bad = host.action("task.activity", task=task["id"], handoff=event["seq"], expect="error")
        assert bad["error"]["code"] == "handoff_missing", bad
        assert local("task.activity", task=task["id"], handoff=row["seq"],
                     limit=1)["next"] == first["seq"]
        reply = local("script.run", inputs={"task": task["id"], "id": row["seq"], "after": first["seq"]},
                      source='task.activity(task=inputs["task"], handoff=inputs["id"], after=inputs["after"])')
        assert reply["value"]["events"] == [final]
        assert first["detail"]["status"] == "accepted"
        assert final["detail"]["status"] == "completed"
        assert first["detail"]["handoff"] == final["detail"]["handoff"] == row["seq"]
        assert first["participant"] == final["participant"] == page["participant"]["id"]
        assert event["action"] == "task.select" and event["detail"] == page["participant"]
    finally:
        if host.action("process.observe", target=target)["data"]["state"] == "running":
            cli("end", target)


def agent(host):
    fixture = Path(__file__).with_name("fake_acp_agent.py").resolve()
    broker = host.action("agent.start", cwd=str(project),
                         command=[sys.executable, str(fixture)])["data"]["broker"]
    def call(action, **args):
        path = project / "answer"
        path.unlink(missing_ok=True)
        payload = dict(jsonrpc="2.0", id=1, method="tools/call",
                       params=dict(name="backmux_call", arguments=dict(
                           target="backmux", action=action, arguments=args)))
        prompt = f"mcp-call {path} " + json.dumps(payload)
        job = host.action("agent.prompt", broker=broker, text=prompt, expect="accepted")
        result = host.follow(job["data"]["id"])
        assert result["status"] == "ok", result
        answer = json.loads(path.read_text())["result"]
        body = json.loads(answer["content"][0]["text"])
        assert body["status"] == "ok", body
        return body["data"]
    try:
        host.action("agent.attach", broker=broker)
        assert not call("task.inbox")["events"]
        receipt = host.action("agent.delegate", agent=broker, message="inspect build")
        delivery_id = receipt["data"]["delivery"]["id"]
        deadline = time.monotonic() + 5.0
        while True:
            msg_state = host.action("message.received", target=broker, id=delivery_id)["data"]["message"]["status"]
            active = host.action("agent.status", broker=broker)["data"]["active_turns"]
            if msg_state in ("acknowledged", "recorded") and active == 0:
                break
            assert time.monotonic() < deadline, (msg_state, active)
            time.sleep(0.02)
        host.action("agent.attach", broker=broker)
        page = call("task.inbox")
        row, = page["events"]
        assert page["participant"]["process"] == broker, page
        assert row["seq"] == receipt["task"]["event"]
        assert row["detail"]["delivery"]["id"] == receipt["data"]["delivery"]["id"]
        watch = host.action("task.activity", task=row["task"]["id"], handoff=row["seq"],
                            wait_ms=10000, expect="accepted", background=True)
        update = call("task.respond", task=row["task"]["id"], handoff=row["seq"],
                      revision=row["revision"], status="declined")
        assert update["status"] == "declined"
        response, = host.follow(watch["data"]["id"])["data"]["events"]
        assert response["seq"] == update["revision"] and response["action"] == "task.respond"
        assert call("task.current")["task"] is None
    finally:
        cli("end", broker)


if sys.argv[2:] == ["receive"]:
    recipient()
else:
    project = Path.home() / "handoff"
    project.mkdir()
    os.chdir(project)
    # The test build uses this boot ID for both record publication and
    # broker attachment. The production build ignores the override in both.
    boot = project / "boot"
    boot.write_text("handoff-test-boot\n")
    os.environ["BACKMUX_BOOT_ID_PATH"] = str(boot)
    client = Client("--broker")
    try:
        send(client)
        agent(client)
    finally:
        client.close()
    print("project handoff checks passed")
