"""Recover local receipts across fresh hosts without repeating effects."""
import json
import os
from pathlib import Path
import secrets
import subprocess
import sys

from mcp_driver import Client, binary, cli
from script_host import local


def request(method, **kwargs):
    return dict(id=secrets.token_hex(16), method=method, arguments=kwargs)


def launch():
    output = Path.cwd() / "launches"
    req = request("process.launch", mode="job",
                  argv=["sh", "-c", 'echo private-launch >> "$1"', "sh", str(output)])
    task = local("task.create", title="Check launch", select=True)["task"]["id"]
    args = [binary, "bmux", "request.submit", json.dumps(req)]
    workers = [subprocess.Popen(args, stdout=subprocess.PIPE, text=True) for _ in range(4)]
    replies = [json.loads(child.communicate(timeout=15)[0]) for child in workers]
    assert sorted(child.returncode for child in workers) == [0, 1, 1, 1], replies
    ok, = [r for r in replies if r["status"] == "ok"]
    for reply in replies:
        if reply != ok:
            assert reply["error"]["code"] == "already_submitted", reply
            assert reply["next"]["arguments"]["id"] == req["id"]
    saved = local("request.read", id=req["id"])
    assert saved["state"] == "finished" and saved["result"]["task"] == ok["task"]
    assert saved["result"]["data"]["execution"] == ok["data"]["execution"]
    assert cli("wait", ok["data"]["target"], "--exit", "--timeout", "5s") == "0"
    assert output.read_text() == "private-launch\n"
    assert "private-launch" not in str(saved)
    assert len(local("task.activity", task=task)["events"]) == 3
    local("task.leave", task=task)


def messages(host):
    fixture = Path(__file__).with_name("fake_acp_agent.py").resolve()
    broker = cli("acp", "--serve", "--cwd", str(project), "--", sys.executable, str(fixture))
    try:
        rows = []
        for req in [request("message.send", target=broker, text="private message"),
                    request("agent.delegate", agent=broker, message="private assignment")]:
            delivery = host.action("request.submit", **req)["data"]["delivery"]
            receipt = host.action("request.read", id=req["id"])["data"]
            assert "private" not in str(receipt)
            assert receipt["result"]["data"]["delivery"]["id"] == delivery["id"]
            rows.append(delivery["id"])
            replay = host.action("request.submit", expect="error", **req)
            assert replay["error"]["code"] == "already_submitted"
        recorded = host.action("message.received", target=broker)["data"]["messages"]
        assert sorted(row["id"] for row in recorded) == sorted(rows), recorded
    finally:
        cli("end", broker)


def terminal(host):
    fixture = Path(__file__).with_name("mcp_terminal.py").resolve()
    log = Path.cwd() / "input"
    launch = request("process.launch", mode="pty", cols=64, rows=15,
                     argv=[sys.executable, str(fixture), "fixture", str(log)])
    live = host.action("request.submit", **launch)
    target = live["data"]["target"]
    saved = host.linked_action("request.submit", live, "request.read", "request")["data"]
    execution = saved["result"]["data"]["execution"]
    assert execution == host.action("process.observe", target=target)["data"]["execution"]
    cli("wait", target, "--match", "READY", "--timeout", "5s")
    step = request("step", target=target, events=[{"text": "first"}, {"key": "Enter"}],
                   when={"match": "absent", "timeout_ms": 100}, observe={"format": "json"})
    for bad in ({}, {"execution": {"id": "stale"}}):
        err = host.action("request.submit", expect="error", **step, **bad)
        assert err["error"]["code"] == "run_changed", err
    step["execution"] = execution
    read = host.action("request.read", id=step["id"], wait_ms=5000, background=True, expect="accepted")
    other = Client("--broker")
    try:
        sent = other.action("request.submit", **step, expect="timeout")
        assert "first confirmation" in str(sent), sent
    finally:
        other.close()
    result = host.follow(read["data"]["id"])["data"]
    assert result["state"] == "finished" and result["result"]["status"] == "timeout", result
    assert result["result"]["data"]["delivery"] == "sent" and "first" not in str(result)
    duplicate = host.action("request.submit", **step, expect="error")
    assert duplicate["error"]["code"] == "already_submitted", duplicate
    wrong = Client("--session", "other")
    try:
        denied = wrong.action("request.read", id=step["id"], expect="error")
        assert denied["error"]["code"] == "request_missing", denied
    finally:
        wrong.close()
    # Lose the submitting host after delivery but before the wait completes.
    step["id"] = secrets.token_hex(16)
    step["arguments"].update(events=[{"text": "armed"}, {"key": "Enter"}],
                             when={"match": "absent", "timeout_ms": 60000})
    other = Client("--broker")
    try:
        other.action("request.submit", **step, expect="accepted", background=True)
        cli("wait", target, "--match", "waiting for cancellation", "--timeout", "5s")
    finally:
        other.proc.kill()
        other.proc.wait(timeout=5)
    assert host.action("request.read", id=step["id"], wait_ms=1)["data"]["state"] == "unknown"
    duplicate = host.action("request.submit", expect="error", **step)
    assert duplicate["error"]["code"] == "already_submitted"
    host.action("step", target=target, events=[{"text": "done"}, {"key": "Enter"}],
                when={"exit": True, "timeout_ms": 5000})
    assert log.read_bytes() == b"first\rarmed\rdone\r"
    marker, = Path.home().rglob(step["id"])
    for file in marker.parent.iterdir():
        raw = file.read_bytes()
        assert all(token not in raw for token in (b"private-launch", b"first", b"armed")), raw


project = Path.home() / "recover"
project.mkdir()
os.chdir(project)
launch()
client = Client("--broker")
try:
    messages(client)
    terminal(client)
finally:
    client.close()
print("request recovery checks passed")
