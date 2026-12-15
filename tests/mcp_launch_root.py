"""Verify the system store and root's personal store in one native session."""
import os
from pathlib import Path

from mcp_driver import Client, cli

assert os.geteuid() == 0
assert Path(os.environ["BACKMUX_TEST_SYSTEM_STATE_DIR"]).parent == Path(os.environ["TEST_ROOT"])

home = Path.home()
program = home / "task.sh"
program.write_text("exit 22\n")
failing = Client("--control", env=dict(os.environ, BACKMUX_TEST_FAIL_PUBLIC_INDEX_WRITE="1"))
try:
    result = failing.action("process.launch", mode="job", expect="error", name="no-index", argv=["true"])
    assert "execution" not in result["data"] and "target" not in result["data"], result
    missing = failing.action("process.observe", target="no-index", expect="error")
    assert missing["error"]["code"] == "not_found", missing
finally:
    failing.close()

owner = Client("--control")
try:
    # A path in the invoking home selects the personal store. All other
    # root launches here go to the system store.
    personal = owner.action("process.launch", mode="job", argv=["sh", str(program)])["data"]
    system = owner.action("process.launch", mode="job", argv=["sh", "-c", "exit 83"])["data"]
    removed = owner.action("process.launch", mode="job", argv=["sh", "-c", "exit 52"], rm=True)["data"]
    assert system["system_store"] and removed["system_store"] and not personal["system_store"]
    assert system["execution"]["store"] != personal["execution"]["store"]
    for reference, command in ((personal, ["sh", str(program)]), (system, ["true"])):
        created = owner.action("process.create", command=command)["data"]
        assert created["store"] == reference["execution"]["store"], created
        assert created["system_store"] == reference["system_store"], created
        observed = owner.action("process.observe", target=created["process"])["data"]
        assert observed["store"] == created["store"] and observed["execution"] is None, observed
        scope = "system:" if created["system_store"] else "user:"
        for op in ("info", "inspect", "stats", "ports"):
            data = owner.action("process." + op, target=scope + created["process"])["data"]
            assert data["process"] == created["process"] and data["execution"] is None
            assert data["store_id" if op == "info" else "store"] == created["store"]
        started = owner.action("process.start", target=scope + created["process"])["data"]
        assert started["execution"]["store"] == created["store"], started
        assert started["system_store"] == created["system_store"], started
        done = owner.action("wait", target=started["execution"], when={"timeout_ms": 5000})["data"]
        assert done["exit_code"] == (0 if created["system_store"] else 22), done
        recalled = owner.action("process.recall", target=scope + created["process"])["data"]
        assert recalled["execution"]["store"] == created["store"] and recalled["execution"] != started["execution"]
        assert recalled["stdout"] == created["process"] + "\n" and not recalled["foreground"], recalled
        result = owner.action("wait", target=recalled["execution"], when={"timeout_ms": 5000})["data"]
        assert result["exit_code"] == done["exit_code"], result
    for receipt in (personal, system):
        obs = owner.action("process.observe", target=receipt["target"])["data"]
        assert obs["execution"] == receipt["execution"], obs
        for op in ("info", "inspect", "stats", "ports"):
            data = owner.action("process." + op, target=receipt["target"])["data"]
            assert data["execution"] == receipt["execution"]
    terminal = owner.action("process.launch", mode="pty", argv=["sh", "-c", "read x; exit 49"])["data"]
    try:
        name = "system:" + terminal["target"]
        assert owner.action("process.observe", target=name)["data"]["execution"] == terminal["execution"]
        owner.action("send", target=name, events=[{"text": "done"}, {"key": "Enter"}])
        assert owner.action("wait", target=terminal["execution"], when={"timeout_ms": 5000})["data"]["exit_code"] == 49
    finally:
        if owner.action("process.observe", target=terminal["target"])["data"]["state"] == "running":
            cli("end", terminal["target"])
finally:
    owner.close()

restored = Client("--broker")
try:
    for receipt, expected in ((system, 83), (personal, 22), (removed, 52)):
        done = restored.action("wait", target=receipt["execution"], when={"timeout_ms": 5000})["data"]
        assert done["execution"] == receipt["execution"] and done["exit_code"] == expected, done
    forged = dict(system["execution"], store=personal["execution"]["store"])
    wrong = restored.action("wait", target=forged, expect="error")
    assert wrong["error"]["code"] == "not_found" and "exit_code" not in wrong["data"], wrong
finally:
    restored.close()
