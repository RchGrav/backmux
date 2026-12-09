#!/usr/bin/env python3
"""A fake ACP (Agent Client Protocol) v1 agent for the interface tests.

It answers initialize, session/new, session/prompt, and
session/set_config_option on standard input and output, one JSON-RPC
message per line. A prompt gets one reasoning chunk and two message chunks,
then the response; when the prompt contains "slow", the message chunks
come after a pause of SLOW_SECONDS. It reports config options (model "opus", thought_level
"high", and a mode) and one command, "review". It starts no real agent.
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


def send(msg):
    sys.stdout.write(json.dumps(msg) + "\n")
    sys.stdout.flush()


def update(kind, **fields):
    body = {"sessionUpdate": kind}
    body.update(fields)
    send({"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": SESSION, "update": body}})


def text(t):
    return {"type": "text", "text": t}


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
    elif method == "session/prompt":
        asked = " ".join(b.get("text", "") for b in params.get("prompt", []))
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
