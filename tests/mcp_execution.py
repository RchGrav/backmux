"""Exercise saved execution references across independent MCP hosts."""
import json
import os
import sys
from pathlib import Path

from mcp_driver import Client, cli


def observe(client, target):
    record = client.action("process.observe", target=target)["data"]
    ref = record["execution"]
    assert ref["process"] == record["id"] and ref["store"] == record["store"]
    assert len(ref["id"]) == 32 and len(ref["store"]) == 16
    assert record["records_exit"] and record["state"] == "running", record
    native = json.loads(cli("info", "--json", target))
    details = client.action("process.info", target=target)["data"]
    for key in ("id", "name", "state", "pid", "execution_id"):
        assert details[key] == native[key], (key, details)
    assert native["execution_id"] == ref["id"]
    inspected = client.action("process.inspect", target=target)["data"]
    assert inspected["cli_status"] == 0 and inspected["stderr"] == ""
    assert json.loads(inspected["stdout"]) == [inspected["record"]]
    assert inspected["record"] == json.loads(cli("inspect", target))[0]
    return ref


def restored_wait():
    gate = Path.home() / "pause"
    marker = Path.home() / "second"
    os.mkfifo(gate)
    target = cli("server", "-w", "--name", "first", "-e", "BM_CHECK=visible", "--", "sh", "-c",
                 'if test -f "$1"; then exit 42; fi; read x < "$2"; exit 19',
                 "sh", str(marker), str(gate))
    host = Client("--control")
    try:
        saved = json.dumps(observe(host, "first"))
        assert "BM_CHECK=visible" in json.loads(cli("inspect", target))[0]["Config"]["Env"]
    finally:
        host.close()
    masked = Client("--control", env=dict(os.environ, BACKMUX_MASK_ENV="1"))
    try:
        result = masked.action("process.inspect", target=target)["data"]
        assert "BM_CHECK=[masked]" in result["record"]["Config"]["Env"]
        assert "BM_CHECK=visible" not in json.dumps(result)
    finally:
        masked.close()
    host = Client("--control")
    try:
        # Start a wait by name, then reuse the name and the original record.
        job = host.action("wait", target="first", background=True, expect="accepted")["data"]
        assert job["execution"] == json.loads(saved)
        cli("rename", "first", "renamed")
        cli("server", "-w", "--name", "first", "--", "sh", "-c", "exit 71")
        assert cli("wait", "first", "--timeout", "5s") == "71"
        marker.touch()
        gate.write_text("finish\n")
        assert cli("wait", target, "--timeout", "5s") == "19"
        cli("recall", target)
        assert cli("wait", "renamed", "--timeout", "5s") == "42"
        exit_event = host.follow(job["id"])
        assert exit_event["data"]["exit_code"] == 19 and exit_event["data"]["execution"] == job["execution"]
    finally:
        host.close()

    # Neither the process name nor the host's temporary operation handle
    # participates in this new connection's wait.
    restored = Client("--broker")
    try:
        ref = json.loads(saved)
        old = restored.linked_action("process.observe", {"data": {"execution": ref}},
                                     "wait", "execution")["data"]
        assert old["historical"] and old["exit_code"] == 19 and old["execution"] == ref, old
        current = restored.action("wait", target=target)["data"]
        assert not current["historical"] and current["exit_code"] == 42
        assert current["execution"]["id"] != ref["id"]
        for field, code in (("store", "store_changed"), ("id", "run_changed")):
            changed = dict(ref)
            changed[field] = ("a" if ref[field][0] != "a" else "b") + ref[field][1:]
            reply = restored.action("wait", target=changed, expect="error")
            assert reply["error"]["code"] == code and "exit_code" not in reply["data"], reply
        restored.invalid(action="wait", arguments=dict(target=dict(ref, path="/")))
        bad = restored.action("wait", target=ref, when=dict(match="x"), expect="error")
        assert bad["error"]["code"] == "invalid_operand"
        cli("delete", target)
        missing = restored.action("wait", target=ref, expect="error")
        assert missing["error"]["code"] == "not_found", missing
    finally:
        restored.close()


