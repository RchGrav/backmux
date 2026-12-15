"""Check retained settings across native and API launches."""
import os
from pathlib import Path
import subprocess

from mcp_driver import Client, binary, cli
from mcp_record_edit import cancel_after_selection


def settings(host):
    store = Path.home() / ".local/state/backmux"
    work = Path.home() / "work area"
    work.mkdir()
    source = work / "script"
    source.write_text("true\n")
    source.chmod(0o600)
    launch = host.action("process.launch", name="original", mode="job", argv=["true"])["data"]
    ref = launch["execution"]
    target = ref["process"]
    host.action("wait", target=ref, when={"timeout_ms": 5000})

    def change(setting, **opts):
        return host.action("process.set", target=target, setting=setting, **opts)["data"]

    renamed = host.action("process.set", target=target, setting="name=renamed")
    assert renamed["data"]["name"] == "renamed" and renamed["data"]["changed"], renamed
    observed = host.linked_action("process.set", renamed, "process.observe", "process")["data"]
    assert observed["execution"] == ref and observed["name"] == "renamed", observed
    for setting in ("multi=on", f"source={source}", "shell=sh"):
        data = change(setting)
        assert data["changed"] and data["setting"] == setting.split("=")[0], data
        assert not change(setting)["changed"]
        cleared = host.action("process.unset", target="renamed", setting=data["setting"])["data"]
        assert cleared["changed"] and cleared["action"] == "unset", cleared

    changed = cancel_after_selection(host, store, target, "process.set", "setting", setting=f"working={work}")
    assert changed["data"]["store"] == ref["store"] and changed["data"]["changed"], changed
    change("program=sh")
    words = ["-c", 'printf "%s\\n" "$PWD" "$@" > result', "sh", "two words", "", "a=b", "--flag"]
    data = change("args", args=words)
    assert data["changed"] and "two words" not in str(data), data
    assert not change("args", args=words)["changed"]
    cli("recall", target)
    cli("wait", target, "--timeout", "5000")
    assert (work / "result").read_text().splitlines() == [str(work.resolve()), *words[3:]]
    assert change("args=one  two\tthree")["changed"]
    assert not change("args", args=["one", "two", "three"])["changed"]
    result = cancel_after_selection(host, store, target, "process.unset", "unsetting", setting="args")
    assert result["data"]["changed"] and not change("args", args=[])["changed"], result
    cli("unset", target, "working")
    assert not host.action("process.unset", target=target, setting="working")["data"]["changed"]

    for action, setting, code, status in [
        ("set", "name=wait", "reserved_name", 1),
        ("set", "multi=yes", "invalid_setting", 1),
        ("unset", "working=x", "invalid_setting", 1),
        ("unset", "program", "invalid_setting", 1),
        ("set", f"working={source}", "invalid_directory", 5),
        ("set", f"source={work}", "invalid_source", 5),
        ("set", "program=/no/such/program", "program_not_found", 127),
        ("set", f"shell={source}", "not_executable", 126),
        ("set", f"program={source}", "not_executable", 126),
        ("set", f"program={work}", "not_executable", 126),
    ]:
        failed = host.action(f"process.{action}", target=target, setting=setting, expect="error")["error"]
        assert failed["code"] == code and failed["cli_status"] == status, failed
        native = subprocess.run([binary, action, target, setting], capture_output=True, timeout=10)
        assert native.returncode == status, native
    change("args", args=["-c", "exit 37"])
    recalled = host.action("process.recall", target=target)["data"]
    assert host.action("wait", target=recalled["execution"], when={"timeout_ms": 5000})["data"]["exit_code"] == 37
    assert not change("program=sh")["changed"]
    if os.geteuid() != 0:
        mode = store.stat().st_mode
        try:
            store.chmod(0o500)
            failed = host.action("process.set", target=target, setting="multi=on", expect="error")
            assert failed["error"]["code"] == "write_failed", failed
        finally:
            store.chmod(mode)
        assert not change("multi=off")["changed"]


client = Client("--control")
try:
    settings(client)
finally:
    client.close()
