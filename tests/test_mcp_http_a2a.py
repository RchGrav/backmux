#!/usr/bin/env python3
"""End-to-end verification for BM-29 Streamable HTTP /mcp, A2A Agent Card
discovery across local + linked @machine peers, structured a2a.send /
a2a.history round-trip, and Web UI Chat & Agents integration."""
import json
import os
from pathlib import Path
import socket
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.request

ROOT = Path(__file__).resolve().parents[1]
BIN = Path(os.environ.get("BACKMUX_TEST_BIN", ROOT / "backmux-test")).resolve()


def free_port() -> int:
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def http_req(url: str, method: str = "GET", body=None, headers=None):
    hdrs = dict(headers or {})
    data = None
    if body is not None:
        data = json.dumps(body).encode("utf-8")
        hdrs.setdefault("Content-Type", "application/json")
    req = urllib.request.Request(url, data=data, headers=hdrs, method=method)
    try:
        with urllib.request.urlopen(req, timeout=10) as resp:
            return resp.status, dict(resp.headers.items()), resp.read()
    except urllib.error.HTTPError as e:
        return e.code, dict(e.headers.items()), e.read()


def wait_health(base: str, timeout: float = 10.0):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        try:
            st, _, raw = http_req(f"{base}/healthz")
            if st == 200 and json.loads(raw).get("ok"):
                return
        except Exception:
            pass
        time.sleep(0.05)
    raise AssertionError(f"Timed out waiting for {base}/healthz")


