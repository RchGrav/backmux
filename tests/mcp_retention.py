"""Compare native inventory and API results before and after process purge."""
import json
import os
from pathlib import Path

from mcp_driver import Client, cli
from mcp_record_edit import cancel_after_selection


def inventory(host, target):
    listed = host.action("record.list")
    rows = listed["data"]["records"]
    assert rows == json.loads(cli("manager", "--json", "list")), rows
    index = next(i for i, row in enumerate(rows) if row["id"] == target)
    shown = host.linked_action("record.list", listed, "record.show", "record", index=index)
    assert shown["data"] == rows[index] == json.loads(cli("manager", "--json", "show", target)), shown
    return shown["data"]


def retention(host):
    store = Path.home() / ".local/state/backmux"
    layout = Path.home() / ".config/backmux/layouts/example"
    layout.parent.mkdir(parents=True, exist_ok=True)
    missing = host.action("record.unsave", target="ffffffffffff", expect="error")
    assert missing["error"]["code"] == "not_found", missing
    created = host.action("process.create", name="empty-record", command=["true"])["data"]["process"]
    failed = host.action("record.protect", target=created, item="recording", expect="error")
    assert failed["error"]["code"] == "missing_item", failed
    host.invalid(action="record.protect", arguments=dict(target=created, item="invalid"))
    host.action("process.remove", target=created)

    launched = host.action("process.launch", name="retained", mode="pty", argv=["cat"])["data"]
    target = launched["process"]
    host.action("step", target=target, events=[{"text": "OUTPUT"}, {"key": "Enter"}],
                when={"match": "OUTPUT", "timeout_ms": 3000}, observe={"format": "json"})
    changed = cancel_after_selection(host, store, target, "record.protect", "protecting", item="session")
    assert changed["data"]["changed"] and changed["data"]["keep"] and not changed["data"]["previous"], changed
    shown = host.linked_action("record.protect", changed, "record.show", "record")["data"]
    assert shown["protected"] and not shown["saved"], shown
    assert not host.action("record.protect", target="retained", item="session")["data"]["changed"]
    cli("purge", "all")
    live = host.action("process.observe", target=target)["data"]
    assert live["execution"] == launched["execution"] and live["state"] == "running", live
    host.action("process.end", target=launched["execution"])
    host.action("wait", target=launched["execution"], when={"timeout_ms": 5000})
    row = inventory(host, target)
    assert row["log"] and row["recording"], row
    for item in ("recording", "log"):
        result = host.action("record.protect", target="retained", item=item)["data"]
        assert result["item"] == item and result["keep"] and result["store"] == launched["execution"]["store"], result
        assert result["cli_status"] == 0 and not result["stdout"] and not result["stderr"], result

    # Simulate an old copy left behind when saving could not rewrite the layout.
    pane = f"# Backmux layout 7\npane 1A retained {target}\n"
    layout.write_text(pane + f'record {target} {{"name":"old"}}\n')
    if os.geteuid() != 0:
        mode = layout.parent.stat().st_mode
        try:
            layout.parent.chmod(0o500)
            saved = host.action("process.save", target=target)["data"]
            assert saved["layout_write_failures"] == 1, saved
            failed = host.action("record.unsave", target=target)["data"]
            assert failed["layout_write_failures"] == 1 and "Retry unsave" in failed["stderr"], failed
            host.action("process.save", target=target)
        finally:
            layout.parent.chmod(mode)
    else:
        host.action("process.save", target=target)
    host.action("process.rename", target=target, name="renamed")
    result = cancel_after_selection(host, store, "renamed", "record.unsave", "unsaving")
    assert result["data"]["previous"] and not result["data"]["keep"] and result["data"]["changed"], result
    assert result["data"]["layout_write_failures"] == 0 and not result["data"]["stderr"], result
    copies = [json.loads(line.split(" ", 2)[2]) for line in layout.read_text().splitlines() if line.startswith("record ")]
    assert len(copies) == 1 and copies[0]["name"] == "renamed" and not copies[0]["saved"], copies
    assert not host.action("record.unsave", target=target)["data"]["changed"]
    receipt = host.action("process.purge")["data"]
    assert receipt["removed"] == 1 and not receipt["history_failed"], receipt
    row = inventory(host, target)
    assert row["log_protected"] and row["recording_protected"] and not row["has_record"], row
    assert host.action("record.show", target="renamed")["data"] == row
    missing = host.action("record.unsave", target=target, expect="error")
    assert missing["error"]["code"] == "missing_item", missing
    for item in ("recording", "log"):
        result = host.action("record.unprotect", target="renamed", item=item)
        assert result["data"]["changed"] and not result["data"]["keep"], result
        assert not host.linked_action("record.unprotect", result, "record.show", "record")["data"][item + "_protected"]
        cli("purge")
    assert host.action("record.show", target=target, expect="error")["error"]["code"] == "not_found"


client = Client("--control")
try:
    retention(client)
finally:
    client.close()
