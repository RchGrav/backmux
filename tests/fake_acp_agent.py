#!/usr/bin/env python3
"""A fake ACP (Agent Client Protocol) v1 agent for the interface tests.

It answers initialize, session/new, session/prompt, and
session/set_config_option on standard input and output, one JSON-RPC
message per line. A prompt gets one reasoning chunk and two message chunks,
then the response; when the prompt contains "slow", the message chunks
come after a pause of SLOW_SECONDS. It reports config options (model "opus", thought_level
"high", and a mode) and one command, "review". It starts no real agent.

The prompt "tools" runs a turn with tool calls instead: a read tool call
that completes with three lines of text, a plan with two entries, and an
execute tool call for "rm -rf build" that asks permission with
session/request_permission (options allow_once and reject_once). The turn
ends when the permission is answered or the turn is cancelled. With
--answers FILE, each answer's outcome is appended to FILE as one JSON line.

The prompt "edit" runs a turn with two completed edit tool calls that carry
ACP diff content: the first changes src/app.py; the second changes
src/app.py again and creates notes.md. The session's net change is +3 -2 for
src/app.py and +3 -0 for notes.md.
"""
import json
import sys
import time

OPTIONS = [
    {"id": "model", "name": "Model", "category": "model", "type": "select", "currentValue": "opus",
     "options": [{"value": "opus", "name": "opus"}, {"value": "sonnet", "name": "sonnet"}]},
    {"id": "effort", "name": "Thinking", "category": "thought_level", "type": "select", "currentValue": "high",
     "options": [{"value": "low", "name": "low"}, {"value": "high", "name": "high"}]},
    {"id": "mode", "name": "Mode", "category": "mode", "type": "select", "currentValue": "default",
     "options": [{"value": "default", "name": "Default"}, {"value": "plan", "name": "Plan"}]},
]
SESSION = "fake-session-1"
SLOW_SECONDS = 3
PERMISSION_ID = 900
ANSWERS = sys.argv[sys.argv.index("--answers") + 1] if "--answers" in sys.argv else None
waiting = {}  # the "tools" prompt waiting for its permission answer: {"id": ...}


def send(msg):
    sys.stdout.write(json.dumps(msg) + "\n")
    sys.stdout.flush()


def update(session_update, **fields):
    body = {"sessionUpdate": session_update}
    body.update(fields)
    send({"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": SESSION, "update": body}})


def text(t):
    return {"type": "text", "text": t}


def plan(first, second):
    update("plan", entries=[
        {"content": "Read the README", "priority": "high", "status": first},
        {"content": "Remove the build folder", "priority": "medium", "status": second}])


def start_tools(rid):
    update("tool_call", toolCallId="t1", title="README.md", kind="read", status="pending",
           locations=[{"path": "README.md", "line": 1}])
    update("tool_call_update", toolCallId="t1", status="completed",
           content=[{"type": "content", "content": text("# Fake project\nline two\nline three")}])
    plan("completed", "in_progress")
    update("tool_call", toolCallId="t2", title="Remove the build folder", kind="execute", status="pending",
           rawInput={"command": "rm -rf build"})
    waiting["id"] = rid
    send({"jsonrpc": "2.0", "id": PERMISSION_ID, "method": "session/request_permission", "params": {
        "sessionId": SESSION,
        "toolCall": {"toolCallId": "t2", "title": "Remove the build folder", "kind": "execute",
                     "rawInput": {"command": "rm -rf build"}},
        "options": [{"optionId": "allow-once", "name": "Allow once", "kind": "allow_once"},
                    {"optionId": "reject-once", "name": "Reject", "kind": "reject_once"}]}})


APP = ["import sys", "", "def main():", '    name = "world"', '    print("hello", name)', "    return 0",
       "", "", "def helper():", "    return 1", "", 'if __name__ == "__main__":', "    sys.exit(main())"]


def lines(rows):
    return "\n".join(rows) + "\n"


def run_edits(rid):
    first = APP[:3] + ['    name = "Backmux"'] + APP[4:]
    second = first[:5] + ['    print("bye")'] + first[5:9] + ["    return 2"] + first[10:]
    update("tool_call", toolCallId="e1", title="Edit src/app.py", kind="edit", status="completed",
           locations=[{"path": "src/app.py"}],
           content=[{"type": "diff", "path": "src/app.py", "oldText": lines(APP), "newText": lines(first)}])
    update("tool_call", toolCallId="e2", title="Edit src/app.py and notes.md", kind="edit", status="completed",
           locations=[{"path": "src/app.py"}],
           content=[{"type": "diff", "path": "src/app.py", "oldText": lines(first), "newText": lines(second)},
                    {"type": "diff", "path": "notes.md", "oldText": None,
                     "newText": lines(["# Notes", "", "Renamed the greeting."])}])
    update("agent_message_chunk", content=text("Edited two files.\n"))
    send({"jsonrpc": "2.0", "id": rid, "result": {"stopReason": "end_turn"}})


def finish_tools(outcome):
    if ANSWERS:
        with open(ANSWERS, "a") as f:
            f.write(json.dumps(outcome) + "\n")
    rid = waiting.pop("id", None)
    if rid is None:
        return
    allowed = outcome.get("optionId") == "allow-once"
    update("tool_call_update", toolCallId="t2", status="completed" if allowed else "failed",
           content=[{"type": "content", "content": text("Removed." if allowed else "Not run: permission refused.")}])
    plan("completed", "completed")
    stop = "cancelled" if outcome.get("outcome") == "cancelled" else "end_turn"
    send({"jsonrpc": "2.0", "id": rid, "result": {"stopReason": stop}})


for line in sys.stdin:
    try:
        msg = json.loads(line)
    except ValueError:
        continue
    method, rid = msg.get("method"), msg.get("id")
    params = msg.get("params") or {}
    if method == "initialize":
        send({"jsonrpc": "2.0", "id": rid, "result": {
            "protocolVersion": 1, "agentCapabilities": {"loadSession": False},
            "agentInfo": {"name": "fake", "version": "1"}, "authMethods": []}})
    elif method == "session/new":
        send({"jsonrpc": "2.0", "id": rid, "result": {"sessionId": SESSION, "configOptions": OPTIONS}})
        update("available_commands_update", availableCommands=[
            {"name": "review", "description": "Review the changes", "input": {"hint": "path"}}])
    elif method is None and rid == PERMISSION_ID:
        finish_tools((msg.get("result") or {}).get("outcome") or {})
    elif method == "session/cancel":
        if "id" in waiting:
            finish_tools({"outcome": "cancelled"})
    elif method == "session/prompt":
        asked = " ".join(b.get("text", "") for b in params.get("prompt", []))
        if asked == "tools":
            start_tools(rid)
            continue
        if asked == "edit":
            run_edits(rid)
            continue
        update("agent_thought_chunk", content=text("Weighing the question before answering it"))
        if "slow" in asked:
            time.sleep(SLOW_SECONDS)
        update("agent_message_chunk", content=text("Fake reply to "))
        update("agent_message_chunk", content=text(asked + ".\n"))
        send({"jsonrpc": "2.0", "id": rid, "result": {"stopReason": "end_turn"}})
    elif method == "session/set_config_option":
        for opt in OPTIONS:
            if opt["id"] == params.get("configId"):
                opt["currentValue"] = params.get("value")
        send({"jsonrpc": "2.0", "id": rid, "result": {"configOptions": OPTIONS}})
    elif rid is not None and method is not None:
        send({"jsonrpc": "2.0", "id": rid, "error": {"code": -32601, "message": "method not found"}})
