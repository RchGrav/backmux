"""Blocking I/O helpers for the Access end-to-end test; no polling sleeps."""
import base64
import hashlib
import json
import os
import socket
import struct
import subprocess
import time


def node_call(js_file, method, args):
    """Keep phrases and intermediate credentials off argv and failure output."""
    script = """
const fs = require('fs');
const req = JSON.parse(fs.readFileSync(0, 'utf8'));
const client = require(process.argv[1]);
process.stdout.write(JSON.stringify(client[req.method](...req.args)));
"""
    proc = subprocess.run(
        ["node", "-e", script, str(js_file)],
        input=json.dumps({"method": method, "args": args}),
        text=True, capture_output=True, timeout=30,
    )
    assert proc.returncode == 0, f"browser JS client {method} failed"
    return json.loads(proc.stdout)


def ws_handshake_and_probe(host, port, path, tls_ctx=None, extra_headers=None, after_probe=None):
    """Require a complete terminal frame and a matching Ping/Pong round trip."""
    raw_sock = socket.create_connection((host, port), timeout=8)
    sock = tls_ctx.wrap_socket(raw_sock, server_hostname=host) if tls_ctx else raw_sock
    try:
        key = base64.b64encode(os.urandom(16)).decode("ascii")
        scheme = "https" if tls_ctx else "http"
        lines = [
            f"GET {path} HTTP/1.1", f"Host: {host}:{port}",
            f"Origin: {scheme}://{host}:{port}", "Upgrade: websocket",
            "Connection: Upgrade", f"Sec-WebSocket-Key: {key}",
            "Sec-WebSocket-Version: 13",
        ]
        lines.extend(f"{k}: {v}" for k, v in (extra_headers or {}).items())
        sock.sendall(("\r\n".join(lines) + "\r\n\r\n").encode())
        buf = b""
        while b"\r\n\r\n" not in buf:
            chunk = sock.recv(4096)
            assert chunk, "WebSocket closed before response headers"
            buf += chunk
        head, rest = buf.split(b"\r\n\r\n", 1)
        status = int(head.splitlines()[0].split()[1])
        if status != 101:
            return status
        expected = base64.b64encode(hashlib.sha1(
            (key + "258EAFA5-E914-47DA-95CA-C5AB0DC85B11").encode()
        ).digest())
        assert expected in head, "incorrect WebSocket accept header"
        pending = bytearray(rest)
        deadline = time.monotonic() + 8

        def take(count):
            while len(pending) < count:
                remaining = deadline - time.monotonic()
                assert remaining > 0, "timed out reading complete WebSocket frame"
                sock.settimeout(remaining)
                chunk = sock.recv(4096)
                if not chunk:
                    raise EOFError("WebSocket closed before complete frame")
                pending.extend(chunk)
            result = bytes(pending[:count])
            del pending[:count]
            return result

        def frame():
            first, second = take(2)
            assert first & 0x80, "unexpected fragmented server frame"
            assert not second & 0x80, "server frames must be unmasked"
            size = second & 0x7f
            if size == 126:
                size = struct.unpack("!H", take(2))[0]
            elif size == 127:
                size = struct.unpack("!Q", take(8))[0]
            assert size < 16 * 1024 * 1024, "oversized WebSocket frame"
            return first & 0x0f, take(size)

        opcode, payload = frame()
        assert opcode in (1, 2) and payload, "expected nonempty terminal data frame"
        saw_terminal_data = opcode == 2
        saw_pong = False
        mask = os.urandom(4)
        ping = b"bmping"
        masked = bytes(b ^ mask[i % 4] for i, b in enumerate(ping))
        sock.sendall(bytes([0x89, 0x80 | len(ping)]) + mask + masked)
        while True:
            opcode, payload = frame()
            if opcode == 10:
                assert payload == ping, "WebSocket Pong did not match Ping"
                saw_pong = True
            else:
                assert opcode in (1, 2), "WebSocket closed before terminal data and Pong"
                saw_terminal_data |= opcode == 2 and bool(payload)
            if saw_terminal_data and saw_pong:
                break
        if after_probe:
            after_probe()
            deadline = time.monotonic() + 8
            try:
                while True:
                    opcode, _ = frame()
                    if opcode == 8:
                        break
                    assert opcode in (1, 2), "unexpected frame while awaiting revocation closure"
            except EOFError:
                pass
        return 101
    finally:
        sock.close()
