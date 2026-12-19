"""Verify owner selection with identical names in two Backmux stores."""
import json
import os
from pathlib import Path
import select

from mcp_driver import cli
from mcp_peer_stream import live_reads
from mcp_peer_termination import peer_termination


def peer_reads(client, env):
    action = client.action
    for owner, options in [("local", {}), ("owner", {"env": env})]:
        cli("run", "--name", "samejob", "--", "sh", "-c",
            f"echo {owner}; echo 'detail\"42' >&2", **options)
    local = action("logs.read", target="samejob")["data"]
    assert local["stdout"] == "local\n", local
    remote = action("logs.read", target="samejob", machine="box")
    data = remote["data"]
    assert data["machine"] == "box" and data["store"] != local["store"], data
    assert data["stdout"] == "owner\n" and data["stderr"] == 'detail"42\n', data
    assert data["stdout_bytes"] == 6 and data["stderr_bytes"] == 10, data
    assert data["execution"]["process"] == data["process"], data
    assert action("logs.read", target="samejob@box") == remote
    assert action("logs.read", target=data["execution"], machine="box") == remote
    for method in ("logs.read", "logs.search"):
        stale = action(method, machine="box", target=dict(data["execution"], store=local["store"]),
                       expect="error")
        assert stale["error"]["code"] == "store_changed" and "owner\n" not in str(stale), stale
    job = action("logs.read", target="samejob@box", background=True, expect="accepted")
    assert client.follow(job["data"]["id"]) == remote
    page = action("logs.search", target="samejob@box", query="owner")["data"]
    assert page["execution"] == data["execution"] and page["machine"] == "box", page
    linked = client.linked_action("logs.read", remote, "logs.search", "process", query="owner")
    assert action("logs.search", target=data["execution"], machine="box", query="owner")["data"] == page
    assert linked["data"] == page, linked
    assert client.linked_action("logs.search", linked, "logs.read", "process") == remote
    empty = action("message.received", target="samejob@box")["data"]
    assert empty["messages"] == [] and empty["process"] == data["process"], empty
    missing = action("message.received", machine="box", target="samejob", id="000000", expect="error")
    assert missing["error"]["code"] == "not_found" and missing["data"]["machine"] == "box", missing
    client.invalid(action="logs.read", arguments=dict(target="samejob@box", machine="local"))
    absent = action("logs.read", target="samejob", machine="absent", expect="error")
    assert absent["error"]["code"] == "peer_unavailable", absent

    cli("vault", "create", "owner-test", input='detail"42')
    try:
        masked = action("logs.read", target="samejob@box")["data"]
        assert masked["stderr"] == "[secret:owner-test]\n", masked
        assert masked["stderr_bytes"] == len(masked["stderr"].encode()), masked
        inspected = action("process.inspect", target="samejob@box")["data"]
        assert json.loads(inspected["stdout"]) == [inspected["record"]]
        assert "[secret:owner-test]" in inspected["stdout"]
        page_masked = action("logs.search", target="samejob@box")
        assert page_masked["data"]["lines"][-1]["text"] == masked["stderr"], page_masked
        assert int(page_masked["cursor"]) == data["stdout_bytes"] + data["stderr_bytes"]
        end = action("logs.search", target="samejob@box", cursor=page_masked["cursor"])
        assert end["data"]["eof"] and not end["data"]["lines"], end
    finally:
        cli("vault", "delete", "owner-test")

    log = Path(env["HOME"]) / ".local/state/backmux" / f'{data["process"]}.msgs'
    log.write_text("abcd01 1234567890 0 - " + b"owner entry".hex() + "\n")
    try:
        history = action("message.received", target="samejob@box")
        detail = client.linked_action("message.received", history, "message.received", "process")
        assert detail["data"]["message"]["text"] == "owner entry", detail
        assert detail["data"]["machine"] == "box", detail
    finally:
        log.unlink()
    restored_wait(client, env, remote, linked)
    cancel_peer_read(client)
    live_reads(client, env)
    peer_termination(client, env)
    large_snapshots(client, env)


