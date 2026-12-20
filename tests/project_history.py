"""Check the history action names, result links and recording boundaries."""
import json
import os
import shlex
from pathlib import Path
import sys

from mcp_driver import Client, cli
import script_host


def local(action, **args):
    reply = json.loads(cli("api", action, json.dumps(args)))
    assert reply["status"] == "ok", reply
    return reply["data"]


def recording(client):
    script = ('print("boundary FIRST"); '
              '[print("row", i) for i in range(5200)]; print("boundary LAST")')
    target = client.action("process.launch", mode="pty", name="longhistory",
                           argv=[sys.executable, "-c", script], cols=80, rows=24)["data"]["target"]
    cli("wait", target, "--exit", "--timeout", "15000")
    sessions = client.action("history.list", source="recording")
    session, = sessions["data"]["sessions"]
    assert session["process"] == target and session["program"].lower().startswith("python"), session
    first = client.linked_action("history.list", sessions, "history.read", "history", limit=1)
    assert first["data"]["messages"][0]["text"] == "boundary FIRST", first
    assert first["data"]["total"] >= 5202
    args = dict(session=session["id"], source="recording", query="boundary FIRST")
    reply = client.action("history.search", **args)
    assert not reply["data"]["warnings"], reply
    match = reply["data"]["matches"][0]
    assert match["source"] == "recording" and match["process"] == target, match
    # Format 6 retains this line in scrollback, but the final screen no
    # longer contains it. The historical occurrence must still reconstruct.
    assert first["data"]["messages"][0]["message"] == 0, first
    assert match["kind"] == "screen" and match["line"] == "0", match
    assert "message" not in match and match["snippet"] == "boundary FIRST", match
    frame = client.linked_action("history.search", reply, "recording.reconstruct", "recording")
    assert "boundary FIRST" in str(frame["data"]["lines"]), frame
    assert frame["data"]["occurrence"] == match["occurrence"] and not frame["data"]["logical"], frame
    final = local("history.search", session=session["id"], source="recording", query="boundary LAST")
    last, = final["matches"]
    assert last["message"] == 5201 and last["kind"] == "screen", last
    script_host.recording(client, args, frame["data"])
    assert local("history.search", **args) == reply["data"]
    assert local("recording.reconstruct", occurrence=match["occurrence"]) == frame["data"]
    page = local("history.search", query="boundary", source="recording", limit=1)
    assert page["next"] == 1, page
    page2 = local("history.search", query="boundary", source="recording", offset=page["next"])
    assert page2["next"] is None and page2["matches"], page2
    assert local("history.list", source="conversation")["sessions"] == []
    os.chdir(Path.home())
    assert not local("history.list", source="recording")["sessions"]


def conversation(client):
    path = Path.home() / ".codex/sessions/test.jsonl"
    path.parent.mkdir(parents=True, exist_ok=True)
    meta = dict(type="session_meta", payload=dict(cwd=os.getcwd(), id="example"))
    turn = dict(type="event_msg", payload=dict(type="user_message", message="Saved text"))
    path.write_text(json.dumps(meta) + "\n" + json.dumps(turn) + "\n")
    args = dict(source="conversation", query="saved TEXT", harness="codex")
    reply = client.action("history.search", **args)
    assert reply["data"] == local("history.search", **args)
    match, = reply["data"]["matches"]
    assert match["source"] == "conversation" and "occurrence" not in match, match
    page = client.linked_action("history.search", reply, "history.read", "history")
    assert page["data"]["messages"][0]["text"] == "Saved text", page


def adapter(client):
    program = Path.home() / ".cache/backmux/agents/codex-acp/acp-run"
    program.parent.mkdir(parents=True)
    fixture = Path(__file__).resolve().with_name("fake_acp_v2.py")
    command = shlex.join([sys.executable, str(fixture), "--history"])
    program.write_text("#!/bin/sh\necho started >> calls\nexec " + command + "\n")
    program.chmod(0o700)
    assert not local("history.search", query="Replayed", harness="codex")["matches"]
    assert not Path("calls").exists()
    args = dict(source="acp", harness="codex", query="replayed")
    reply = client.action("history.search", **args)
    assert not reply["data"]["warnings"], reply
    assert reply["data"] == local("history.search", **args)
    match, = reply["data"]["matches"]
    assert match["source"] == "acp" and match["session"] == "acp:codex-acp:test-v2", match
    assert local("history.context", session=match["session"])["messages"][0]["text"] == "Replayed output"
    assert Path("calls").is_file()


project = Path.home() / "project"
project.mkdir()
os.chdir(project)
client = Client("--broker")
try:
    script_host.discovery(client)
    recording(client)
    os.chdir(project)
    conversation(client)
    adapter(client)
    script_host.waiting(client)
finally:
    client.close()
print("project history checks passed")
