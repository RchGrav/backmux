"""Exercise remote deployment and login against a local transport."""
import json
import os
from pathlib import Path
import select
import subprocess

from mcp_driver import Client, cli


home = Path.home()
peer = home / "peer with spaces"
args = dict(machine="lab", harness="codex")
probe = "echo BM_OS=Linux; echo BM_ARCH=amd64"


def add(client, *words):
    client.action("remote.add", machine="lab", command=list(words))


def cancel(client, stage):
    fifo = home / stage
    os.mkfifo(fifo)
    gate = os.open(fifo, os.O_RDWR | os.O_NONBLOCK)
    try:
        script = 'echo "$PPID" >"$1"; exec sleep 30'
        if stage == "installing":
            script = f'case "$2" in *BM_FOUND*) {probe}; echo BM_FOUND=; exit;; esac; ' + script
        add(client, "sh", "-c", script, "deploy", str(fifo))
        job = client.action("agent.install", **args, background=True, expect="accepted")["data"]["id"]
        assert select.select([gate], [], [], 6)[0], stage
        assert int(os.read(gate, 80)) == client.proc.pid, "unexpected intermediate process"
        client.action("operation.cancel", id=job)
        reply = client.follow(job)
        assert reply["status"] == "cancelled", reply
        assert reply["data"]["state"] == ("unknown" if stage == "installing" else "not_started"), reply
        history = client.action("operation.read", id=job)
        assert any(e.get("phase") == stage for e in history["data"]["events"]), history
    finally:
        os.close(gate)


def deployment(client):
    missing = client.action("agent.install", **args, expect="error")
    assert missing["error"]["code"] == "not_found", missing
    add(client, "sh", "-c", f'case "$0" in *BM_FOUND*) {probe};; *) touch "$HOME/unexpected";; esac')
    incomplete = client.action("agent.install", **args, expect="error")
    assert incomplete["error"]["code"] == "probe_failed" and not (home / "unexpected").exists(), incomplete
    for phase in ["probing", "installing"]:
        cancel(client, phase)

    # Use the actual pinned npm script without downloading a package.
    npm = peer / ".local/bin/npm"
    npm.parent.mkdir(parents=True)
    npm.write_text("""#!/bin/sh
set -eu
while [ "$1" != "--prefix" ]; do shift; done
mkdir -p "$2/node_modules/.bin"
echo 'echo adapter-ready' > "$2/node_modules/.bin/codex-acp"
chmod +x "$2/node_modules/.bin/codex-acp"
echo "$3" >> "$HOME/installs"
""")
    npm.chmod(0o755)
    add(client, "env", f"HOME={peer}", "sh", "-c")
    fresh = client.action("agent.install", machine="lab", harness="codex-acp")
    data = fresh["data"]
    wrapper = peer / ".cache/backmux/agents/codex/acp-run"
    assert data["harness"] == "codex" and data["state"] == "installed", data
    assert data["acp_path"] == str(wrapper) and os.access(wrapper, os.X_OK), data
    assert data["version"] == (wrapper.parent / ".version").read_text().strip(), data
    again = client.action("agent.install", **args)
    assert again["data"]["state"] == "already_installed", again
    assert again["data"]["stdout"].strip() == cli("remote", "agent-install", "lab", "codex")
    assert (peer / "installs").read_text().splitlines() == ["@agentclientprotocol/codex-acp@" + data["version"]]
    interrupted_install(client, npm, wrapper, data["version"])
    return again


def interrupted_install(client, npm, wrapper, version):
    adapter = wrapper.parent
    marker = adapter / ".version"
    backup = adapter.with_name("codex.old")
    calls = peer / "installs"
    before = calls.read_text()
    # Simulate a lost connection after moving the working directory aside.
    adapter.rename(backup)
    restored = client.action("agent.install", **args)
    assert restored["data"]["state"] == "already_installed", restored
    assert wrapper.exists() and not backup.exists() and calls.read_text() == before

    # Fail the second rename of an update. The old wrapper must still work.
    marker.write_text("old\n")
    move = npm.with_name("mv")
    move.write_text("""#!/bin/sh
case "$1" in *.tmp.*) exit 1;; esac
exec /bin/mv "$@"
""")
    move.chmod(0o755)
    failure = client.action("agent.install", **args, expect="error")
    assert failure["error"]["code"] == "install_failed", failure
    assert wrapper.exists() and marker.read_text().strip() == "old"
    assert subprocess.check_output([wrapper], text=True).strip() == "adapter-ready"
    assert not backup.exists() and not list(adapter.parent.glob("codex.tmp.*"))
    move.unlink()
    retry = client.action("agent.install", **args)
    assert retry["data"]["state"] == "installed" and marker.read_text().strip() == version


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


def login(client, receipt):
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
    job = client.linked_action("agent.install", receipt, "agent.auth", "machine",
                               command=["sh", "-c", "echo PRIVATE_LOGIN; exit 7"], expect="accepted")
    reply = client.follow(job["data"]["id"])
    assert reply["status"] == "error" and reply["error"]["code"] == "login_failed", reply
    assert reply["data"]["exit_code"] == 7, reply
    assert "PRIVATE_LOGIN" not in json.dumps(client.action("operation.read", id=job["data"]["id"]))
    ok = client.action("agent.auth", **args, command=["sh", "-c", "echo PRIVATE_LOGIN"], background=False)
    assert ok["data"]["exit_code"] == 0 and "PRIVATE_LOGIN" not in json.dumps(ok), ok


host = Client("--control")
try:
    login(host, deployment(host))
    cancel_login(host)
    cancel_login(host, ignore=True)
finally:
    host.close()
