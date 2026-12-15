"""Fresh remote checks, publication races and independent link workers."""
import json
import os
from pathlib import Path
import select
import subprocess

from mcp_driver import Client, binary, cli
from mcp_record_edit import cancel_after_selection


home = Path.home()
links = home / ".local/state/backmux/links"
protocol = cli("remote", "serve", "--protocol")
answer = f"echo BACKMUX-INSTALLED {protocol}; echo BACKMUX-SYSTEM Linux x86_64"


def add(host, *command):
    host.action("remote.add", machine="box", command=list(command))


def paused(host, action, mode):
    ready = home / mode
    gate = home / (mode + "-gate")
    os.mkfifo(ready)
    os.mkfifo(gate)
    # Opening both ends lets the parent enforce a deadline on the handshake.
    reader = os.open(ready, os.O_RDWR | os.O_NONBLOCK)
    writer = os.open(gate, os.O_RDWR | os.O_NONBLOCK)
    try:
        streams = "exec 1>&- 2>&-;" if mode == "closed" else ""
        add(host, "sh", "-c", f'{streams} echo "$PPID" >"$1"; read line <"$2"; {answer}',
            "probe", str(ready), str(gate))
        job = host.action(action, machine="box", background=True, expect="accepted")["data"]["id"]
        assert select.select([reader], [], [], 5)[0], mode
        assert int(os.read(reader, 64)) == host.proc.pid, "unexpected intermediate process"
        if mode == "replace":
            cli("remote", "add", "box", "--", "false")
            os.write(writer, b"go\n")
        else:
            host.action("operation.cancel", id=job)
        result = host.follow(job)
        if mode == "replace":
            assert result["error"]["code"] == "machine_changed", result
        else:
            assert result["status"] == "cancelled", result
        row = host.action("remote.list")["data"]["machines"][0]
        assert not row["link_enabled"] and row["cached_probe"] is None, row
    finally:
        os.close(reader)
        os.close(writer)


def check(host):
    missing = host.action("remote.check", machine="missing", expect="error")
    assert missing["error"]["code"] == "not_found", missing
    for command in ["false", "true", answer + "; exit 1",
                    "echo BACKMUX-SYSTEMX Linux x86_64", "echo BACKMUX-SYSTEM abcdefghijklmnop"]:
        add(host, "sh", "-c", command)
        error = host.action("remote.check", machine="box", expect="error")
        assert error["error"]["code"] == "probe_failed", error
        native = subprocess.run([binary, "remote", "check", "box"], capture_output=True, text=True)
        assert native.returncode == 1 and native.stderr == error["data"]["stderr"], error
    add(host, "sh", "-c", "echo 'Permission denied (publickey).' >&2; exit 255")
    denied = host.action("remote.link", machine="box", expect="error")
    assert denied["error"]["code"] == "sign_in_required", denied
    add(host, "sh", "-c", f"echo BACKMUX-INSTALLED {protocol}invalid; echo BACKMUX-SYSTEM Linux x86_64")
    bare = host.action("remote.link", machine="box", expect="error")
    assert bare["error"]["code"] == "incompatible" and not bare["data"]["installed"], bare

    add(host, "sh", "-c", f'test -f "$HOME/offline" && exit 1; {answer}')
    host.action("remote.check", machine="box")
    (home / "offline").touch()
    host.action("remote.check", machine="box", expect="error")
    assert host.action("remote.list")["data"]["machines"][0]["cached_probe"] is None

    timed = Client("--control", env=dict(os.environ, BACKMUX_TEST_PROBE_MS="500"))
    try:
        add(timed, "sh", "-c", "exec sleep 5")
        failure = timed.action("remote.check", machine="box", expect="timeout")
        assert failure["error"]["code"] == "timeout", failure
    finally:
        timed.close()

    paused(host, "remote.check", "closed")
    paused(host, "remote.link", "open")
    paused(host, "remote.link", "replace")

    add(host, "sh", "-c", f'case "$0" in *BACKMUX-SYSTEM*) {answer};; *) echo offline >&2; exit 255;; esac')
    probe = host.action("remote.check", machine="box")
    data = probe["data"]
    assert data["installed"] and data["transport"] == "command" and data["sign_in"] == "unknown", data
    assert data["linked"] is data["link_enabled"] is False and data["connected"] is None, data
    assert data == json.loads(cli("bmux", "remote.check", '{"machine":"box"}'))["data"]
    assert data["stdout"].strip() == cli("remote", "check", "box")
    links.mkdir(mode=0o700, parents=True, exist_ok=True)
    (links / "box.status").write_text("linked\n")
    linked = host.linked_action("remote.check", probe, "remote.link", "machine")
    data = linked["data"]
    assert data["link_enabled"] and data["link_status"] == "unreachable" and not data["connected"], data
    host.linked_action("remote.link", linked, "remote.unlink", "machine")

    peer = home / "peer"
    (peer / "bin").mkdir(parents=True)
    (peer / "bin/backmux").symlink_to(binary)
    add(host, "env", f"HOME={peer}", f"BACKMUX_TEST_INVOKING_HOME={peer}",
        f"PATH={peer}/bin:/usr/bin:/bin", "sh", "-c")
    saved = cancel_after_selection(host, home / ".config/backmux", None, "remote.link", "remote.link", machine="box")
    assert saved["data"]["link_enabled"], saved
    connected = host.action("remote.link", machine="box")["data"]
    assert connected["connected"] and connected["link_status"] == "linked", connected
    assert host.action("remote.check", machine="box")["data"]["linked"]


client = Client("--control")
try:
    check(client)
finally:
    subprocess.run([binary, "remote", "unlink", "box"], capture_output=True, timeout=6)
    client.close()
