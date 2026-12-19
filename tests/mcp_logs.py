"""Check local log identity, live output, and retained bytes against the CLI."""
import json
import os
import signal
from pathlib import Path
import subprocess

from mcp_driver import Client, binary, cli


def collect(host, job, cursor, until=None):
    streams = {"stdout": "", "stderr": ""}
    while True:
        result = host.action("operation.read", id=job, cursor=cursor, wait_ms=5000)
        assert result["cursor"] != cursor, result
        cursor = result["cursor"]
        data = result["data"]
        for event in data["events"]:
            if "stream" in event:
                streams[event["stream"]] += event["text"]
        if until and until in streams["stdout"]:
            return streams, cursor
        if data["state"] != "running" and not data["has_more"]:
            assert data["result"]["status"] == "ok", data
            return streams, data["result"]["data"]


def check(host):
    missing = host.action("logs.read", target="missing", expect="error")
    assert missing["error"]["code"] == "not_found", missing
    gate = Path.home() / "gate"
    os.mkfifo(gate)
    script = 'echo START; read -r line < "$1"; echo "$line"; echo DETAIL42 >&2; exit 17'
    launched = host.action("process.launch", mode="job", name="writer",
                           argv=["sh", "-c", script, "sh", str(gate)])["data"]
    target = launched["target"]
    started = host.action("logs.read", target="writer", follow=True, expect="accepted")
    assert started["data"]["process"] == target, started
    assert started["data"]["execution"] == launched["execution"], started
    job = started["data"]["id"]
    first, cursor = collect(host, job, "1", "START")
    assert first["stdout"] == "START\n", first
    cli("rename", target, "renamed")
    snapshot = host.action("logs.read", target="renamed")["data"]
    assert snapshot["stdout"] == first["stdout"] and snapshot["stderr"] == "", snapshot
    gate.write_text("résumé 完了\n")
    rest, end = collect(host, job, cursor)
    assert rest == {"stdout": "résumé 完了\n", "stderr": "DETAIL42\n"}, rest
    assert end["execution"] == launched["execution"], end
    assert host.action("wait", target=target)["data"]["exit_code"] == 17
    native = subprocess.run([binary, "logs", target], capture_output=True, check=True)
    read = host.action("logs.read", target=target)
    for channel in ("stdout", "stderr"):
        output = getattr(native, channel)
        assert read["data"][channel].encode() == output
        assert read["data"][channel + "_bytes"] == end[channel + "_bytes"] == len(output)
    background = host.action("logs.read", target=target, background=True, expect="accepted")
    assert host.follow(background["data"]["id"]) == read
    page = host.linked_action("logs.read", read, "logs.search", "process", query="DETAIL42")
    waited = host.linked_action("logs.search", page, "wait", "execution")
    assert waited["data"]["exit_code"] == 17, waited
    assert page["data"]["execution"] == end["execution"], page
    assert page["data"]["lines"][0]["text"] == "DETAIL42\n", page
    cli("vault", "create", "log-test", input="DETAIL42")
    try:
        masked = host.action("logs.read", target=target)["data"]
        value = host.action("script.run", source='logs.read(target=inputs["job"])',
                            inputs={"job": end["execution"]})["data"]["value"]
        assert value == masked, value
        assert "DETAIL42" not in str(masked) and "[secret:log-test]" in masked["stderr"], masked
    finally:
        cli("vault", "delete", "log-test")


def replaced_execution(host):
    gate = Path.home() / "resume"
    marker = Path.home() / "recalled"
    os.mkfifo(gate)
    script = 'if test -e "$2"; then echo SECOND; exit; fi; echo FIRST; read x < "$1"'
    target = cli("server", "-w", "--name", "original", "--", "sh", "-c", script,
                 "sh", str(gate), str(marker))
    started = host.action("logs.read", target=target, follow=True, expect="accepted")["data"]
    _, cursor = collect(host, started["id"], "1", "FIRST")
    # Stop the test host until the replacement has appended to the same log.
    host.proc.send_signal(signal.SIGSTOP)
    try:
        os.waitpid(host.proc.pid, os.WUNTRACED)
        marker.touch()
        gate.write_text("done\n")
        assert cli("wait", target, "--timeout", "5s") == "0"
        cli("recall", target)
        assert cli("wait", target, "--timeout", "5s") == "0"
    finally:
        host.proc.send_signal(signal.SIGCONT)
    end = host.action("operation.read", id=started["id"], cursor=cursor, wait_ms=5000)["data"]
    assert "SECOND" not in str(end), end
    assert end["result"]["error"]["code"] == "run_changed", end
    assert end["result"]["data"]["execution"] == started["execution"]
    current = host.action("logs.read", target=target)["data"]
    assert current["execution"] != started["execution"]
    assert current["stdout"] == "FIRST\nSECOND\n", current

    wanted = current["execution"]
    observed = host.action("process.observe", target="original")
    read = host.linked_action("process.observe", observed, "logs.read", "execution")
    assert read["data"]["stdout"] == "SECOND\n", read
    page = host.linked_action("logs.read", read, "logs.search", "execution")
    assert page["data"]["lines"] == [{"id":"line-0", "text":"SECOND\n"}], page
    assert host.linked_action("logs.search", page, "logs.read", "execution") == read
    follow = host.action("logs.read", target=wanted, follow=True, expect="accepted")["data"]
    streams, receipt = collect(host, follow["id"], "1")
    assert receipt["execution"] == wanted and streams["stdout"] == "SECOND\n"
    for method, reply in [("logs.read", read), ("logs.search", page)]:
        assert json.loads(cli("api", method, json.dumps({"target": wanted}))) == reply
        result = host.action("script.run", source=method+'(target=inputs["job"])',
                             inputs={"job": wanted})["data"]["value"]
        assert result == reply["data"], result
        for ref, code in [(started["execution"], "run_changed"),
                          (dict(wanted, store="f" * 16), "store_changed")]:
            stale = host.action(method, target=ref, expect="error")
            assert stale["error"]["code"] == code and "SECOND" not in str(stale), stale
            stale = host.action("script.run", source=method+'(target=inputs["job"])',
                                inputs={"job": ref}, expect="error")
            assert stale["error"]["code"] == code and "SECOND" not in str(stale), stale
        host.invalid(action=method, arguments={"target": {"process": target}})
        bad = host.action(method, target=dict(wanted, id="bad"), expect="error")
        assert bad["error"]["code"] == "invalid_target", bad


client = Client("--control")
try:
    check(client)
    replaced_execution(client)
finally:
    client.close()
