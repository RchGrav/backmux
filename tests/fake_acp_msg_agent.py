#!/usr/bin/env python3
"""Minimal ACP stub agent and Linux event-wait helpers for tests/test_acp_msg.sh."""
import ctypes
import json
import os
import select
import socket
import stat
import subprocess
import sys
import time

PROTO = int(os.environ.get("FAKE_ACP_PROTO", "1"))
LOG_PATH = os.environ.get("FAKE_ACP_LOG", "")
GATE_PATH = os.environ.get("FAKE_ACP_GATE", "")
EXIT_GATE_PATH = os.environ.get("FAKE_ACP_EXIT_GATE", "")
INIT_DELAY = float(os.environ.get("FAKE_ACP_INIT_DELAY", "0"))

IN_MODIFY = 0x00000002
IN_CLOSE_WRITE = 0x00000008
IN_MOVED_FROM = 0x00000040
IN_MOVED_TO = 0x00000080
IN_CREATE = 0x00000100
IN_DELETE = 0x00000200
IN_NONBLOCK = 0x00000800
IN_CLOEXEC = 0x00080000


def wait_inotify(dir_path, mask, check_fn, timeout_s=15.0):
    """Block on a Linux inotify watch until check_fn() holds or timeout expires."""
    libc = ctypes.CDLL(None, use_errno=True)
    ifd = libc.inotify_init1(IN_NONBLOCK | IN_CLOEXEC)
    if ifd < 0:
        raise OSError(ctypes.get_errno(), "inotify_init1 failed")
    try:
        wd = libc.inotify_add_watch(ifd, os.fsencode(dir_path), ctypes.c_uint32(mask))
        if wd < 0:
            raise OSError(ctypes.get_errno(), f"inotify_add_watch({dir_path}) failed")
        deadline = time.monotonic() + timeout_s
        while True:
            if check_fn():
                return True
            rem = deadline - time.monotonic()
            if rem <= 0:
                return False
            r, _, _ = select.select([ifd], [], [], rem)
            if not r:
                return check_fn()
            try:
                while os.read(ifd, 4096):
                    pass
            except BlockingIOError:
                pass
    finally:
        os.close(ifd)


def wait_path_exists(path, timeout_s=15.0):
    parent = os.path.dirname(path) or "."
    return wait_inotify(parent, IN_CREATE | IN_MOVED_TO, lambda: os.path.exists(path), timeout_s)


def wait_sock(sock_path, timeout_s=15.0):
    console_dir = os.path.dirname(sock_path)
    store_dir = os.path.dirname(console_dir)
    if not os.path.isdir(console_dir):
        if not wait_inotify(
            store_dir, IN_CREATE | IN_MOVED_TO, lambda: os.path.isdir(console_dir), timeout_s
        ):
            return False
    def is_sock():
        try:
            return stat.S_ISSOCK(os.lstat(sock_path).st_mode)
        except OSError:
            return False
    return wait_inotify(console_dir, IN_CREATE | IN_MOVED_TO, is_sock, timeout_s)


def count_log_events(log_path, pred):
    if not os.path.isfile(log_path):
        return 0
    n = 0
    with open(log_path, encoding="utf-8") as f:
        for line in f:
            line = line.strip()
            if not line:
                continue
            try:
                if pred(json.loads(line)):
                    n += 1
            except json.JSONDecodeError:
                pass
    return n


def wait_log_events(log_path, pred, want, timeout_s=15.0):
    parent = os.path.dirname(log_path) or "."
    return wait_inotify(
        parent,
        IN_CREATE | IN_MODIFY | IN_MOVED_TO | IN_CLOSE_WRITE,
        lambda: count_log_events(log_path, pred) >= want,
        timeout_s,
    )


