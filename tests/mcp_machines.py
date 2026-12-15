"""Exercise the local machine registry without a network connection."""
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
import subprocess
import threading
import os
import shlex

from mcp_driver import Client, cli
from mcp_record_edit import cancel_after_selection


def last_slot(host):
    for i in range(14):
        cli("remote", "add", f"test{i}", "--", "false")
    assert len(host.action("remote.list")["data"]["machines"]) == 15
    barrier = threading.Barrier(8)

    def add(i):
        barrier.wait(timeout=10)
        try:
            cli("remote", "add", f"last{i}", "--", "false")
            return True
        except subprocess.CalledProcessError as exc:
            assert "16 remote machines" in exc.stderr, exc.stderr
            return False

    with ThreadPoolExecutor(max_workers=8) as pool:
        assert sum(pool.map(add, range(8))) == 1
    assert len(host.action("remote.list")["data"]["machines"]) == 16
    assert host.action("remote.add", machine="extra", command=["false"], expect="error")["error"]["code"] == "capacity"
    host.action("remote.add", machine="test1", command=["true"])


def check(host):
    home = Path.home()
    cfg = home / ".config/backmux/config"
    sentinel = home / "ran-command"
    command = ["touch", str(sentinel), "two words", "it's here", ""]
    assert not host.action("remote.list")["data"]["machines"]
    added = host.action("remote.add", machine="lab", command=command)
    assert added["data"]["machine"] == "lab", added
    assert host.linked_action("remote.add", added, "remote.color", "machine")["data"]["color"] == "blue"
    cli("remote", "add", "box", "--", "sh", "-c")
    with cfg.open("a") as out:
        out.write("link.lab on\nremote.lab ssh duplicate\ncolor.lab 3\n")
    listing = host.action("remote.list")
    data = listing["data"]
    assert data["stdout"].strip() == cli("remote", "ls"), listing
    assert "link status unknown" in data["stdout"], data
    first, second = data["machines"]
    assert first["machine"] == "lab" and first["color"] == "teal", first
    assert first["link_enabled"] and first["link_status"] is None, first
    assert first["cached_probe"] is None and shlex.split(first["command"]) == command, first
    assert second["machine"] == "box" and second["color"] == "orange", second
    assert host.linked_action("remote.list", listing, "remote.color", "machine", index=1)["data"]["color"] == "orange"
    updated = host.action("remote.color", machine="lab", color="pink")["data"]
    assert updated["color"] == cli("remote", "color", "lab") == "pink", updated
    assert not updated["stdout"]
    links = home / ".local/state/backmux/links"
    links.mkdir(parents=True, exist_ok=True)
    (links / "lab.status").write_text("unreachable: private diagnostic\n")
    (links / "incoming.from").write_text("peer\n")
    assert host.action("remote.color", machine="incoming")["data"]["color"] == "blue"
    listing = host.action("remote.list")["data"]
    assert listing["machines"][0]["link_status"] == "unreachable", listing
    assert "private diagnostic" not in str(listing)
    assert not sentinel.exists()
    host.action("remote.unlink", machine="lab")
    assert not host.action("remote.list")["data"]["machines"][0]["link_enabled"]
    assert host.action("remote.unlink", machine="lab", expect="error")["error"]["code"] == "not_linked"
    for word in ["", "bad\ncommand"]:
        failed = host.action("remote.add", machine="lab", command=[word], expect="error")
        assert failed["error"]["code"] == "invalid_command", failed
    probe = host.action("remote.check", machine="box")["data"]
    rows = host.action("remote.list")["data"]["machines"]
    assert rows[1]["cached_probe"] == {key: probe[key] for key in ["system", "arch", "protocol", "installed"]}, rows
    host.action("remote.add", machine="box", command=["sh", "-c", "true"])
    assert host.action("remote.list")["data"]["machines"][1]["cached_probe"] is None
    if os.geteuid():
        mode = cfg.parent.stat().st_mode
        try:
            cfg.parent.chmod(0o500)
            failed = host.action("remote.rm", machine="lab", expect="error")
            assert failed["error"]["code"] == "write_failed", failed
        finally:
            cfg.parent.chmod(mode)
        assert cli("remote", "color", "lab") == "pink"
    removed = cancel_after_selection(host, cfg.parent, None, "remote.rm", "remote.rm", machine="lab")
    assert removed["data"]["machine"] == "lab", removed
    assert ".lab " not in cfg.read_text()
    for action in ["remote.color", "remote.rm"]:
        error = host.action(action, machine="lab", expect="error")["error"]
        assert error["code"] == "not_found" and error["cli_status"] == 6, error
    assert not sentinel.exists()


client = Client("--control")
try:
    check(client)
    last_slot(client)
finally:
    client.close()
