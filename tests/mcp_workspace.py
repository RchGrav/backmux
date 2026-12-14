"""Check cancellation at the compositor request boundary."""
import ctypes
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
