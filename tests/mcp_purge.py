"""Purge receipts account for removals even when another record is unreadable."""
import os
from pathlib import Path
import subprocess

from mcp_driver import Client, binary
from mcp_record_edit import cancel_after_selection


def ended(host, name):
    launch = host.action("process.launch", name=name, mode="job", argv=["true"])["data"]
    host.action("wait", target=launch["execution"], when={"timeout_ms": 5000})
    return launch["execution"]


def check(host):
    store = Path.home() / ".local/state/backmux"
    saved = ended(host, "kept")
    host.action("process.save", target=saved["process"])
    gone = ended(host, "gone")
    unreadable = store / "abc12345abcd.json"
    unreadable.mkdir()
    try:
        result = host.action("process.purge", expect="error")
        assert result["error"]["code"] == "purge_failed", result
        data = result["data"]
        assert data["removed"] == 1 and data["failed"] == 1 and data["cli_status"] == 4, data
        assert data["store"] == gone["store"] and data["kept_saved"] == 1, data
        assert unreadable.is_dir() and not (store / (gone["process"] + ".json")).exists()
    finally:
        unreadable.rmdir()

    orphan = store / "abc12345abcd.msgs"
    orphan.mkdir()
    try:
        result = host.action("process.purge", expect="error")
        assert result["data"]["artifact_failures"] == 1 and not result["data"]["orphaned"], result
    finally:
        orphan.rmdir()
    orphan.write_text("orphan")
    ended(host, "second")
    (store / "abc12345abcd.json").write_text("invalid")
    reply = cancel_after_selection(host, store, None, "process.purge", "purging")
    data = reply["data"]
    assert data["removed"] == 1 and data["corrupt_removed"] == 1, data
    assert data["kept_saved"] == 1 and data["cli_status"] == 0, data
    assert not unreadable.exists() and data["orphaned"] == 1 and not orphan.exists()
    native = subprocess.run([binary, "purge"], capture_output=True, text=True, check=True)
    empty = host.action("process.purge")["data"]
    assert empty["stdout"] == native.stdout and empty["stderr"] == native.stderr, empty
    assert empty["removed"] == empty["history_removed"] == 0, empty
    host.action("record.unsave", target=saved["process"])
    failing = Client("--control", env=dict(os.environ, BACKMUX_TEST_UNLINK_FAILS="1"))
    try:
        result = failing.action("process.purge", expect="error")
        assert result["data"]["failed"] == 1 and result["data"]["removed"] == 0, result
    finally:
        failing.close()
    assert host.action("process.purge")["data"]["removed"] == 1


client = Client("--control")
try:
    check(client)
finally:
    client.close()