def main():
    with tempfile.TemporaryDirectory(prefix="bm-mcp-a2a-", dir="/tmp") as raw_home:
        home = str(Path(raw_home).resolve())
        proj = Path(home) / "proj"
        state = Path(home) / "state"
        config = Path(home) / "config"
        proj.mkdir()
        state.mkdir()
        config.mkdir()

        env = os.environ.copy()
        env.update(
            HOME=home,
            BACKMUX_ACTOR_HOME=home,
            XDG_STATE_HOME=str(state),
            XDG_CONFIG_HOME=str(config),
            TMPDIR=home,
        )
        for k in ("BACKMUX_ID", "BACKMUX_NAME", "BACKMUX_PARENT", "BACKMUX_STORE"):
            env.pop(k, None)

        subprocess.run(["git", "init", "-q"], cwd=proj, env=env, check=True)
        subprocess.run(
            ["git", "-c", "user.name=Test", "-c", "user.email=test@example.org", "commit", "-qm", "init", "--allow-empty"],
            cwd=proj,
            env=env,
            check=True,
        )

        # Simulate a live linked remote machine agent in <store>/links/remotebox.list.
        store = state / "backmux"
        links = store / "links"
        links.mkdir(parents=True, exist_ok=True)
        (links / "remotebox.list").write_text(
            f"pid {os.getpid()}\nmachine rem123\np 112233445566 acp 0 rustic_hatch codex codex acp\n"
        )

        port = free_port()
        base = f"http://127.0.0.1:{port}"
        srv = subprocess.Popen(
            [str(BIN), "web", "--http-only", f"127.0.0.1:{port}", "--project", str(proj)],
            cwd=proj,
            env=env,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
        )
        try:
            wait_health(base)
            op_tok = (store / "web" / "operator.token").read_text().strip()
            op_hdr = {"Authorization": f"Bearer {op_tok}"}

            # 1. Web UI exposes top-level Chat & Agents view.
            st, _, html = http_req(f"{base}/")
            assert st == 200 and b'data-view="chat"' in html and b"Chat &amp; Agents" in html
            st, _, js = http_req(f"{base}/app.js")
            assert st == 200 and b"BM_CHAT" in js and b"a2a.agents" in js

            # 2. Streamable HTTP /mcp rejects unauthenticated calls.
            st, _, _ = http_req(
                f"{base}/mcp",
                method="POST",
                body={"jsonrpc": "2.0", "id": 1, "method": "ping"},
            )
            assert st == 401, st

            # 3. Mint per-session MCP key via POST /api/mcp/key.
            st, _, raw = http_req(
                f"{base}/api/mcp/key",
                method="POST",
                headers=op_hdr,
                body={"session_id": "http-agent-1"},
            )
            assert st == 200, (st, raw)
            mcp_key = json.loads(raw)["key"]
            mcp_hdr = {"Authorization": f"Bearer {mcp_key}"}

            # 4. initialize -> notifications/initialized -> tools/list -> tools/call -> DELETE.
            st, hdrs, raw = http_req(
                f"{base}/mcp",
                method="POST",
                headers=mcp_hdr,
                body={
                    "jsonrpc": "2.0",
                    "id": 1,
                    "method": "initialize",
                    "params": {"protocolVersion": "2024-11-05"},
                },
            )
            assert st == 200, (st, raw)
            sid = {k.lower(): v for k, v in hdrs.items()}["mcp-session-id"]
            mcp_sid_hdr = {**mcp_hdr, "Mcp-Session-Id": sid}

            st, _, _ = http_req(
                f"{base}/mcp",
                method="POST",
                headers=mcp_sid_hdr,
                body={"jsonrpc": "2.0", "method": "notifications/initialized"},
            )
            assert st == 202, st

            st, _, raw = http_req(
                f"{base}/mcp",
                method="POST",
                headers=mcp_sid_hdr,
                body={"jsonrpc": "2.0", "id": 2, "method": "tools/list"},
            )
            assert st == 200, (st, raw)
            tools = {t["name"] for t in json.loads(raw)["result"]["tools"]}
            assert {"backmux_catalog", "backmux_describe", "backmux_call", "backmux_msg"} <= tools, tools

            st, _, raw = http_req(
                f"{base}/mcp",
                method="POST",
                headers=mcp_sid_hdr,
                body={
                    "jsonrpc": "2.0",
                    "id": 3,
                    "method": "tools/call",
                    "params": {"name": "backmux_catalog", "arguments": {}},
                },
            )
            assert st == 200 and "result" in json.loads(raw), (st, raw)

            st, _, _ = http_req(f"{base}/mcp", method="DELETE", headers=mcp_sid_hdr)
            assert st == 204, st

            # 5. A2A discovery returns linked @remotebox Agent Card.
            st, _, raw = http_req(
                f"{base}/api/action",
                method="POST",
                headers=op_hdr,
                body={"action": "a2a.agents", "arguments": {}},
            )
            assert st == 200, (st, raw)
            data = json.loads(raw)["data"]
            assert any(a["address"] == "rustic_hatch@remotebox" for a in data["agents"]), data
            assert "remotebox" in data["machines"], data

            # 6. Structured A2A send -> history round-trip.
            st, _, raw = http_req(
                f"{base}/api/action",
                method="POST",
                headers=op_hdr,
                body={
                    "action": "a2a.send",
                    "arguments": {
                        "target": ":user",
                        "text": "Wave 5A structured ping",
                        "thread_id": "wave5a",
                        "task_id": "BM-29",
                        "intent": "status",
                    },
                },
            )
            assert st == 200, (st, raw)

            st, _, raw = http_req(
                f"{base}/api/action",
                method="POST",
                headers=op_hdr,
                body={"action": "a2a.history", "arguments": {"thread_id": "wave5a"}},
            )
            assert st == 200, (st, raw)
            msgs = json.loads(raw)["data"]["messages"]
            assert any(m["text"] == "Wave 5A structured ping" and m["task_id"] == "BM-29" for m in msgs), msgs

            print("test_mcp_http_a2a: PASS (Streamable HTTP /mcp, key mint, A2A cards/send/history, Web Chat & Agents UI)")
        finally:
            srv.terminate()
            try:
                srv.wait(timeout=5)
            except subprocess.TimeoutExpired:
                srv.kill()
                srv.wait()


if __name__ == "__main__":
    main()
