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
    req["id"] = local("request.id")["id"]
    recovery = local("script.run", pause_before="request.read", inputs={"id": req["id"]},
                     source='r = request.read(id=inputs["id"])\nwait(target=r["result"]["data"]["execution"])')
    args = [binary, "bmux", "request.submit", json.dumps(req)]
    workers = [subprocess.Popen(args, stdout=subprocess.PIPE, text=True) for _ in range(4)]
    replies = [json.loads(child.communicate(timeout=15)[0]) for child in workers]
    assert sorted(child.returncode for child in workers) == [0, 1, 1, 1], replies
    ok, = [r for r in replies if r["status"] == "ok"]
    for reply in replies:
        if reply != ok:
            assert reply["error"]["code"] == "already_submitted", reply
            assert reply["next"]["arguments"]["id"] == req["id"]
    restored = local("script.resume", checkpoint=recovery["checkpoint"])
    assert restored["value"]["exit_code"] == 0 and restored["calls"] == ["request.read", "wait"]
    local("script.discard", checkpoint=recovery["checkpoint"])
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
        group = request("message.send", targets=[broker], cc=["unknown-cc"], text="private group")
        invalid = request("message.send", targets=[broker], cc=["recipient@remote"], text="rejected")
        err = host.action("request.submit", expect="error", **invalid)
        assert err["error"]["code"] == "invalid_request", err
        task = host.action("task.create", title="Check copies", select=True)["data"]["task"]["id"]
        failed = host.action("request.submit", expect="error", **group)
        rows.append(failed["data"]["deliveries"][0]["id"])
        result = host.action("request.read", id=group["id"])["data"]["result"]
        sent, copy = result["data"]["deliveries"]
        assert sent["role"] == "to" and sent["id"] == rows[-1] and sent["process"] == broker
        assert copy["role"] == "cc" and copy["status"] == "failed" and result["data"]["failed"] == 1
        assert "private group" not in str(result) and "unknown-cc" not in str(result)
        activity = host.action("task.activity", task=task)["data"]["events"][-1]["detail"]
        assert activity["deliveries"] == [sent, copy]
        host.action("task.leave", task=task)
        assert host.action("request.submit", expect="error", **group)["error"]["code"] == "already_submitted"
        recorded = host.action("message.received", target=broker)["data"]["messages"]
        assert sorted(row["id"] for row in recorded) == sorted(rows), recorded
    finally:
        cli("end", broker)


