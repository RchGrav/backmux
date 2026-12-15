"""Exercise the local machine registry without a network connection."""
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
import fcntl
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
    links = Path.home() / ".local/state/backmux/links"
    (links / "test1.renamed").mkdir()
    partial = host.action("remote.rename", machine="test1", new_name="atlimit")["data"]
    assert partial["changed"] and partial["incomplete"] and "redirect" in partial["stderr"], partial
    assert partial["machine"] == "atlimit"
    rows = host.action("remote.list")["data"]["machines"]
    assert len(rows) == 16 and rows[2]["machine"] == "atlimit", rows


def rename(host, cfg, links, command):
    # Hold the settings lock across selection and make a competing edit.
    directory = os.open(cfg.parent, os.O_RDONLY)
    try:
        fcntl.flock(directory, fcntl.LOCK_EX)
        job = host.action("remote.rename", machine="lab", new_name="studio",
                          background=True, expect="accepted")["data"]["id"]
        event = host.action("operation.read", id=job, cursor="1", wait_ms=5000)
        assert event["data"]["events"] == [{"phase": "remote.rename"}], event
        with cfg.open("a") as out:
            out.write("remote.studio false\n")
    finally:
        os.close(directory)
    collision = host.follow(job)
    assert collision["error"]["code"] == "name_taken" and not collision["data"]["changed"], collision
    assert "remote.studio false" in cfg.read_text()
    cli("remote", "rm", "studio")
    renamed = host.action("remote.rename", machine="lab", new_name="studio")
    first, second = host.action("remote.list")["data"]["machines"]
    assert (first["machine"], second["machine"], second["color"]) == ("studio", "box", "orange"), (first, second)
    assert shlex.split(first["command"]) == command and first["color"] == "pink", first
    assert renamed["data"]["machine"] == "studio" and renamed["data"]["previous_name"] == "lab"
    assert renamed["data"]["changed"] and not renamed["data"]["incoming"], renamed
    assert (links / "lab.renamed").read_text() == "studio"
    assert host.linked_action("remote.rename", renamed, "remote.color", "machine")["data"]["color"] == "pink"
    same = host.action("remote.rename", machine="studio", new_name="studio")
    assert not same["data"]["changed"] and same["data"]["stdout"] == "", same
    for old, new, code in [("studio", "box", "name_taken"), ("studio", "incoming", "name_taken"),
                           ("studio", "bad name", "invalid_name"), ("absent", "new", "not_found")]:
        before = cfg.read_bytes()
        failed = host.action("remote.rename", machine=old, new_name=new, expect="error")
        assert failed["error"]["code"] == code and not failed["data"]["changed"], failed
        assert cfg.read_bytes() == before
    back = cancel_after_selection(host, cfg.parent, None, "remote.rename", "remote.rename",
                                  machine="studio", new_name="lab")
    assert back["data"]["machine"] == "lab" and back["data"]["changed"]
    assert not (links / "lab.renamed").exists()
    cli("detach", "--host", "box", "--name", "running", "--", "sh", "-c", "echo READY; exec cat")
    try:
        cli("wait", "running", "--match", "READY", "--timeout", "5000")
        before = host.action("process.observe", target="running")["data"]
        moved = host.action("remote.rename", machine="box", new_name="crate")["data"]
        assert moved["records_updated"] == 1 and not moved["records_failed"] and not moved["incomplete"], moved
        assert host.action("process.inspect", target="running")["data"]["record"]["host"] == "crate"
        assert host.action("process.observe", target="running")["data"]["execution"] == before["execution"]
        assert host.action("remote.rename", machine="crate", new_name="box")["data"]["records_updated"] == 1
    finally:
        cli("end", "running")
    cwd = Path(f"/proc/{host.proc.pid}/cwd")
    original = cwd.resolve() if cwd.exists() else None
    incoming = host.action("remote.rename", machine="incoming", new_name="near")
    if original:
        assert cwd.resolve() == original
    assert incoming["data"]["incoming"] and incoming["data"]["changed"], incoming
    assert (links / "near.from").read_text() == "peer"
    assert cli("remote", "rename", "near", "incoming") == "Renamed near to incoming."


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
    rename(host, cfg, links, command)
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
