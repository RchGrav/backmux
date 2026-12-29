"""Compare configuration receipts with the command line and persisted settings."""
from concurrent.futures import ThreadPoolExecutor
import os
from pathlib import Path
import threading

from mcp_driver import Client, binary, cli
from mcp_record_edit import cancel_after_selection


def concurrent_writes():
    names = "fx fx-weather fx-tui zone1-fx-attach fx-detach fx-attach export-autoplay export-loop autokey slide".split()
    barrier = threading.Barrier(len(names))

    def save(name):
        barrier.wait(timeout=10)
        cli("config", "set", name, "off")

    with ThreadPoolExecutor(max_workers=len(names)) as pool:
        list(pool.map(save, names))
    for name in names:
        assert cli("config", "get", name) == "off", name


def check(host):
    def write(setting, value):
        return host.action("config.set", setting=setting, value=value)["data"]

    def read(setting):
        return host.action("config.get", setting=setting)["data"]

    policy_setting = host.action("config.get", setting="default-policy", expect="error")
    assert policy_setting["error"]["code"] == "unset", policy_setting

    for key, value, saved in [
        ("export-speed", "-2", "-2.000"), ("detach-size", "110 32", "110 32"),
        ("agents", "alpha,beta", "alpha beta"), ("fx-bg", "abcDEF", "#abcDEF"),
        ("editor", "  vi -u NONE  ", "vi -u NONE"), ("default-agent", "none", "none"),
    ]:
        result = write(key, value)
        assert result["changed"] and result["value"] == saved, result
        assert not write(key, value)["changed"], key
        observed = read(key)
        assert observed["configured"] and observed["setting"] == key, observed
        assert observed["value"] == cli("config", "get", key) == saved, observed
        assert observed["stdout"] == saved + "\n" and not observed["stderr"], observed

    assert write("default-agent", "")["value"] is None
    missing = host.action("config.get", setting="default-agent", expect="error")
    assert missing["data"]["configured"] is False and missing["error"]["code"] == "unset", missing
    assert missing["data"]["cli_status"] == 1 and missing["data"]["value"] is None, missing
    assert missing["data"]["when_unset"] and not missing["data"]["stdout"], missing
    assert host.action("config.unset", setting="editor")["data"]["changed"]
    assert not host.action("config.unset", setting="editor")["data"]["changed"]
    for key, value, code in [("slide", "maybe", "invalid_value"), ("unknown", "off", "unknown_setting")]:
        failed = host.action("config.set", setting=key, value=value, expect="error")
        assert failed["error"]["code"] == code and failed["error"]["cli_status"] == 1, failed

    cfg = Path.home() / ".config/backmux/config"
    update = cancel_after_selection(host, cfg.parent, None, "config.set", "config.set",
                                    setting="slide", value="on")
    assert update["data"]["changed"], update
    linked = host.linked_action("config.set", update, "config.get", "setting")
    assert linked["data"]["value"] == "on", linked
    write("slide", "off")
    with cfg.open("a") as f:
        f.write("fx-speed medium\nexport-controls 128\n")
    assert read("fx-speed")["value"] == "slow"
    bad = host.action("config.get", setting="export-controls", expect="error")
    assert bad["error"]["code"] == "invalid_saved_value" and bad["error"]["cli_status"] == 3, bad
    if os.geteuid() != 0:
        write("wizard", "skipped")
        write("bar-layout", "L:counters,chat,info,windows,zones;R:records")
        write("chat-name", "initialme")
        cli("detach", "--size", "110", "30", "--name", "cfg-shell", "--",
            binary, "shell", "--name", "cfg-left", "/bin/sh")
        mode = cfg.parent.stat().st_mode
        try:
            cli("wait", "cfg-shell", "--match", "initialme", "--timeout", "5000")
            try:
                cfg.parent.chmod(0o500)
                failed = host.action("config.set", setting="chat-name", value="afterme", expect="error")
                assert failed["error"]["code"] == "write_failed", failed
                assert failed["data"]["renamed_from"] == "initialme", failed
            finally:
                cfg.parent.chmod(mode)
            cli("wait", "cfg-shell", "--match", "afterme", "--timeout", "5000")
            assert read("chat-name")["value"] == "initialme"
            assert write("chat-name", "afterme")["changed"]
        finally:
            cli("end", "cfg-shell")
    assert read("slide")["value"] == "off"


concurrent_writes()
client = Client("--control")
try:
    check(client)
finally:
    client.close()