def scripts(host):
    output = Path.cwd() / "script-output"
    item = request("process.launch", mode="job", argv=[
        "sh", "-c", 'echo script >> "$1"; exit 19', "sh", str(output)])
    key = item["id"] = host.action("request.id")["data"]["id"]
    assert len(key) == 32 and key == key.lower() and int(key, 16) >= 0
    code = 'request.submit(id=inputs["key"])'
    option = dict(source=code, inputs={"key": key}, requests=[item])
    for invalid in [
        dict(requests=[item, item]),
        dict(requests=[item, request("script.run", source="1")]),
        dict(requests=[item, request("process.launch", mode="pty", host="remote", argv=["x"])]),
        dict(requests=[item, request("message.send", target="somebody@host", text="x")]),
        dict(allow=["wait"]),
        dict(inputs={"key": secrets.token_hex(16)}),
        dict(source='request.submit(id=inputs["key"], arguments={"argv":["x"]})')
    ]:
        host.action("script.run", **(option | invalid), expect="error")
    host.invalid(action="script.run", arguments=option | {"pause_before": "wait"})
    host.invalid(action="script.run", arguments=option | {"requests": [item] * 65})
    host.action("script.run", source=code, inputs={"key": key}, expect="error")
    host.action("script.run", source="1", allow=["request.submit"], expect="error")
    missing = host.action("request.read", id=key, expect="error")
    assert missing["error"]["code"] == "request_missing" and not output.exists()
    spec = host.action("script.run", requests=[item],
                       source='script.catalog(method="request.submit")')["data"]["value"]
    assert spec["actions"][0]["inputSchema"]["properties"] == {"id": {"type": "string", "enum": [key]}}
    assert "script-output" not in str(spec)
    source = f'job = {code}\nwait(target=job["execution"], when={{"timeout_ms": 5000}})'
    methods = ["request.submit", "wait"]
    task = host.action("task.create", title="Run scripted job", select=True)["data"]["task"]["id"]
    recovery = local("script.run", pause_before="task.activity", inputs={"task": task},
                     source='task.activity(task=inputs["task"])')
    job = host.action("script.run", background=True, expect="accepted", allow=methods,
                      **(option | {"source": source}))
    host.action("task.leave", task=task)
    result = host.follow(job["data"]["id"])
    assert result["status"] == "ok" and result["data"]["calls"] == methods, result
    value = result["data"]["value"]
    assert value["exit_code"] == 19 and output.read_text() == "script\n"
    recovered = host.action("script.run", inputs={"id": key},
                            source='request.read(id=inputs["id"])')["data"]["value"]["result"]
    assert recovered["data"]["execution"] == value["execution"]
    assert recovered["task"]["id"] == task
    retry = host.action("script.run", **option, expect="error")
    assert retry["error"]["code"] == "already_submitted" and output.read_text() == "script\n"
    resumed = local("script.resume", checkpoint=recovery["checkpoint"])
    assert "process.launch" in [row["action"] for row in resumed["value"]["events"]]
    local("script.discard", checkpoint=recovery["checkpoint"])
    # The local client validates the same frozen request before starting Monty.
    item["id"] = secrets.token_hex(16)
    cli_result = local("script.run", source=source, requests=[item], inputs={"key": item["id"]})
    assert cli_result["value"]["exit_code"] == 19 and output.read_text() == "script\nscript\n"


