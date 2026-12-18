"""Check peer identity in a temporary project without downloading adapters."""
import json
import os
from pathlib import Path
import sys
import shlex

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
        for data in [inventory, local("agent.list"), local("bmux.sessions.list"),
                     local("script.run", source="agent.list()", allow=["agent.list"])["value"]]:
            peers = data["peers"]
            assert {p["id"] for p in peers} == expected, peers
            assert {p["name"] for p in peers} == {"alpha", "beta"}, peers
            assert all(p["inferred"] and p["harness"] == "fixture-acp" for p in peers)
        details = local("script.catalog", method="agent.list")["actions"][0]
        assert [link["action"] for link in details["resultLinks"]] == ["process.observe"]
        assert "machine" not in details["inputSchema"]["properties"]
        host.action("script.run", source="agent.list(machine='elsewhere')", expect="error")
    finally:
        for ref in running:
            host.action("process.end", target=ref)
    assert not local("agent.list")["peers"]
    sessions = local("history.list", source="recording", harness="fixture-acp")["sessions"]
    assert {s["process"] for s in sessions} == expected, sessions


def brokers(host):
    def inventory():
        found = host.action("agent.harnesses", search="fixture")["data"]
        assert found == local("agent.harnesses", search="fixture")
        assert found["registry"] == json.loads(cli("bmux", "bmux.agents.list", '{"search":"fixture"}'))
        assert found == local("script.run", source='agent.harnesses(search="fixture")')["value"]
        assert "acp-run" not in str(found) and str(project) not in str(found), found
        return found

    grant = dict(agent="gamma", message="test registry delegation", harness="fixture-acp")
    assert inventory()["local"] == []
    host.invalid(action="agent.delegate", arguments=grant)
    runner = Path.home() / ".cache/backmux/agents/fixture-acp/acp-run"
    runner.parent.mkdir(parents=True)
    fixture = Path(__file__).with_name("fake_acp_agent.py").resolve()
    marker = project / "started"
    runner.write_text("#!/bin/sh\necho started >> " + shlex.quote(str(marker)) +
                      "\nexec " + shlex.join([sys.executable, str(fixture)]) + "\n")
    runner.chmod(0o700)
    assert inventory()["local"] == ["fixture-acp"]
    assert not local("agent.harnesses", search="no-such-name")["local"]
    host.invalid(action="agent.delegate", arguments=dict(grant, host="elsewhere"))
    assert not marker.exists()
    key = local("request.id")["id"]
    req = dict(id=key, method="agent.delegate", arguments=grant)
    result = local("script.run", inputs={"id":key}, requests=[req],
                   source='request.submit(id=inputs["id"])')["value"]
    broker = result["broker"]
    try:
        assert result["execution"]["process"] == broker == result["delivery"]["process"]
        assert local("request.read", id=key)["result"]["data"]["broker"] == broker
        data = host.action("agent.attach", broker=broker)["data"]
        assert data["session"] == "fake-session-1", data
        peer, = local("script.run", source="agent.list()")["value"]["peers"]
        assert not peer["inferred"] and peer["id"] == broker and peer["harness"] == "fixture-acp", peer
        assert marker.read_text().splitlines() == ["started"]
    finally:
        cli("end", broker)


def connection():
    task = local("task.create", title="Inspect a local broker", select=True)["task"]["id"]
    request = dict(id="fixture-acp", route=dict(provider="venice", model="offline-test", offline=True))
    reply = json.loads(cli("bmux", "bmux.connections.create", json.dumps(request)))
    try:
        events = local("task.activity", task=task)["events"]
        event, = [e for e in events if e["action"] == "agent.start"]
        assert event["detail"]["execution"] == reply["execution"]
        assert event["detail"]["broker"] == reply["broker"]
        assert "offline-test" not in str(event)
    finally:
        cli("end", reply["broker"])
        local("task.leave", task=task)


def operator():
    shim = project / "agy"
    shim.write_text("#!/bin/sh\nexec " + shlex.join([sys.executable, str(Path(__file__).with_name(
        "fake_acp_agent.py").resolve())]) + "\n")
    shim.chmod(0o700)
    cli("config", "set", "wizard", "done")
    cli("config", "set", "chat-name", "tester")
    cli("config", "set", "default-agent", "antigravity-acp")
    task = local("task.create", title="Start an interface", select=True)["task"]["id"]
    env = dict(os.environ, PATH=str(project) + ":/usr/bin:/bin")
    try:
        output = cli("interface", "-p", "operator check", input="", env=env)
        assert "Fake reply to operator check." in output
        events = local("task.activity", task=task)["events"]
        event, = [e for e in events if e["action"] == "agent.start"]
        assert event["detail"]["execution"]["process"] == event["detail"]["broker"]
        assert "operator check" not in str(events)
    finally:
        local("task.leave", task=task)


project = Path.home() / "peers"
project.mkdir()
os.chdir(project)
registry = project / "registry.json"
registry.write_text(json.dumps({"version":"test", "agents":[
    {"id":"fixture-acp", "name":"Fixture", "distribution":{"npx":{"package":"@example/fixture-runner@1.0.0"}}}
]}))
os.environ["BACKMUX_ACP_REGISTRY_FILE"] = str(registry)
client = Client("--broker")
try:
    terminals(client)
    brokers(client)
    connection()
    operator()
finally:
    client.close()
print("project peer identity checks passed")
