"""Exercise file changes and startup settings as separate effects."""
import os
from pathlib import Path
import subprocess

from mcp_driver import Client, binary, cli


def check(client):
    config = Path.home() / ".config/backmux"
    layouts = config / "layouts"
    layouts.mkdir(parents=True, exist_ok=True)
    source = layouts / "source"
    source.write_text("# Backmux layout 7\nview 0 0\npane 1A editor\n")
    cli("layout", "default", "source", "3")
    if os.geteuid() != 0:
        mode = config.stat().st_mode
        try:
            config.chmod(0o500)
            result = client.action("layout.rename", name="source", new_name="renamed")
            data = result["data"]
            assert data["startup_update_failed"] and data["changed"] and data["previous_startup_zone"] == 3, data
            assert data["startup_zone"] is None and "zone" in data["stderr"], data
            assert (layouts / "renamed").exists() and not source.exists()
        finally:
            config.chmod(mode)
        repaired = client.action("layout.default", name="renamed", zone=3)["data"]
        assert repaired["changed"] and repaired["startup_zone"] == 3, repaired
        cli("layout", "rename", "renamed", "source")

    other = layouts / "taken"
    other.write_text("untouched")
    for old, new, code in [("missing", "dest", "not_found"), ("source", "taken", "name_taken"),
                           ("source", "../outside", "invalid_name")]:
        failure = client.action("layout.rename", name=old, new_name=new, expect="error")
        assert failure["error"]["code"] == code and failure["error"]["cli_status"] == 1, failure
    assert other.read_text() == "untouched"
    unchanged = client.action("layout.rename", name="source", new_name="source")["data"]
    assert not unchanged["changed"] and unchanged["startup_zone"] == 3
    job = client.action("layout.rename", name="source", new_name="final", background=True,
                        expect="accepted")
    result = client.follow(job["data"]["id"])
    data = result["data"]
    assert data["name"] == "final" and data["startup_zone"] == 3 and data["changed"], result
    assert data["stderr"] == "Renamed layout source to final.\n", data
    shown = client.linked_action("layout.rename", result, "layout.show", "layout")
    assert shown["data"]["panes"][0]["name"] == "editor", shown
    assert "zone 3" in cli("layout", "list")
    client.invalid(action="layout.default", arguments=dict(name="final", zone=10))
    assert not client.action("layout.default", name="final", zone=3)["data"]["changed"]
    assert client.action("layout.default", name="final", zone="off")["data"]["changed"]
    assert client.action("layout.default", name="final", zone=4)["data"]["startup_zone"] == 4
    removed = client.action("layout.rm", name="final")["data"]
    assert removed["removed"] and removed["previous_startup_zone"] == 4, removed
    assert removed["startup_zone"] is None and not removed["startup_update_failed"], removed
    assert not (layouts / "final").exists() and "layout-default-4" not in (config / "config").read_text()
    assert client.action("layout.rm", name="final", expect="error")["error"]["code"] == "not_found"
    cli("layout", "default", "taken", "5")
    if os.geteuid() != 0:
        try:
            config.chmod(0o500)
            out = subprocess.run([binary, "layout", "rm", "taken"], text=True, capture_output=True, check=True)
            assert "zone" in out.stderr and not other.exists(), out
        finally:
            config.chmod(mode)
        assert client.action("layout.default", name="taken", zone="off")["data"]["changed"]


host = Client("--control")
try:
    check(host)
finally:
    host.close()
