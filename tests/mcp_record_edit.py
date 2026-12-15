"""Verify record edits, secondary writes and cancellation at admission."""
import fcntl
import os
from pathlib import Path

from mcp_driver import cli


def cancel_after_selection(host, store, target, action, phase, **args):
    directory = os.open(store, os.O_RDONLY)
    try:
        fcntl.flock(directory, fcntl.LOCK_EX)
        if target is not None:
            args["target"] = target
        job = host.action(action, background=True, expect="accepted", **args)["data"]["id"]
        event = host.action("operation.read", id=job, cursor="1", wait_ms=5000)
        assert event["data"]["events"] == [{"phase": phase}], event
        cancellation = host.action("operation.cancel", id=job)["data"]
        assert cancellation["cancel_requested"] and cancellation["state"] == "running", cancellation
    finally:
        os.close(directory)
    reply = host.follow(job)
    assert reply["status"] == "ok", reply
    return reply


def record_edits(host):
    store = Path.home() / ".local/state/backmux"
    first = host.action("process.launch", name="edit-original", mode="job", argv=["sh", "-c", "exit 19"])["data"]
    ref = first["execution"]
    target = ref["process"]
    host.action("wait", target=ref, when={"timeout_ms": 5000})
    other = host.action("process.create", name="edit-other", command=["true"])["data"]
    for name, code, status in [("run", "reserved_name", 1), ("all", "reserved_name", 1),
                               ("wait", "reserved_name", 1), ("bad name", "invalid_name", 5),
                               ("edit-other", "name_taken", 11)]:
        failure = host.action("process.rename", name=name, target=target, expect="error")["error"]
        assert failure["code"] == code and failure["cli_status"] == status, failure
    assert host.action("process.observe", target=target)["data"]["name"] == "edit-original"

    # A write failure must leave the host alive and the old record intact.
    if os.geteuid() != 0:
        mode = store.stat().st_mode
        try:
            store.chmod(0o500)
            for action, args in [("process.save", {}), ("process.rename", {"name": "failed-edit"})]:
                failure = host.action(action, target=target, expect="error", **args)
                assert failure["error"]["code"] == "write_failed", failure
        finally:
            store.chmod(mode)

    renamed = cancel_after_selection(host, store, "edit-original", "process.rename", "renaming", name="edit-new")
    data = renamed["data"]
    assert data["changed"] and not data["saved"] and not data["stdout"] and not data["stderr"], data
    assert data["process"] == target and data["store"] == ref["store"] and data["name"] == "edit-new", data
    observed = host.linked_action("process.rename", renamed, "process.observe", "process")["data"]
    assert observed["execution"] == ref and observed["name"] == "edit-new", observed
    assert not host.action("process.rename", target=target, name="edit-new")["data"]["changed"]

    layout = Path.home() / ".config/backmux/layouts/edit"
    layout.parent.mkdir(parents=True, exist_ok=True)
    pane = f"# Backmux layout 7\npane 1A edit-new {target}\n"
    layout.write_text(pane + f"record {target} {{}}\n")
    mode = layout.parent.stat().st_mode
    try:
        if os.geteuid() != 0:
            layout.parent.chmod(0o500)
        saved = cancel_after_selection(host, store, target, "process.save", "saving")
    finally:
        layout.parent.chmod(mode)
    assert saved["data"]["saved"] and saved["data"]["changed"], saved
    if os.geteuid() != 0:
        assert saved["data"]["layout_write_failures"] == 1 and "record " in layout.read_text(), saved
    again = host.action("process.save", target="edit-new")
    data = again["data"]
    assert data["saved"] and not data["changed"] and data["layout_write_failures"] == 0, data
    assert data["stderr"] == f"Saved edit-new ({target}).\n" and not data["stdout"], data
    assert layout.read_text() == pane
    assert host.linked_action("process.save", again, "process.observe", "process")["data"]["execution"] == ref
    assert host.action("process.rename", target=target, name="edit-final")["data"]["saved"]
    assert cli("wait", "edit-final", "--timeout", "5s") == "19"
    host.action("process.delete", target=target)
    host.action("process.delete", target=other["process"])
