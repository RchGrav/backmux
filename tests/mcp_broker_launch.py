"""Check broker publication and delegation in the sandbox test project."""
import os
from pathlib import Path

from mcp_driver import Client, binary, cli

project = Path.cwd()
fake = project / "fake_acp_agent.py"
wrapper = project / "bin/agy"
wrapper.write_text('#!/bin/sh\ntest "$1" = acp || exit 2\nexec python3 ./fake_acp_agent.py\n')
wrapper.chmod(0o700)
env = dict(os.environ, PATH=f"{project}/bin:/usr/bin:/bin")
launcher = Client("--control", env=env)
try:
    plan = dict(name="review", command=["python3", str(fake)], cwd=str(project))
    started = launcher.action("agent.start", **plan)
    receipt = started["data"]
    assert receipt["broker"] == receipt["execution"]["process"] and not receipt["records_exit"]
    conflict = launcher.action("agent.start", **plan, expect="error")
    assert conflict["error"]["code"] == "name_taken" and not conflict["data"], conflict
    denied = launcher.action("agent.start", **plan, credentials={"BACKMUX_ID": "demo"}, expect="error")
    assert denied["error"]["code"] == "invalid_credential", denied
finally:
    launcher.close()

reader = Client("--control", env=env)
try:
    observed = reader.linked_action("agent.start", started, "process.observe", "process")["data"]
    assert observed["execution"] == receipt["execution"] and observed["pid"] == receipt["pid"]
    attached = reader.linked_action("agent.start", started, "agent.attach", "process")["data"]
    assert attached["session"] == "fake-session-1", attached
    reader.action("agent.release", broker=receipt["broker"])
    op = reader.action("agent.delegate", harness="agy", agent="assistant", message="check launch",
                       background=True, expect="accepted")
    reply = reader.follow(op["data"]["id"])
    assert reply["status"] == "ok", reply
    child = reply["data"]
    assert child["broker"] == child["execution"]["process"] != receipt["broker"], child
    assert cli("msg", "--received", child["delivery"]["id"], child["broker"]).endswith("check launch")
    detail = reader.linked_action("agent.delegate", reply, "message.received", "process")
    assert detail["data"]["message"]["text"] == "check launch"
    assert not child["pane"]["opened"] and child["pane"]["error"]["code"] == "terminal_unavailable", child
    cli("detach", "--name", "outer", "--size", "122", "38", "--", binary, "shell",
        "--name", "side", "--", "sh", "-c", "echo SIDE_READY; exec cat", cwd=project.parent)
    cli("wait", "outer", "--match", "SIDE_READY", "--timeout", "5000")
    # The serialized session prompt exceeds the broker limit after publication.
    op = reader.action("agent.delegate", harness="agy", agent="large-task", cwd=str(project), message="z" * (4 * 1024 * 1024),
                       background=True, expect="accepted")
    failed = reader.follow(op["data"]["id"])
    assert failed["status"] == "error" and failed["error"]["phase"] == "message.send", failed
    assert "too large" in failed["error"]["message"], failed
    published = failed["data"]
    assert published["execution"]["process"] == published["broker"] and "pane" in published, failed
    pane = published["pane"]
    assert pane["opened"] and pane["connected"] and pane["execution"] == published["execution"], pane
    assert pane["pane_process"] != published["broker"], pane
    focused = reader.action("pane.open", target=published["broker"], terminal=pane["terminal"])["data"]
    assert focused["pane_process"] == pane["pane_process"] and focused["home"] == pane["home"], focused
    observed = reader.action("process.observe", target=published["broker"])["data"]
    assert observed["execution"] == published["execution"], failed
    recovered = reader.action("message.send", target=published["broker"], text="smaller task")
    assert recovered["data"]["delivery"]["process"] == published["broker"], recovered
    view = pane["pane_process"]
    cli("wait", view, "--match", "smaller task", "--timeout", "5000")
    original = reader.action("process.observe", target=view)["data"]
    assert original["auto_remove"]
    cli("send", "outer", "-k", "C-Space", "-k", "n")
    cli("wait", "outer", "--match", "Rename view", "--timeout", "5000")
    cli("send", "outer", "--text", "edited-view", "--enter")
    cli("wait", "outer", "--match", "View renamed", "--timeout", "5000")
    current = reader.action("process.observe", target="edited-view")["data"]
    assert current["execution"] == original["execution"], current
    rows = reader.action("pane.list", terminal=pane["terminal"])["data"]["panes"]
    row = next(p for p in rows if p["target"] == view)
    assert row["broker"] == published["broker"] and row["name"] == observed["name"], row
    assert row["view_name"] == "edited-view", row
    terminal = reader.action("process.inspect", target=view)["data"]["record"]["terminal"]
    assert terminal["cwd"] == str(project.resolve()), terminal
    cli("end", view)
    missing = reader.action("process.observe", target=view, expect="error")
    assert missing["error"]["code"] == "not_found", missing
    surviving = reader.action("process.observe", target=published["broker"])["data"]
    assert surviving["state"] == "running" and surviving["execution"] == published["execution"], surviving
finally:
    reader.close()
    wrapper.unlink()


def routed_broker():
    import json
    import platform
    import shutil

    machine = platform.machine().lower()
    arch = {"amd64": "x86_64", "arm64": "aarch64"}.get(machine, machine)
    key = f"{platform.system().lower()}-{arch}"
    adapter = project / "bin/codex-acp"
    shutil.copyfile(fake, adapter)
    adapter.chmod(0o700)
    registry = project / "offline-registry.json"
    package = {"archive": "https://example.invalid/fake.tar.gz", "cmd": "./codex-acp"}
    agent = {"id": "codex-acp", "name": "Local fixture", "version": "2.13.0",
             "distribution": {"binary": {key: package}}}
    registry.write_text(json.dumps({"version": "1.0.0", "agents": [agent]}))
    local = dict(env, BACKMUX_ACP_REGISTRY_FILE=str(registry))

    def call(method, **args):
        return json.loads(cli("bmux", "bmux." + method, json.dumps(args), env=local))

    try:
        route = dict(provider="venice", model="offline-test", offline=True)
        result = call("connections.create", id=agent["id"], route=route)
        broker = result["broker"]
        assert broker == result["execution"]["process"], result
        attached = call("sessions.attach", broker=broker)
        assert attached["data"]["session"] == "fake-session-1", attached
        saved = call("connections.inspect", broker=broker)
        assert saved["broker"] == saved["session"] == broker, saved
        assert saved["route"]["offline"] and saved in call("connections.list"), saved
    finally:
        adapter.unlink()
        registry.unlink()


routed_broker()