def removed_wait():
    gate = Path.home() / "gate"
    os.mkfifo(gate)
    host = Client("--control")
    try:
        saved = []
        for code in (51, 72):
            target = cli("server", "-w", "--rm", "--name", "short", "--", "sh", "-c",
                         'read x < "$1"; exit "$2"', "sh", str(gate), str(code))
            ref = observe(host, target)
            saved.append((ref, code))
            timeout = host.action("wait", target=ref, when=dict(timeout_ms=10), expect="timeout")
            assert timeout["error"]["code"] == "timeout", timeout
            job = host.action("wait", target=ref, background=True, expect="accepted")["data"]["id"]
            host.action("operation.cancel", id=job)
            assert host.follow(job)["status"] == "cancelled"
            assert host.action("process.observe", target=target)["data"]["state"] == "running"
            gate.write_text("done\n")
            result = host.action("wait", target=ref, when=dict(timeout_ms=5000))["data"]
            assert result["execution"] == ref and result["exit_code"] == code, result
            assert not (Path.home() / ".local/state/backmux" / (target + ".json")).exists()
        # A coarse filesystem can give both notes the same timestamp.
        directory = Path.home() / ".local/state/backmux"
        notes = [directory / ('.' + ref["process"] + '.exit.tmp') for ref, _ in saved]
        stamp = notes[1].stat().st_mtime_ns
        for note in notes:
            os.utime(note, ns=(stamp, stamp))
        assert cli("wait", "short", "--timeout", "5s") == "72"
        # Copying the earlier file later must not change publication order.
        os.utime(notes[0], ns=(stamp, stamp + 1_000_000_000))
        assert cli("wait", "short", "--timeout", "5s") == "72"
    finally:
        host.close()

    host = Client("--broker")
    try:
        for ref, code in saved:
            old = host.action("wait", target=ref)["data"]
            assert old["historical"] and old["exit_code"] == code and old["execution"] == ref, old
        mixed = dict(saved[0][0], id=saved[1][0]["id"])
        error = host.action("wait", target=mixed, expect="error")
        assert error["error"]["code"] == "not_found"
    finally:
        host.close()


def observed_ports():
    if not sys.platform.startswith("linux"):
        return
    listener = """import socket
s = socket.socket()
s.bind(("127.0.0.1", 0))
s.listen()
print("listening", flush=True)
input()
"""
    target = cli("detach", "--name", "listener", "--", "python3", "-c", listener)
    host = Client("--control")
    try:
        cli("wait", target, "--match", "listening", "--timeout", "5s")
        endpoint = cli("ports", target)
        assert endpoint.startswith("127.0.0.1:") and endpoint.endswith("/tcp")
        result = host.action("process.ports", target="listener")["data"]
        assert result["ports"] == [endpoint] and result["partial"] is False, result
        assert result["stdout"] == endpoint + "\n" and result["cli_status"] == 0
        stats = host.action("process.stats", target="listener")["data"]
        native = json.loads(cli("stats", "--no-stream", "--format", "json", target))
        assert json.loads(stats["stdout"]) == stats["stats"]
        for key in ("ID", "Name", "PIDs"):
            assert stats["stats"][key] == native[key], stats
        assert stats["execution"]["process"] == target
        assert stats["rss_bytes"] > 0 and stats["cpu_percent"] >= 0, stats
        job = host.action("process.stats", target=target, background=True, expect="accepted")["data"]
        host.action("operation.cancel", id=job["id"])
        assert host.follow(job["id"])["status"] == "cancelled"
        cli("send", target, "-k", "Enter")
        assert cli("wait", target, "--timeout", "5s") == "0"
        ended = host.action("process.ports", target=target)["data"]
        assert ended["ports"] == [] and ended["partial"] is False and ended["stdout"] == ""
        ended = host.action("process.stats", target=target)["data"]
        assert ended["cpu_percent"] is None and ended["rss_bytes"] is None
        assert ended["stats"]["PIDs"] is None and ended["execution"] == stats["execution"]
    finally:
        host.close()


observed_ports()
restored_wait()
removed_wait()
