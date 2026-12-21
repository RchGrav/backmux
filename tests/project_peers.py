"""Check native peer discovery and registry search in a temporary project."""
import json
import os
from pathlib import Path
import sys

from mcp_driver import Client, cli
from script_host import local


def terminals(host):
    launcher = project / "fixture-runner"
    launcher.write_text("#!/bin/sh\necho READY\nexec cat\n")
    launcher.chmod(0o700)
    running = []
    try:
        for name, argv in [
            ("alpha", [str(launcher)]),
            ("beta", [str(launcher)]),
            ("ordinary", [sys.executable, "-c", "print('READY'); input()", "fixture-runner"]),
        ]:
            receipt = host.action("process.launch", mode="pty", argv=argv, name=name)["data"]
            running.append(receipt["execution"])
            cli("wait", receipt["target"], "--match", "READY", "--timeout", "5000")
        expected = {ref["process"] for ref in running[:2]}
        inventory = host.action("agent.list")["data"]
        assert not inventory["brokers"], inventory
        for data in [inventory, local("agent.list"), local("sessions.list"),
                     local("script.run", source="agent.list()", allow=["agent.list"])["value"]]:
            peers = data["peers"]
            assert {p["id"] for p in peers} == expected, peers
            assert {p["name"] for p in peers} == {"alpha", "beta"}, peers
            assert all(p["inferred"] and p["harness"] == "fixture" for p in peers)
        details = local("script.catalog", method="agent.list")["actions"][0]
        assert [link["action"] for link in details["resultLinks"]] == ["process.observe"]
        assert "machine" not in details["inputSchema"]["properties"]
        host.action("script.run", source="agent.list(machine='elsewhere')", expect="error")
    finally:
        for ref in running:
            host.action("process.end", target=ref)
    assert not local("agent.list")["peers"]
    sessions = local("history.list", source="recording", harness="fixture")["sessions"]
    assert {s["process"] for s in sessions} == expected, sessions


def harnesses(host):
    found = host.action("agent.harnesses", search="fixture")["data"]
    assert found == local("agent.harnesses", search="fixture")
    assert found["registry"] == json.loads(cli("api", "agents.list", '{"search":"fixture"}'))
    assert found == local("script.run", source='agent.harnesses(search="fixture")')["value"]
    assert "acp-run" not in str(found) and str(project) not in str(found), found
    assert not local("agent.harnesses", search="no-such-name")["local"]


project = Path.home() / "peers"
project.mkdir()
os.chdir(project)
registry = project / "registry.json"
registry.write_text(json.dumps({"version":"test", "agents":[
    {"id":"fixture-acp", "name":"Fixture", "distribution":{"npx":{"package":"@example/fixture-runner@1.0.0"}}}
]}))
os.environ["BACKMUX_AGENT_REGISTRY_FILE"] = str(registry)
client = Client("--broker")
try:
    terminals(client)
    harnesses(client)
finally:
    client.close()
print("project peer identity checks passed")
