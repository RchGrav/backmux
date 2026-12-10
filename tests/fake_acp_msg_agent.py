#!/usr/bin/env python3
"""Minimal ACP stub agent for tests/test_acp_msg.sh."""
import json
import os
import subprocess
import sys
import time

PROTO = int(os.environ.get("FAKE_ACP_PROTO", "1"))
LOG_PATH = os.environ.get("FAKE_ACP_LOG", "")
GATE_PATH = os.environ.get("FAKE_ACP_GATE", "")
EXIT_GATE_PATH = os.environ.get("FAKE_ACP_EXIT_GATE", "")
INIT_DELAY = float(os.environ.get("FAKE_ACP_INIT_DELAY", "0"))


def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()


def record(msg):
    if LOG_PATH:
        with open(LOG_PATH, "a", encoding="utf-8") as f:
            f.write(json.dumps(msg) + "\n")
            f.flush()


def run_mcp_test(mcp_servers, target, out_path):
    if not mcp_servers:
        raise RuntimeError("no mcpServers injected by broker")
    srv = mcp_servers[0]
    cmd = [srv["command"]] + list(srv.get("args") or [])
    reqs = [
        {"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}},
        {
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": {
                "name": "backmux_msg",
                "arguments": {"target": target, "text": "HOLD from mcp tool"},
            },
        },
        {
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": {
                "name": "backmux_msg",
                "arguments": {"target": target, "text": "queued from mcp"},
            },
        },
        {
            "jsonrpc": "2.0",
            "id": 4,
            "method": "tools/call",
            "params": {
                "name": "backmux_msg",
                "arguments": {"target": target, "text": "spoof", "from": "evil"},
            },
        },
    ]
    payload = "\n".join(json.dumps(r) for r in reqs) + "\n"
    res = subprocess.run(
        cmd, input=payload, text=True, capture_output=True, timeout=15, check=False
    )
    with open(out_path, "w", encoding="utf-8") as f:
        f.write(res.stdout)
        f.flush()


def main():
    mcp_servers = []
    for raw in sys.stdin:
        raw = raw.strip()
        if not raw:
            continue
        msg = json.loads(raw)
        method = msg.get("method", "")
        req_id = msg.get("id")
        params = msg.get("params") or {}

        if method == "initialize":
            if INIT_DELAY > 0:
                time.sleep(INIT_DELAY)
            send({
                "jsonrpc": "2.0",
                "id": req_id,
                "result": {
                    "protocolVersion": PROTO,
                    "agentCapabilities": {"loadSession": True},
                },
            })
        elif method == "session/new":
            mcp_servers = params.get("mcpServers") or []
            send({"jsonrpc": "2.0", "id": req_id, "result": {"sessionId": "s-e2e"}})
        elif method in ("session/load", "session/resume"):
            if params.get("mcpServers"):
                mcp_servers = params["mcpServers"]
            sid = params.get("sessionId", "s-e2e")
            send({"jsonrpc": "2.0", "id": req_id, "result": {"sessionId": sid}})
        elif method == "session/prompt":
            record(msg)
            blocks = params.get("prompt") or []
            text = blocks[0].get("text", "") if blocks else ""
            if "RUN_MCP_TEST " in text:
                part = text.split("RUN_MCP_TEST ", 1)[1].strip().split()
                if len(part) >= 2:
                    run_mcp_test(mcp_servers, part[0], part[1])
            if "EXIT_ON_GATE" in text and EXIT_GATE_PATH:
                deadline = time.time() + 15
                while not os.path.exists(EXIT_GATE_PATH) and time.time() < deadline:
                    time.sleep(0.02)
                sys.exit(0)
            if "EXIT_AFTER_TURN" in text and EXIT_GATE_PATH:
                deadline = time.time() + 15
                while not os.path.exists(EXIT_GATE_PATH) and time.time() < deadline:
                    time.sleep(0.02)
                send({"jsonrpc": "2.0", "id": req_id, "result": {"stopReason": "end_turn"}})
                sys.exit(0)
            if "HOLD" in text and GATE_PATH:
                deadline = time.time() + 15
                while not os.path.exists(GATE_PATH) and time.time() < deadline:
                    time.sleep(0.02)
            sid = params.get("sessionId", "s-e2e")
            send({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": sid,
                    "update": {
                        "sessionUpdate": "agent_message_chunk",
                        "content": {"type": "text", "text": f"ack: {text}"},
                    },
                },
            })
            send({"jsonrpc": "2.0", "id": req_id, "result": {"stopReason": "end_turn"}})


if __name__ == "__main__":
    main()
