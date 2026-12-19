"""Compare a broker's loaded registrations with CLI and API edits to its registry."""
from concurrent.futures import ThreadPoolExecutor
import json
import os
from pathlib import Path
import sys
import subprocess
import threading

from mcp_driver import Client, cli
from mcp_record_edit import cancel_after_selection


def concurrent_adds():
    env = dict(os.environ, XDG_CONFIG_HOME="relative")
    barrier = threading.Barrier(12)

    def add(i):
        barrier.wait(timeout=10)
        cli("mcp", "add", f"worker{i}", "--", "false", env=env)

    with ThreadPoolExecutor(max_workers=12) as pool:
        list(pool.map(add, range(12)))
    expected = {f"worker{i}" for i in range(12)}
    assert set(json.loads(cli("mcp", "ls", env=env))["servers"]) == expected
    assert set(json.loads(cli("mcp", "ls"))["servers"]) == expected
    assert (Path.home() / ".config/backmux/mcp.json").stat().st_mode & 0o077 == 0


def check(env, cfg, first):
    marker = cfg.parent / "started"
    script = cfg.parent / "tools.py"
    cfg.parent.mkdir(parents=True, exist_ok=True)
    script.write_text('''
import json, sys
from pathlib import Path
Path(sys.argv[1]).touch()
for line in sys.stdin:
    request = json.loads(line)
    if "id" not in request:
        continue
    result = {"protocolVersion":"2024-11-05", "capabilities":{"tools":{}}}
    if request["method"] == "tools/list":
        result = {"tools":[{"name":"example","inputSchema":{"type":"object"}}]}
    if request["method"] == "tools/call":
        result = {"content":[{"type":"text","text":json.dumps(sys.argv[2:])}]}
    print(json.dumps({"jsonrpc":"2.0","id":request["id"],"result":result}), flush=True)
''')
    initial = first.action("mcp.list")["data"]
    assert initial["servers"] == [] and initial["loaded_names"] == [], initial
    assert not initial["restart_required"] and initial["stdout"] == "", initial
    cmd = [sys.executable, str(script), str(marker), "two words", "", "--flag", "quote'"]
    params = dict(name="demo", command=cmd, tags=["test", "ci"], description="Registry fixture")
    added = cancel_after_selection(first, cfg.parent, None, "mcp.add", "mcp.add", **params)
    assert added["data"]["changed"] and added["data"]["restart_required"], added
    assert not first.action("mcp.add", **params)["data"]["changed"]
    listed = first.linked_action("mcp.add", added, "mcp.list", "registry")["data"]
    assert listed["stdout"] == cli("mcp", "ls", env=env), listed
    assert listed["servers"] == [dict(**params, mode="brokered", env_names=[], credential_names=[])], listed
    assert listed["restart_required"] and not listed["loaded_names"]
    assert "Registry fixture" not in first.tool("backmux_catalog", tag="ci")
    second = Client("--control", env=env)
    try:
        data = second.action("mcp.list")["data"]
        assert data["loaded_names"] == ["demo"] and not data["restart_required"], data
        assert "Registry fixture" in second.tool("backmux_catalog", tag="CI")
        assert not marker.exists()
        removed = second.action("mcp.rm", name="demo")
        assert removed["data"]["restart_required"] and removed["data"]["changed"], removed
        listed = second.linked_action("mcp.rm", removed, "mcp.list", "registry")["data"]
        assert listed["servers"] == [] and listed["loaded_names"] == ["demo"], listed
        assert not first.action("mcp.list")["data"]["restart_required"]
        assert "Registry fixture" in second.tool("backmux_catalog", tag="ci")
        assert json.loads(second.tool("backmux_call", target="demo/example", arguments={})) == cmd[3:]
        assert marker.exists()
    finally:
        second.close()

    missing = first.action("mcp.rm", name="demo", expect="error")
    assert missing["error"]["code"] == "not_found" and missing["error"]["cli_status"] == 1
    invalid = first.action("mcp.add", name="bad/name", command=["true"], expect="error")
    assert invalid["error"]["code"] == "invalid_registration", invalid
    cli("mcp", "add", "other", "--tag", "dev,db", "--secret", "TOKEN=fixture", "--", "false", env=env)
    for binding in ("", "=fixture", "TOKEN="):
        try:
            cli("mcp", "add", "other", "--secret", binding, "--", "true", env=env)
        except subprocess.CalledProcessError as exc:
            assert "ENV=SECRET" in exc.stderr, exc.stderr
        else:
            raise AssertionError("Saved an incomplete credential binding")
    data = first.action("mcp.list")["data"]
    assert data["servers"][0]["credential_names"] == ["TOKEN"], data
    assert data["servers"][0]["tags"] == ["dev", "db"], data
    first.action("mcp.add", name="other", command=["true"])
    assert not json.loads(cfg.read_text())["servers"]["other"]["secret_refs"]
    sample = 'temporary"fixture-key'
    cli("vault", "create", "mask-test", input=sample, env=env)
    try:
        cli("mcp", "add", "masked", "--desc", sample, "--", "false", sample, env=env)
        reply = first.action("mcp.list")["data"]
        assert sample not in str(reply["servers"]), "Credential exposed in structured fields"
        assert sample not in str(json.loads(reply["stdout"])), "Credential exposed in compatibility JSON"
    finally:
        cli("vault", "delete", "mask-test", env=env)
    cfg.write_text("broken registry")
    assert cli("mcp", "ls", env=env) == "broken registry"
    for action, args in [("mcp.list", {}), ("mcp.add", params), ("mcp.rm", {"name": "other"})]:
        failed = first.action(action, expect="error", **args)
        assert failed["error"]["code"] == "invalid_registry", failed
        assert cfg.read_text() == "broken registry"


concurrent_adds()
config = Path.home() / "other-config"
environment = dict(os.environ, XDG_CONFIG_HOME=str(config))
client = Client("--control", env=environment)
try:
    check(environment, config / "backmux/mcp.json", client)
finally:
    client.close()