def cancel_peer_read(client):
    ready = Path.home() / "peer-ready"
    os.mkfifo(ready)
    gate = os.open(ready, os.O_RDWR | os.O_NONBLOCK)
    script = 'read -r init; echo "$$" > "$1"; exec sleep 30'
    client.action("remote.add", machine="blocked", command=["sh", "-c", script, "peer", str(ready)])
    try:
        job = client.action("logs.read", machine="blocked", target="samejob",
                            background=True, expect="accepted")["data"]["id"]
        assert select.select([gate], [], [], 6)[0], "remote call did not arrive"
        pid = int(os.read(gate, 80))
        assert os.getpgid(pid) == pid
        client.action("operation.cancel", id=job)
        result = client.follow(job)
        assert result["status"] == "cancelled", result
        try:
            os.kill(pid, 0)
        except ProcessLookupError:
            pass
        else:
            raise AssertionError("transport still running after cancellation")
    finally:
        os.close(gate)
        client.action("remote.rm", machine="blocked")


def restored_wait(client, env, snapshot, page):
    from mcp_driver import Client

    selected = client.action("process.observe", machine="box", target="samejob")
    assert client.action("process.observe", target="samejob@box") == selected
    rows = client.action("process.list", machine="box", name="samejob")
    assert client.linked_action("process.list", rows, "process.observe", "process") == selected
    spec = json.loads(client.tool("backmux_describe", target="backmux", action="process.observe"))
    for link in spec["resultLinks"]:
        if link["action"] in ("process.end", "process.stop", "process.kill"):
            assert link["optionalArguments"] == {"machine": "data.machine"}, link
    process_queries(client, selected)
    wanted = selected["data"]["execution"]
    assert wanted == snapshot["data"]["execution"]
    cli("set", "samejob", "args", "--", "-c", "exit 23", env=env)
    owner = Client("--control", env=env)
    try:
        recalled = owner.action("process.recall", target="samejob", expect="error")
        current = recalled["data"]["execution"]
        assert current["process"] == wanted["process"] and current != wanted
    finally:
        owner.close()

    reader = Client("--control")
    try:
        done = reader.action("wait", machine="box", target=wanted)
        assert done["data"]["execution"] == wanted and done["data"]["historical"], done
        assert done["data"]["exit_code"] == 0 and done["data"]["machine"] == "box", done
        for source, reply in [("process.observe", selected), ("logs.read", snapshot),
                              ("logs.search", page), ("wait", done)]:
            assert reader.linked_action(source, reply, "wait", "execution") == done
        job = reader.action("wait", machine="box", target=current, background=True, expect="accepted")
        assert job["data"]["execution"] == current and job["data"]["machine"] == "box", job
        result = reader.follow(job["data"]["id"])
        assert result["data"]["execution"] == current and result["data"]["exit_code"] == 23, result
        other = dict(wanted, store="0123456789abcdef")
        mismatch = reader.action("wait", machine="box", target=other, expect="error")
        assert mismatch["error"]["code"] == "store_changed", mismatch
        assert mismatch["data"]["machine"] == "box" and mismatch["data"]["execution"] == other
        reassigned_owner(reader, env, wanted)
        wrong_completion(reader, wanted, current)
        wrong = reader.action("wait", target=wanted, expect="error")
        assert wrong["error"]["code"] == "store_changed", wrong
    finally:
        reader.close()


def wrong_completion(reader, wanted, current):
    # Simulate an owner that returns the replacement launch for the old reference.
    body = dict(status="ok", data=dict(exit_code=23, execution=current))
    response = json.dumps(dict(jsonrpc="2.0", id=2, result=dict(structuredContent=body)))
    script = 'read -r init; read -r ready; read -r call; echo "$1"'
    reader.action("remote.add", machine="stale", command=["sh", "-c", script, "owner", response])
    try:
        error = reader.action("wait", machine="stale", target=wanted, expect="error")
        assert error["error"]["code"] == "invalid_output" and "exit_code" not in error["data"], error
    finally:
        reader.action("remote.rm", machine="stale")