def continuation(host):
    output = Path.cwd() / "checkpoint-launches"
    grants = [request("process.launch", mode="job", argv=[
        "sh", "-c", 'echo "$1" >> "$2"; echo ready; echo "$1" >&2; exit "$1"', "sh", str(status), str(output)])
        for status in (17, 31)]
    keys = [r["id"] for r in grants]
    args = dict(requests=grants, inputs={"ids":keys}, pause_after_requests="wait",
                allow=["request.submit", "script.catalog", "wait", "logs.read", "logs.search"])
    source = """
first = request.submit(id=inputs["ids"][0])
first_exit = wait(target=first["execution"], when={"timeout_ms": 5000})["exit_code"]
remaining = script.catalog(method="request.submit")["actions"][0]["inputSchema"]["properties"]["id"]["enum"]
second = request.submit(id=inputs["ids"][1])
print("submitted")
last = wait(target=second["execution"], when={"timeout_ms": 5000})
job = last["execution"]
out = logs.read(target=job)
page = logs.search(target=job, limit=1)
tail = logs.search(target=job, cursor=page["cursor"])
[first_exit, remaining, last, script.catalog()["actions"], out, page, tail]
"""
    host.invalid(action="script.run", arguments=dict(source=source, pause_after_requests="wait"))
    host.invalid(action="script.run", arguments=dict(args, source=source, pause_before="wait"))
    host.invalid(action="script.run", arguments=dict(args, source=source, pause_after_requests="request.submit"))
    host.action("script.run", **dict(args, source=source, allow=["request.submit"]), expect="error")
    assert not output.exists()
    saved = local("script.run", source=source, **args)
    assert saved["pending"] == "wait", saved
    assert saved["calls"] == ["request.submit", "wait", "script.catalog", "request.submit"]
    receipt = local("request.read", id=keys[1])["result"]["data"]
    # Each CLI call opens a fresh host. Repeat the observation and verify
    # that neither launch nor the print runs again.
    for _ in range(2):
        resumed = local("script.resume", checkpoint=saved["checkpoint"])
        original, ids, result, allowed, out, page, tail = resumed["value"]
        assert original == 17 and ids == [keys[1]]
        assert resumed["calls"] == saved["calls"] + ["wait", "logs.read", "logs.search", "logs.search", "script.catalog"]
        assert resumed["stdout"] == "submitted\n"
        assert result["exit_code"] == 31 and result["execution"] == receipt["execution"]
        assert {a["name"] for a in allowed} == {"script.catalog", "wait", "logs.read", "logs.search"}
        assert out["stdout"] == "ready\n" and out["stderr"] == "31\n"
        assert [line["text"] for part in (page, tail) for line in part["lines"]] == ["ready\n", "31\n"]
        assert tail["eof"] and out["execution"] == page["execution"] == tail["execution"] == receipt["execution"]
        assert output.read_text() == "17\n31\n"
    local("script.discard", checkpoint=saved["checkpoint"])

    # A retained Python binding cannot restore permission to submit.
    item = request("process.launch", mode="job", argv=["true"])
    code = """
submit = request.submit
job = submit(id=inputs["key"])
wait(target=job["execution"])
submit(id=inputs["key"])
"""
    job = host.action("script.run", source=code, requests=[item], pause_after_requests="wait",
                      inputs={"key":item["id"]}, background=True, expect="accepted")
    paused = host.follow(job["data"]["id"])["data"]
    fresh = Client("--broker")
    try:
        denied = fresh.action("script.resume", checkpoint=paused["checkpoint"], expect="error")
        assert denied["error"]["code"] == "access_denied", denied
        fresh.action("script.discard", checkpoint=paused["checkpoint"])
    finally:
        fresh.close()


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
    # A script failure after a successful send must leave the receipt intact.
    second = request("step", target=target, events=[{"text": "second"}, {"key": "Enter"}],
                     when={"match": "next step", "timeout_ms": 5000})
    second["execution"] = execution
    script = dict(source='request.submit(id=inputs["id"])\n1 / 0',
                  inputs={"id": second["id"]}, requests=[second])
    failed = host.action("script.run", expect="error", **script)
    assert failed["error"]["code"] == "script_error", failed
    saved = host.action("request.read", id=second["id"])["data"]["result"]
    assert saved["status"] == "ok" and saved["data"]["delivery"] == "sent"
    replay = host.action("script.run", expect="error", **script)
    assert replay["error"]["code"] == "already_submitted", replay
    switch = request("step", target=target, events=[{"text":"switch"}, {"key":"Enter"}],
                     when={"match":"primary frame", "timeout_ms":5000})
    switch["execution"] = execution
    code = """
before = process.observe(target=inputs["target"])
sent = request.submit(id=inputs["id"])
delivery = request.read(id=inputs["id"])["result"]
screen = screenshot(target=inputs["target"], format="text")
[before["execution"], sent["delivery"], delivery["data"]["delivery"], screen["text"]]
"""
    paused = local("script.run", source=code, pause_after_requests="request.read",
                   requests=[switch], inputs={"id": switch["id"], "target":target})
    assert paused["calls"] == ["process.observe", "request.submit"]
    for _ in range(2):
        resumed = local("script.resume", checkpoint=paused["checkpoint"])
        original, sent, recovered, screen = resumed["value"]
        assert original == execution and sent == recovered == "sent"
        assert screen == host.action("screenshot", target=target, format="text")["data"]["text"]
        assert "primary frame" in screen and log.read_bytes() == b"first\rsecond\rswitch\r"
    local("script.discard", checkpoint=paused["checkpoint"])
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
    assert log.read_bytes() == b"first\rsecond\rswitch\rarmed\rdone\r"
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
    scripts(client)
    continuation(client)
    messages(client)
    terminal(client)
finally:
    client.close()
print("request recovery checks passed")
