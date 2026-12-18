"""Check cancellation at the compositor request boundary."""
import ctypes
import fcntl
import os
from pathlib import Path
import select
import subprocess
import sys
import time


def cancel_pending_move(client):
    if not sys.platform.startswith("linux"):
        return
    # Advertise a terminal that cannot claim its request. Watch before
    # submission so the test can cancel as soon as the file is visible.
    chat = Path.home() / ".local/state/backmux/chat"
    libc = ctypes.CDLL(None)
    watch = libc.inotify_init1(os.O_CLOEXEC | os.O_NONBLOCK)
    assert watch >= 0
    try:
        assert libc.inotify_add_watch(watch, os.fsencode(chat), 0x80) >= 0  # IN_MOVED_TO
        with subprocess.Popen(["cat"], stdin=subprocess.PIPE) as idle:
            listing = chat / f"mux.{idle.pid}"
            request = chat / f"mux.{idle.pid}.ask"
            listing.write_text("view 0\n")
            try:
                op = client.action("zone.show", terminal=f"T{idle.pid}-1", zone=4,
                                   background=True, expect="accepted")["data"]["id"]
                deadline = time.monotonic() + 5
                while not request.exists():
                    remaining = deadline - time.monotonic()
                    assert remaining > 0 and select.select([watch], [], [], remaining)[0]
                    os.read(watch, 65536)
                client.action("operation.cancel", id=op)
                assert client.follow(op)["status"] == "cancelled"
                assert not request.exists(), "A cancelled move remained available for delivery."
            finally:
                listing.unlink()
                request.unlink(missing_ok=True)
    finally:
        os.close(watch)


def open_panes(client, terminal):
    task = client.action("task.create", title="Inspect pane launches", select=True)["data"]["task"]["id"]
    stale = terminal.split("-")[0] + "-0"
    client.action("pane.open", terminal=stale, argv=["cat"], name="stale-pane", expect="error")
    client.action("process.observe", target="stale-pane", expect="error")
    result = client.action("pane.open", terminal=terminal, argv=["cat"], name="right")
    assert result["task"]["id"] == task, result
    opened = result["data"]
    assert opened["terminal"] == terminal and opened["opened"] and opened["launched"], opened
    assert opened["active"] and opened["connected"] and opened["home"], opened
    assert opened["target"] == opened["pane_process"] == opened["execution"]["process"], opened
    state = client.linked_action("pane.open", {"data": opened}, "pane.list", "terminal")["data"]
    assert any(p["target"] == opened["pane_process"] for p in state["panes"]), state
    observed = client.linked_action("pane.open", {"data": opened}, "process.observe", "process")["data"]
    assert observed["execution"] == opened["execution"], observed
    focus = client.action("pane.open", target="right")
    assert "task" not in focus, focus
    focused = focus["data"]
    assert focused["home"] == opened["home"] and not focused["launched"], focused
    assert focused["execution"] == opened["execution"] and focused["connected"], focused

    # Cancel while the worker waits for the store lock. The process can
    # publish, but the cancelled placement must leave the pane map intact.
    directory = os.open(Path.home() / ".local/state/backmux", os.O_RDONLY)
    try:
        fcntl.flock(directory, fcntl.LOCK_EX)
        accepted = client.action("pane.open", terminal=terminal, argv=["cat"], name="unplaced",
                                 background=True, expect="accepted")
        job = accepted["data"]["id"]
        event = client.action("operation.read", id=job, cursor="1", wait_ms=5000)
        assert event["data"]["events"] == [{"phase": "launching"}], event
        client.action("task.leave", task=task)
        client.action("operation.cancel", id=job)
    finally:
        os.close(directory)
    failed = client.follow(job)
    assert failed["error"]["code"] == "cancelled", failed
    assert failed["data"]["launched"] and not failed["data"]["opened"], failed
    observed = client.action("process.observe", target="unplaced")["data"]
    assert observed["execution"] == failed["data"]["execution"], failed
    assert failed["next"]["action"] == "pane.list", failed
    assert failed["task"]["id"] == task, failed
    events = client.action("task.activity", task=task)["data"]["events"]
    first, second = [e for e in events if e["action"] == "pane.open"]
    assert first["seq"] == result["task"]["event"] and first["detail"]["opened"], first
    assert first["detail"]["execution"] == opened["execution"]
    assert second["seq"] == failed["task"]["event"] and not second["detail"]["opened"], second
    assert second["detail"]["execution"] == observed["execution"]
    assert second["detail"]["since"] == first["detail"]["since"]
    assert second["detail"]["error"] == "cancelled"


def short_program(client, terminal):
    reply = client.action("pane.open", terminal=terminal, argv=["sh", "-c", "exit 37"])
    data = reply["data"]
    assert data["launched"] and data["opened"] != data["ended"], data
    done = client.linked_action("pane.open", reply, "wait", "execution", when={"timeout_ms": 5000})
    assert done["data"]["exit_code"] == 37, done
