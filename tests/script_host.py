"""Exercise the embedded interpreter through MCP and the local application."""
import json
from pathlib import Path
import os

from mcp_driver import Client, cli


def local(method, **args):
    result = json.loads(cli("bmux", method, json.dumps(args)))
    assert result["status"] == "ok", result
    return result["data"]


def recording(client, args, frame):
    source = """
page = history.search(query=inputs["query"], session=inputs["session"], source="recording")
print(page["warnings"])
recording.reconstruct(occurrence=page["matches"][0]["occurrence"])
"""
    request = dict(source=source, inputs=args, allow=["history.search", "recording.reconstruct"])
    result = client.action("script.run", **request)["data"]
    assert result == dict(value=frame, stdout="[]\n", calls=request["allow"]), result
    assert local("script.run", **request) == result
    # Save the actual interpreter before reconstruction. A fresh host
    # must finish with the original occurrence and the earlier print.
    paused = client.action("script.run", pause_before="recording.reconstruct", **request)["data"]
    assert paused["pending"] == "recording.reconstruct" and paused["calls"] == ["history.search"]
    checkpoint = paused["checkpoint"]
    other = Client("--session", "other")
    try:
        denied = other.action("script.resume", checkpoint=checkpoint, expect="error")
        assert denied["error"]["code"] == "checkpoint_denied", denied
    finally:
        other.close()
    cwd = Path.cwd()
    os.chdir(Path.home())
    other = Client("--broker")
    try:
        denied = other.action("script.resume", checkpoint=checkpoint, expect="error")
        assert denied["error"]["code"] == "checkpoint_denied", denied
    finally:
        other.close()
        os.chdir(cwd)
    restored = Client("--broker")
    try:
        assert restored.action("script.resume", checkpoint=checkpoint)["data"] == result
        path, = Path.home().rglob(frame["recording"]["process"] + ".thst")
        hidden = path.with_suffix(".hidden")
        path.rename(hidden)
        try:
            missing = restored.action("script.resume", checkpoint=checkpoint, expect="error")
            assert missing["error"]["code"] == "not_found", missing
        finally:
            hidden.rename(path)
        restored.action("script.discard", checkpoint=checkpoint)
        restored.action("script.resume", checkpoint=checkpoint, expect="error")
    finally:
        restored.close()
    bad = dict(occurrence=frame["occurrence"] + "z")
    failure = client.action("recording.reconstruct", **bad, expect="error")
    reply = client.action("script.run", source='recording.reconstruct(occurrence=inputs["occurrence"])',
                          inputs=bad, expect="error")
    assert reply["error"] == failure["error"], reply


def discovery(client):
    piped = json.loads(cli("bmux", "script.run", "-", '{"inputs":{"x":12}}',
                           input='x = inputs["x"]\nprint(x)\nx * 2'))
    assert piped["data"] == dict(value=24, stdout="12\n", calls=[]), piped
    methods = client.action("script.catalog")["data"]
    assert local("script.catalog") == methods
    actions = {a["name"]: a for a in methods["actions"]}
    assert "script.run" not in actions and "process.launch" not in actions
    assert "machine" not in actions["process.observe"]["inputSchema"]["properties"]
    source = actions["history.search"]["inputSchema"]["properties"]["source"]
    assert "acp" not in source["enum"]
    selected = ["script.catalog", "history.search"]
    catalog = client.action("script.run", source="script.catalog()", allow=selected)["data"]["value"]
    assert sorted(selected) == [a["name"] for a in catalog["actions"]]
    assert not any(a.get("resultLinks") for a in catalog["actions"])
    for code in ["project.current()", "open('/not-available')", "history.search('x')",
                 "a=[]\na.append(a)\na", "print('x'*66000)", "1/0"]:
        client.action("script.run", source=code, allow=[], expect="error")
    for code in ["history.search(query='x', source='acp')", "history.search(query='x', source='all')",
                 "history.read(session='acp:codex-acp:test-v2')", "history.search(query='x', limit=0)",
                 "process.observe(target='x@host')", "process.list(machine='other')",
                 "peek(target='x', format='png')"]:
        reply = client.action("script.run", source=code, expect="error")
        assert reply["error"]["code"] in ("invalid_arguments", "access_denied"), reply
    assert not Path("calls").exists()
    data = {"str": "🌐", "array": [None, False, True, 2**64-1, -1, 3.5]}
    assert client.action("script.run", source="inputs", inputs=data, allow=[])["data"]["value"] == data


def waiting(client):
    gate = Path.home() / "script-gate"
    os.mkfifo(gate)
    target = cli("server", "-w", "--name", "scriptwait", "--", "sh", "-c",
                 'read x < "$1"; exit 37', "sh", str(gate))
    ref = client.action("process.observe", target=target)["data"]["execution"]
    assert local("process.observe", target=target)["execution"] == ref
    source = 'wait(target=inputs["ref"], when={"timeout_ms": 15000})'
    request = dict(source=source, inputs={"ref": ref})
    job = client.action("script.run", **request, background=True, expect="accepted")["data"]["id"]
    event = client.action("operation.read", id=job, cursor="1", wait_ms=5000)
    assert event["data"]["state"] == "running" and "wait" in str(event), event
    client.action("operation.cancel", id=job)
    assert client.follow(job)["status"] == "cancelled"
    assert client.action("process.observe", target=target)["data"]["state"] == "running"
    saved = local("script.run", pause_before="wait", **request)
    assert saved["pending"] == "wait"
    gate.write_text("done\n")
    result = local("script.resume", checkpoint=saved["checkpoint"])["value"]
    assert local("script.discard", checkpoint=saved["checkpoint"]) == {"discarded": True}
    assert result["execution"] == ref and result["exit_code"] == 37, result
    assert local("wait", target=ref) == result