def wait_broker_ready(sock_path, log_path, ready_count, timeout_s=15.0):
    deadline = time.monotonic() + timeout_s
    if log_path:
        if not wait_log_events(
            log_path, lambda m: m.get("event") == "session_ready", ready_count, max(0.1, deadline - time.monotonic())
        ):
            return False
    if not wait_sock(sock_path, max(0.1, deadline - time.monotonic())):
        return False
    rem = max(0.1, deadline - time.monotonic())
    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as s:
        s.settimeout(rem)
        s.connect(sock_path)
        s.sendall(b'{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}\n')
        buf = b""
        while b"\n" not in buf:
            chunk = s.recv(4096)
            if not chunk:
                return False
            buf += chunk
        resp = json.loads(buf.split(b"\n", 1)[0].decode("utf-8"))
        return "result" in resp


def wait_pid_exit(record_path, timeout_s=15.0):
    with open(record_path, encoding="utf-8") as f:
        pid = int(json.load(f)["pid"])
    try:
        pfd = os.pidfd_open(pid)
    except ProcessLookupError:
        return True
    try:
        r, _, _ = select.select([pfd], [], [], timeout_s)
        return bool(r)
    finally:
        os.close(pfd)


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
    tmp_path = out_path + ".tmp"
    with open(tmp_path, "w", encoding="utf-8") as f:
        f.write(res.stdout)
        f.flush()
    os.replace(tmp_path, out_path)


def cli_wait(argv):
    cmd = argv[0]
    if cmd == "--wait-sock":
        ok = wait_sock(argv[1], float(argv[2]) if len(argv) > 2 else 15.0)
    elif cmd == "--wait-ready":
        ok = wait_broker_ready(argv[1], argv[2], int(argv[3]), float(argv[4]) if len(argv) > 4 else 15.0)
    elif cmd == "--wait-exit":
        ok = wait_pid_exit(argv[1], float(argv[2]) if len(argv) > 2 else 15.0)
    elif cmd == "--wait-prompts":
        ok = wait_log_events(
            argv[1], lambda m: m.get("method") == "session/prompt", int(argv[2]), float(argv[3]) if len(argv) > 3 else 15.0
        )
    elif cmd == "--wait-gone":
        p = argv[1]
        ok = wait_inotify(
            os.path.dirname(p) or ".", IN_DELETE | IN_MOVED_FROM, lambda: not os.path.exists(p), float(argv[2]) if len(argv) > 2 else 15.0
        )
    elif cmd == "--wait-nonempty":
        p = argv[1]
        ok = wait_inotify(
            os.path.dirname(p) or ".",
            IN_CREATE | IN_MODIFY | IN_MOVED_TO | IN_CLOSE_WRITE,
            lambda: os.path.isfile(p) and os.path.getsize(p) > 0,
            float(argv[2]) if len(argv) > 2 else 15.0,
        )
    else:
        raise SystemExit(f"unknown wait subcommand: {cmd}")
    sys.exit(0 if ok else 1)


def main():
    if len(sys.argv) > 1 and sys.argv[1].startswith("--wait-"):
        cli_wait(sys.argv[1:])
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
            record({"event": "session_ready", "method": method, "sessionId": "s-e2e"})
        elif method in ("session/load", "session/resume"):
            if params.get("mcpServers"):
                mcp_servers = params["mcpServers"]
            sid = params.get("sessionId", "s-e2e")
            send({"jsonrpc": "2.0", "id": req_id, "result": {"sessionId": sid}})
            record({"event": "session_ready", "method": method, "sessionId": sid})
        elif method == "session/prompt":
            record(msg)
            blocks = params.get("prompt") or []
            text = blocks[0].get("text", "") if blocks else ""
            if "RUN_MCP_TEST " in text:
                part = text.split("RUN_MCP_TEST ", 1)[1].strip().split()
                if len(part) >= 2:
                    run_mcp_test(mcp_servers, part[0], part[1])
            if "EXIT_ON_GATE" in text and EXIT_GATE_PATH:
                wait_path_exists(EXIT_GATE_PATH, 15.0)
                sys.exit(0)
            if "EXIT_AFTER_TURN" in text and EXIT_GATE_PATH:
                wait_path_exists(EXIT_GATE_PATH, 15.0)
                send({"jsonrpc": "2.0", "id": req_id, "result": {"stopReason": "end_turn"}})
                sys.exit(0)
            if "HOLD" in text and GATE_PATH:
                wait_path_exists(GATE_PATH, 15.0)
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
