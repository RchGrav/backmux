"""Exercise remote agent login and cancellation against a local transport."""
import json
import os
from pathlib import Path
import select

from mcp_driver import Client


home = Path.home()
args = dict(machine="lab", harness="codex")


def add(client, *words):
    client.action("remote.add", machine="lab", command=list(words))


def cancel_login(client, ignore=False):
    # Wait for the login process itself, then check that it gets the signal.
    fifo = home / ("login-ignore" if ignore else "login-ready")
    os.mkfifo(fifo)
    gate = os.open(fifo, os.O_RDWR | os.O_NONBLOCK)
    script = """import os, signal, sys
def stop(sig, frame):
    os.write(fd, b"stopped")
    sys.exit(23)
fd = os.open(sys.argv[1], os.O_WRONLY)
signal.signal(signal.SIGTERM, signal.SIG_IGN if sys.argv[2] == "ignore" else stop)
signal.alarm(10)
os.write(fd, b"ready")
signal.pause()
"""
    try:
        mode = "ignore" if ignore else "stop"
        job = client.action("agent.auth", **args, command=["python3", "-c", script, str(fifo), mode], expect="accepted")
        assert select.select([gate], [], [], 5)[0] and os.read(gate, 80) == b"ready"
        client.action("operation.cancel", id=job["data"]["id"])
        reply = client.follow(job["data"]["id"])
        if not ignore:
            assert select.select([gate], [], [], 2)[0] and os.read(gate, 80) == b"stopped", reply
        assert reply["status"] == "cancelled" and reply["data"]["exit_code"] == (137 if ignore else 23), reply
    finally:
        os.close(gate)


def login(client):
    # A remote exit is independent of Backmux CLI status conventions.
    add(client, "sh", "-c")
    fake = home / ".local/bin/codex"
    fake.parent.mkdir(parents=True, exist_ok=True)
    fake.write_text('#!/bin/sh\nprintf "%s" "$*" > "$HOME/login-args"\n')
    fake.chmod(0o755)
    client.action("agent.auth", **args, background=False,
                  command=["sh", "-c", 'test "$HOME" = "$1" && test -x "$HOME/.local/bin/codex"', "probe", str(home)])
    alias = client.action("agent.auth", machine="lab", harness="codex-acp", background=False)
    assert alias["data"]["exit_code"] == 0 and (home / "login-args").read_text() == "login", alias
    job = client.action("agent.auth", **args, command=["sh", "-c", "echo PRIVATE_LOGIN; exit 7"], expect="accepted")
    reply = client.follow(job["data"]["id"])
    assert reply["status"] == "error" and reply["error"]["code"] == "login_failed", reply
    assert reply["data"]["exit_code"] == 7, reply
    assert "PRIVATE_LOGIN" not in json.dumps(client.action("operation.read", id=job["data"]["id"]))
    ok = client.action("agent.auth", **args, command=["sh", "-c", "echo PRIVATE_LOGIN"], background=False)
    assert ok["data"]["exit_code"] == 0 and "PRIVATE_LOGIN" not in json.dumps(ok), ok


host = Client("--control")
try:
    login(host)
    cancel_login(host)
    cancel_login(host, ignore=True)
finally:
    host.close()
