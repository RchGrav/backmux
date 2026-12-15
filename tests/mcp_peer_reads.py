"""Verify owner selection with identical names in two Backmux stores."""
import os
from pathlib import Path
import select

from mcp_driver import cli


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
    job = action("logs.read", target="samejob@box", background=True, expect="accepted")
    assert client.follow(job["data"]["id"]) == remote
    page = action("logs.search", target="samejob@box", query="owner")["data"]
    assert page["execution"] == data["execution"] and page["machine"] == "box", page
    linked = client.linked_action("logs.read", remote, "logs.search", "process", query="owner")
    assert linked["data"] == page, linked
    assert client.linked_action("logs.search", linked, "logs.read", "process") == remote
    empty = action("message.received", target="samejob@box")["data"]
    assert empty["messages"] == [] and empty["process"] == data["process"], empty
    missing = action("message.received", machine="box", target="samejob", id="000000", expect="error")
    assert missing["error"]["code"] == "not_found" and missing["data"]["machine"] == "box", missing
    client.invalid(action="logs.read", arguments=dict(target="samejob@box", machine="local"))
    client.invalid(action="logs.read", arguments=dict(target="samejob", machine="box", follow=True))
    absent = action("logs.read", target="samejob", machine="absent", expect="error")
    assert absent["error"]["code"] == "peer_unavailable", absent

    cli("secret", "set", "owner-test", input='detail"42')
    try:
        masked = action("logs.read", target="samejob@box")["data"]
        assert masked["stderr"] == "[secret:owner-test]\n", masked
        assert masked["stderr_bytes"] == len(masked["stderr"].encode()), masked
    finally:
        cli("secret", "rm", "owner-test")

    log = Path(env["HOME"]) / ".local/state/backmux" / f'{data["process"]}.msgs'
    log.write_text("abcd01 1234567890 0 - " + b"owner entry".hex() + "\n")
    try:
        history = action("message.received", target="samejob@box")
        detail = client.linked_action("message.received", history, "message.received", "process")
        assert detail["data"]["message"]["text"] == "owner entry", detail
        assert detail["data"]["machine"] == "box", detail
    finally:
        log.unlink()
    cancel_peer_read(client)


def cancel_peer_read(client):
    ready = Path.home() / "peer-ready"
    os.mkfifo(ready)
    gate = os.open(ready, os.O_RDWR | os.O_NONBLOCK)
    script = 'read -r init; read -r ready; read -r call; echo "$$" > "$1"; exec sleep 30'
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