def reassigned_owner(client, env, wanted):
    remote = ["env", *(f"{key}={env[key]}" for key in ("PATH", "HOME", "BACKMUX_ACTOR_HOME")), "sh", "-c"]
    local = ["env", f"PATH={env['PATH']}", "sh", "-c"]
    client.action("remote.add", machine="moving", command=remote)
    try:
        args = dict(machine="moving", target=wanted)
        original = client.action("wait", **args)
        client.action("remote.add", machine="moving", command=local)
        refused = client.action("process.end", **args, expect="error")
        assert refused["error"]["code"] == "store_changed" and refused["data"]["execution"] == wanted
        mismatch = client.action("wait", **args, expect="error")
        job = client.action("wait", **args, background=True, expect="accepted")
        for reply in (mismatch, client.follow(job["data"]["id"])):
            assert reply["error"]["code"] == "store_changed", reply
            assert reply["data"]["execution"] == wanted, reply
        client.action("remote.add", machine="moving", command=remote)
        assert client.action("wait", **args) == original
    finally:
        client.action("remote.rm", machine="moving")


def large_snapshots(client, env):
    import sys
    from mcp_driver import Client

    owner = Client("--control", env=env)
    try:
        for name, count, err, byte in (("bothfull", 8, 8, 120), ("escaped", 3, 0, 34),
                                       ("toolarge", 9, 0, 120)):
            code = (f"import sys; sys.stdout.buffer.write(bytes([{byte}])*({count}<<20));"
                    f"sys.stderr.buffer.write(b'y'*({err}<<20))")
            run = owner.action("process.launch", mode="job", name=name, argv=[sys.executable, "-c", code])
            execution = run["data"]["execution"]
            owner.action("wait", target=execution)
            if count > 8:
                reply = client.action("logs.read", machine="box", target=name, expect="error")
                assert reply["error"]["code"] == "output_limit", reply
                continue
            data = client.action("logs.read", machine="box", target=name)["data"]
            assert data["execution"] == execution
            for channel, char, size in (("stdout", chr(byte), count), ("stderr", "y", err)):
                assert data[channel + "_bytes"] == size << 20
                assert data[channel] == char * (size << 20)
            if name == "escaped":
                page = client.action("logs.search", machine="box", target=name)
                assert page["data"]["lines"][0]["text"] == data["stdout"]
                assert int(page["cursor"]) == count << 20
            del data
    finally:
        owner.close()


def process_queries(client, selected):
    wanted = selected["data"]["execution"]
    for op in ("info", "inspect", "stats", "ports", "top"):
        action = "process." + op
        client.invalid(action=action, arguments=dict(target="samejob@box", machine="local"))
        missing = client.action(action, target="no-such-job", machine="box", expect="error")
        assert missing["error"]["code"] == "not_found" and missing["error"]["cli_status"] == 5, missing
        assert missing["data"]["machine"] == "box", missing
        if op == "top":
            stopped = client.linked_action("process.observe", selected, action, "process", expect="error")
            assert stopped["error"]["code"] == "not_running", stopped
            continue
        result = client.linked_action("process.observe", selected, action, "process")
        assert result == client.action(action, target="samejob@box")
        data = result["data"]
        assert data["machine"] == "box" and data["execution"] == wanted, data
        assert data["process"] == wanted["process"]
        assert data["store_id" if op == "info" else "store"] == wanted["store"]
        if op == "stats":
            assert data["rss_bytes"] is None and data["cpu_percent"] is None
        if op == "ports":
            assert data["ports"] == [] and data["partial"] is False
        assert client.linked_action(action, result, "process.observe", "process") == selected
        done = client.linked_action(action, result, "wait", "execution")["data"]
        assert done["execution"] == wanted and done["exit_code"] == 0 and done["machine"] == "box"
