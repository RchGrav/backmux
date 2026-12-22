#!/usr/bin/env python3
"""End-to-end verification for Streamable HTTP /mcp and native Web Chat & Agents
wired directly to chat.peers (process.list + linked discovery), chat.history
(<store>/chat/*.log), and message.send (backmux msg) with zero A2A layer."""
import json
import os
from pathlib import Path
import socket
import subprocess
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
    with tempfile.TemporaryDirectory(prefix="bm-mcp-chat-", dir="/tmp") as raw_home:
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

        store = state / "backmux"
        links = store / "links"
        links.mkdir(parents=True, exist_ok=True)
        (links / "remotebox.list").write_text(
            f"pid {os.getpid()}\nmachine rem123\np 112233445566 tty 0 rustic_hatch codex codex\n"
            "p 223344556677 ended 1 retired codex codex\n"
            "p 334455667788 end 0 legacy - sh\n"
            "p 445566778899 run 0 worker - worker\n"
            "p 556677889900 tty 0 square_ozone - bash\n"
            "p 667788990011 tty 0 violet_boron codex codex\n"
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

            # 1. Web UI exposes Chat & Agents wired directly to native actions (zero A2A).
            st, _, html = http_req(f"{base}/board")
            assert st == 200 and b'data-view="chat"' in html and b"Chat &amp; Agents" in html
            st, _, js = http_req(f"{base}/app.js")
            assert st == 200 and b"BM_CHAT" in js and b"chat.peers" in js and b"message.send" in js
            assert b"a2a." not in js and b"A2A" not in js

            # 2. Streamable HTTP /mcp auth + session lifecycle.
            st, _, _ = http_req(
                f"{base}/mcp",
                method="POST",
                body={"jsonrpc": "2.0", "id": 1, "method": "ping"},
            )
            assert st == 401, st

            st, _, raw = http_req(
                f"{base}/api/mcp/key",
                method="POST",
                headers=op_hdr,
                body={"session_id": "http-agent-1"},
            )
            assert st == 200, (st, raw)
            mcp_key = json.loads(raw)["key"]
            mcp_hdr = {"Authorization": f"Bearer {mcp_key}"}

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

            # 3. Native chat.peers discovers linked @remotebox peer.
            st, _, raw = http_req(
                f"{base}/api/action",
                method="POST",
                headers=op_hdr,
                body={"action": "chat.peers", "arguments": {}},
            )
            assert st == 200, (st, raw)
            data = json.loads(raw)["data"]
            assert any(p["address"] == "rustic_hatch@remotebox" for p in data["peers"]), data
            assert "remotebox" in data["machines"], data
            peers = {p["address"]: p for p in data["peers"]}
            for name in ("retired", "legacy"):
                peer = peers[name + "@remotebox"]
                assert peer["status"] == "ended" and peer["messaging"] is False, peer
            for name in ("rustic_hatch", "worker"):
                peer = peers[name + "@remotebox"]
                assert peer["status"] == "running" and peer["messaging"] is True, peer

            assert b'apiAction("chat.peers", { agents_only: true })' in js
            st, _, raw = http_req(
                f"{base}/api/action", method="POST", headers=op_hdr,
                body={"action": "chat.peers", "arguments": {"agents_only": True}},
            )
            assert st == 200, (st, raw)
            agents = json.loads(raw)["data"]["peers"]
            assert sorted(p["address"] for p in agents) == ["rustic_hatch@remotebox", "violet_boron@remotebox"], agents

            # 4. Native chat.history reads store/chat_log.c hex-encoded log lines.
            chat_dir = store / "chat"
            chat_dir.mkdir(parents=True, exist_ok=True)
            msg = "Wave 6A native chat ping"
            (chat_dir / "user.log").write_text(
                f"{int(time.time())} > rustic_hatch@remotebox {msg.encode().hex()}\n"
            )
            st, _, raw = http_req(
                f"{base}/api/action",
                method="POST",
                headers=op_hdr,
                body={"action": "chat.history", "arguments": {"peer": "remotebox"}},
            )
            assert st == 200, (st, raw)
            msgs = json.loads(raw)["data"]["messages"]
            assert any(m["text"] == msg for m in msgs), msgs

            # Operator deletion must preserve native link offsets and later appends.
            manage = f"{base}/api/chat/history/manage"
            viewer = (store / "web" / "viewer.token").read_text().strip()
            user = chat_dir / "user.log"
            linked = links / "chat-abc.log"
            linked.write_bytes(b"123 < second 6869\n")
            before = user.read_bytes()
            with user.open("ab") as out:
                out.write(b"789 > someone 6262\n")
            target = {"message": "user-789000-1", "source": "chat_log"}
            st, _, raw = http_req(manage, "POST", target, op_hdr)
            single = json.loads(raw)["all"]
            assert st == 200 and single["count"] == 1
            st, _, raw = http_req(manage, "POST", dict(target, confirm=single["revision"]), op_hdr)
            assert st == 200 and json.loads(raw)["deleted"] == 1
            assert user.read_bytes() == before + b"-" * len(b"789 > someone 6262") + b"\n"
            before = user.read_bytes()
            st, _, _ = http_req(manage, "POST", {}, {"Authorization": f"Bearer {viewer}"})
            assert st == 403
            st, _, raw = http_req(manage, "POST", {}, op_hdr)
            overview = json.loads(raw)
            assert st == 200 and overview["all"]["count"] == 2, overview
            assert user.read_bytes() == before
            peer = next(row for row in overview["peers"] if row["peer"] == "rustic_hatch@remotebox")
            with user.open("ab") as out:
                out.write(b"456 > third 6262\n")
            st, _, _ = http_req(manage, "POST", {"confirm": overview["all"]["revision"]}, op_hdr)
            assert st == 409 and user.read_bytes().startswith(before)
            request = {"peer": peer["peer"], "confirm": peer["preview"]["revision"]}
            st, _, _ = http_req(manage, "POST", request, {"Authorization": f"Bearer {viewer}"})
            assert st == 403 and user.read_bytes().startswith(before)
            st, _, raw = http_req(manage, "POST", request, op_hdr)
            assert st == 200 and json.loads(raw)["deleted"] == 1, raw
            assert user.read_bytes() == b"".join(b"-" * len(line) + b"\n" for line in before.splitlines()) + b"456 > third 6262\n"
            assert linked.read_bytes() == b"123 < second 6869\n"
            st, _, raw = http_req(manage, "POST", {}, op_hdr)
            confirm = json.loads(raw)["all"]["revision"]
            st, _, raw = http_req(manage, "POST", {"confirm": confirm}, op_hdr)
            assert st == 200 and json.loads(raw)["deleted"] == 2, raw
            st, _, raw = http_req(f"{base}/api/action", "POST", {"action": "chat.history", "arguments": {}}, op_hdr)
            assert st == 200 and json.loads(raw)["data"]["messages"] == [], raw
            assert b"6869" not in linked.read_bytes()

            print("test_mcp_http_chat: PASS (Streamable HTTP /mcp, key mint, native chat.peers/history, Web Chat & Agents UI)")
        finally:
            srv.terminate()
            try:
                srv.wait(timeout=5)
            except subprocess.TimeoutExpired:
                srv.kill()
                srv.wait()


if __name__ == "__main__":
    main()
