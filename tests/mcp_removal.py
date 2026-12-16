"""Verify named removal against the process selected before the store lock."""
from contextlib import contextmanager
import fcntl
import os
from pathlib import Path

from mcp_driver import Client, cli


@contextmanager
def admitted(host, action, store, target):
    directory = os.open(store, os.O_RDONLY)
    try:
        fcntl.flock(directory, fcntl.LOCK_EX)
        job = host.action(action, target=target, background=True, expect="accepted")["data"]["id"]
        event = host.action("operation.read", id=job, cursor="1", wait_ms=5000)
        assert event["data"]["events"] == [{"phase": "removing"}], event
        yield job
    finally:
        os.close(directory)


def removal(host):
    held = host.action("process.create", name="held-record", command=["true"])["data"]
    for token in ("held-rec", "///", "-f"):
        host.action("process.remove", target=token, expect="error")
    layouts = Path.home() / ".config/backmux/layouts"
    layouts.mkdir(parents=True, exist_ok=True)
    layout = layouts / "removal"
    layout.write_text(f'# Backmux layout 7\npane 1A held-record {held["process"]}\n')
    result = host.action("process.remove", target="/held-record/")["data"]
    assert result["process"] == held["process"] and result["store"] == held["store"], result
    assert result["removed"] and result["execution"] is None and result["layout_count"] == 1, result
    assert result["stdout"] == "/held-record/\n" and result["stderr"] == "held-record left layout removal.\n", result
    assert result["layout_write_failures"] == 0 and "held-record" not in layout.read_text()
    if os.geteuid() != 0:
        held = host.action("process.create", name="write-failure", command=["true"])["data"]
        layout.write_text(f'# Backmux layout 7\npane 1A write-failure {held["process"]}\n')
        mode = layouts.stat().st_mode
        try:
            layouts.chmod(0o500)
            partial = host.action("process.delete", target=held["process"])["data"]
        finally:
            layouts.chmod(mode)
        assert partial["removed"] and partial["layout_count"] == 0 and partial["layout_write_failures"] == 1, partial
        assert "could not update" in partial["stderr"] and "write-failure" in layout.read_text()
        host.action("process.observe", target=held["process"], expect="error")
    layout.unlink()

    live = host.action("process.launch", mode="pty", name="kept-record", argv=["cat"])["data"]
    for action in ("process.delete", "process.remove"):
        failed = host.action(action, target="kept-record", expect="error")
        assert failed["error"]["code"] == "running", failed
        current = host.action("process.observe", target=live["process"])["data"]
        assert current["execution"] == live["execution"] and current["state"] == "running", current
    cli("save", "kept-record")
    host.action("process.end", target=live["execution"])
    host.action("wait", target=live["execution"], when={"timeout_ms": 5000})
    failing = Client("--control", env=dict(os.environ, BACKMUX_TEST_UNLINK_FAILS="1"))
    try:
        failed = failing.action("process.delete", target="kept-record", expect="error")
        assert failed["error"]["code"] == "store_error", failed
    finally:
        failing.close()
    result = host.action("process.delete", target="kept-record")["data"]
    assert result["execution"] == live["execution"] and result["saved"], result
    assert result["stderr"] == "Removed kept-record.\n" and not result["stdout"], result

    store = Path.home() / ".local/state/backmux"
    for action in ("process.delete", "process.remove"):
        old = host.action("process.launch", mode="job", name="replaced-record", argv=["true"])["data"]
        host.action("wait", target=old["execution"], when={"timeout_ms": 5000})
        path = store / (old["process"] + ".json")
        with admitted(host, action, store, old["process"]) as job:
            # Simulate a replacement that also finished before unlink.
            original = path.read_bytes()
            replacement = original.replace(old["execution"]["id"].encode(), b"b" * 32)
            assert replacement != original
            # Match the store's atomic publication. A concurrent reader must
            # see either complete record while it waits for the store lock.
            staged = path.with_suffix(".replacement")
            staged.write_bytes(replacement)
            staged.replace(path)
        result = host.follow(job)
        assert result["error"]["code"] == "run_changed" and path.read_bytes() == replacement, result
        with admitted(host, action, store, old["process"]) as job:
            requested = host.action("operation.cancel", id=job)["data"]
            assert requested["cancel_requested"] and requested["state"] == "running", requested
        result = host.follow(job)
        assert result["data"]["execution"]["id"] == "b" * 32 and not path.exists(), result
