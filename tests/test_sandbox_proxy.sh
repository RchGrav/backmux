#!/usr/bin/env bash
# End-to-end tests for the host-side sandbox HTTP/HTTPS proxy, CLONE_NEWNET
# bridge, SSRF defense, TLS SNI enforcement, Host-header smuggling, RO bridge,
# live `network connect|disconnect` (including open-tunnel cut), long HOME
# paths (> SUN_LEN), and `-p` port forwarding.
set -euo pipefail

BIN="${BACKMUX_TEST_BIN:-./backmux-test}"
if [ ! -x "$BIN" ]; then
    echo "FAIL: test binary not found: $BIN" >&2
    exit 1
fi
BIN="$(cd "$(dirname "$BIN")" && pwd)/$(basename "$BIN")"

if [ "$(uname -s)" != "Linux" ] || ! unshare -Umr true 2>/dev/null; then
    echo "=== test_sandbox_proxy.sh: SKIP (unprivileged user namespaces unavailable) ==="
    exit 0
fi
# --sandbox refuses root; test_sandbox.sh checks that refusal with
# BACKMUX_TEST_FAKE_ROOT, so the suite run as root skips the sandbox itself.
if [ "$(id -u)" -eq 0 ]; then
    echo "=== test_sandbox_proxy.sh: SKIP (--sandbox refuses to run as root) ==="
    exit 0
fi
if ! command -v python3 >/dev/null 2>&1; then
    echo "=== test_sandbox_proxy.sh: SKIP (python3 unavailable) ==="
    exit 0
fi

TEST_ROOT="$(mktemp -d)"
SRV_PID=""
cleanup() {
    [ -n "$SRV_PID" ] && kill "$SRV_PID" 2>/dev/null || true
    "$BIN" kill live_net >/dev/null 2>&1 || true
    "$BIN" kill nosb_proc >/dev/null 2>&1 || true
    "$BIN" kill sb_portfwd >/dev/null 2>&1 || true
    chmod -R u+w "$TEST_ROOT" 2>/dev/null || true
    rm -rf "$TEST_ROOT"
}
trap cleanup EXIT

export HOME="$TEST_ROOT/home"
export XDG_CONFIG_HOME="$HOME/.config"
export XDG_STATE_HOME="$HOME/.local/state"
mkdir -p "$HOME/.config/backmux" "$HOME/.local/state/backmux" "$TEST_ROOT/work"
cd "$TEST_ROOT/work"

PASS=0
FAIL=0
pass() { PASS=$((PASS + 1)); printf '  PASS: %s\n' "$1"; }
fail() { FAIL=$((FAIL + 1)); printf '  FAIL: %s\n' "$1" >&2; }

echo "=== test_sandbox_proxy.sh ==="

# Start a local host test server on 127.0.0.1:0 handling both plain HTTP and
# TLS ClientHello bytes (for CONNECT SNI + live open-tunnel cut tests).
python3 - "$TEST_ROOT/srv_port" <<'PY' &
import socket, sys, threading

def handle(conn):
    try:
        data = conn.recv(4096)
        if not data:
            return
        if data[0] == 0x16:
            conn.sendall(b"TLS_HELLO_OK")
            while True:
                more = conn.recv(4096)
                if not more:
                    break
                conn.sendall(more)
        else:
            body = b"SANDBOX_PROXY_PAYLOAD_200"
            resp = (
                b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\n"
                + f"Content-Length: {len(body)}\r\nConnection: close\r\n\r\n".encode()
                + body
            )
            conn.sendall(resp)
    except Exception:
        pass
    finally:
        conn.close()

srv = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
srv.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
srv.bind(("127.0.0.1", 0))
srv.listen(32)
with open(sys.argv[1], "w") as f:
    f.write(str(srv.getsockname()[1]))
while True:
    c, _ = srv.accept()
    threading.Thread(target=handle, args=(c,), daemon=True).start()
PY
SRV_PID=$!

for _ in $(seq 1 40); do
    [ -s "$TEST_ROOT/srv_port" ] && break
    sleep 0.1
done
SRV_PORT="$(cat "$TEST_ROOT/srv_port")"

# Create custom allow-list network allowing 127.0.0.1 and localhost.
"$BIN" network create testallow --allow 127.0.0.1 localhost

# 1. HTTP GET, Host smuggling refusal, CONNECT SNI verification, direct bypass refusal,
#    non-allowed 403, and read-only /tmp/.backmux-net symlink-swap protection.
cat > "$TEST_ROOT/work/proxy_core.py" <<'PY'
import os, socket, struct, sys, urllib.parse

srv_port = int(sys.argv[1])
proxy = os.environ.get("HTTP_PROXY", "")
assert proxy.startswith("http://127.0.0.1:"), f"bad HTTP_PROXY={proxy}"
assert os.environ.get("HTTPS_PROXY") == proxy
assert os.environ.get("NO_PROXY") == "localhost,127.0.0.1"
p = urllib.parse.urlparse(proxy)
phost, pport = p.hostname, p.port

def build_client_hello(sni):
    body = bytearray(b"\x03\x03" + b"\x00" * 32 + b"\x00\x00\x02\x13\x01\x01\x00")
    if sni is not None:
        h = sni.encode()
        entry = b"\x00" + struct.pack("!H", len(h)) + h
        ext = struct.pack("!H", len(entry)) + entry
        exts = struct.pack("!HH", 0x0000, len(ext)) + ext
        body += struct.pack("!H", len(exts)) + exts
    else:
        body += b"\x00\x00"
    hs = b"\x01" + len(body).to_bytes(3, "big") + body
    return bytes(b"\x16\x03\x01" + struct.pack("!H", len(hs)) + hs)

def raw_proxy(req: bytes) -> bytes:
    with socket.create_connection((phost, pport), timeout=5) as s:
        s.sendall(req)
        chunks = []
        while True:
            d = s.recv(4096)
            if not d:
                break
            chunks.append(d)
        return b"".join(chunks)

# 1a. Plain HTTP GET -> 200 + exact body.
r1 = raw_proxy(f"GET http://127.0.0.1:{srv_port}/ HTTP/1.1\r\nHost: 127.0.0.1:{srv_port}\r\nProxy-Connection: keep-alive\r\n\r\n".encode())
assert b"200 OK" in r1 and b"SANDBOX_PROXY_PAYLOAD_200" in r1, f"GET failed: {r1!r}"

# 1b. Host header mismatch & duplicate Host header -> 400.
rmis = raw_proxy(f"GET http://127.0.0.1:{srv_port}/ HTTP/1.1\r\nHost: evil.example.com\r\n\r\n".encode())
assert rmis.startswith(b"HTTP/1.1 400"), f"expected 400 on Host mismatch: {rmis!r}"
rdup = raw_proxy(f"GET http://127.0.0.1:{srv_port}/ HTTP/1.1\r\nHost: 127.0.0.1:{srv_port}\r\nHost: 127.0.0.1:{srv_port}\r\n\r\n".encode())
assert rdup.startswith(b"HTTP/1.1 400"), f"expected 400 on dup Host: {rdup!r}"

# 1c. CONNECT with matching TLS SNI -> 200 + upstream receives ClientHello.
with socket.create_connection((phost, pport), timeout=5) as s:
    s.sendall(f"CONNECT localhost:{srv_port} HTTP/1.1\r\nHost: localhost:{srv_port}\r\n\r\n".encode())
    head = s.recv(1024)
    assert head.startswith(b"HTTP/1.1 200"), f"CONNECT head failed: {head!r}"
    s.sendall(build_client_hello("localhost"))
    ack = s.recv(1024)
    assert ack == b"TLS_HELLO_OK", f"CONNECT SNI match failed: {ack!r}"

# 1d. CONNECT with mismatched SNI -> closed without reaching upstream.
with socket.create_connection((phost, pport), timeout=5) as s:
    s.sendall(f"CONNECT localhost:{srv_port} HTTP/1.1\r\nHost: localhost:{srv_port}\r\n\r\n".encode())
    head = s.recv(1024)
    assert head.startswith(b"HTTP/1.1 200")
    s.sendall(build_client_hello("evil.example.com"))
    ack = s.recv(1024)
    assert ack == b"", f"mismatched SNI unexpectedly reached upstream: {ack!r}"

# 1e. CONNECT with non-TLS bytes -> closed without reaching upstream.
with socket.create_connection((phost, pport), timeout=5) as s:
    s.sendall(f"CONNECT localhost:{srv_port} HTTP/1.1\r\nHost: localhost:{srv_port}\r\n\r\n".encode())
    head = s.recv(1024)
    assert head.startswith(b"HTTP/1.1 200")
    s.sendall(b"SSH-2.0-OpenSSH_9.0\r\n")
    ack = s.recv(1024)
    assert ack == b"", f"non-TLS unexpectedly reached upstream: {ack!r}"

# 1f. Direct TCP bypass fails (CLONE_NEWNET has only lo).
try:
    with socket.create_connection(("1.1.1.1", 80), timeout=1):
        raise AssertionError("direct connect unexpectedly succeeded")
except OSError:
    pass

# 1g. Disallowed host returns 403 + X-Backmux-Blocked.
r3 = raw_proxy(b"GET http://blocked.example.com/ HTTP/1.1\r\nHost: blocked.example.com\r\n\r\n")
assert r3.startswith(b"HTTP/1.1 403"), f"expected 403: {r3!r}"
assert b"X-Backmux-Blocked: blocked.example.com" in r3, f"missing header: {r3!r}"

# 1h. /tmp/.backmux-net is mounted read-only (symlink swap / write refused with EROFS).
try:
    os.symlink("/etc/passwd", "/tmp/.backmux-net/evil_swap.sock")
    raise AssertionError("symlink inside /tmp/.backmux-net unexpectedly succeeded")
except OSError:
    pass

print("PROXY_CORE_OK")
PY
out=""
rc=0
out="$(BACKMUX_TEST_PROXY_ALLOW_LOOPBACK=1 "$BIN" run --sandbox --network testallow -- python3 "$TEST_ROOT/work/proxy_core.py" "$SRV_PORT" 2>&1)" || rc=$?
if [ "$rc" -eq 0 ] && printf '%s\n' "$out" | grep -q "PROXY_CORE_OK"; then
    pass "HTTP GET, Host-smuggling 400, CONNECT SNI verification, RO bridge, bypass refusal, 403"
else
    fail "proxy core checks (rc=$rc out=$out)"
fi

# 2. Default --network default + long HOME path (>80 bytes, > SUN_LEN 108 bytes) + GC skips fresh (<60s) dirs.
LONG_HOME="$TEST_ROOT/long_home_directory_name_exceeding_eighty_bytes_0123456789_abcdefghij_klmnop"
mkdir -p "$LONG_HOME/.config/backmux" "$LONG_HOME/.local/state/backmux/sandbox/fresh.1.1"
: > "$LONG_HOME/.local/state/backmux/sandbox/fresh.1.1/lock"
out=""
rc=0
out="$(HOME="$LONG_HOME" XDG_CONFIG_HOME="$LONG_HOME/.config" XDG_STATE_HOME="$LONG_HOME/.local/state" \
    "$BIN" run --sandbox -- /bin/sh -c 'test -n "${HTTP_PROXY:-}" && echo DEFAULT_LONG_OK' 2>&1)" || rc=$?
if [ "$rc" -eq 0 ] && printf '%s\n' "$out" | grep -q "DEFAULT_LONG_OK" && \
   [ -d "$LONG_HOME/.local/state/backmux/sandbox/fresh.1.1" ]; then
    pass "--sandbox defaults to --network default, handles >80-byte HOME (>SUN_LEN), and GC skips <60s dirs"
else
    fail "--sandbox default network / long HOME / GC fresh dir (rc=$rc out=$out)"
fi

# 3. SSRF protection, non-80 HTTP, non-443 CONNECT, and '@' in CONNECT target.
cat > "$TEST_ROOT/work/ssrf_probe.py" <<'PY'
import os, socket, sys, urllib.parse
srv_port = int(sys.argv[1])
p = urllib.parse.urlparse(os.environ["HTTP_PROXY"])
def ask(req: bytes) -> bytes:
    with socket.create_connection((p.hostname, p.port), timeout=5) as s:
        s.sendall(req)
        return s.recv(4096)

resp = ask(b"GET http://127.0.0.1/ HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n")
assert resp.startswith(b"HTTP/1.1 403") and b"SSRF protection" in resp, f"expected SSRF 403: {resp!r}"

resp_http80 = ask(f"GET http://127.0.0.1:{srv_port}/ HTTP/1.1\r\nHost: 127.0.0.1:{srv_port}\r\n\r\n".encode())
assert resp_http80.startswith(b"HTTP/1.1 403") and b"port 80" in resp_http80, f"expected port-80 403: {resp_http80!r}"

resp2 = ask(b"CONNECT localhost:22 HTTP/1.1\r\nHost: localhost:22\r\n\r\n")
assert resp2.startswith(b"HTTP/1.1 403") and b"port 443" in resp2, f"expected port-443 403: {resp2!r}"

resp3 = ask(b"CONNECT user@localhost:443 HTTP/1.1\r\nHost: localhost:443\r\n\r\n")
assert resp3.startswith(b"HTTP/1.1 400") and b"X-Backmux-Blocked" not in resp3, f"expected 400 on @: {resp3!r}"
print("SSRF_AND_PORTS_OK")
PY
out=""
rc=0
out="$(env -u BACKMUX_TEST_PROXY_ALLOW_LOOPBACK "$BIN" run --sandbox --network testallow -- python3 "$TEST_ROOT/work/ssrf_probe.py" "$SRV_PORT" 2>&1)" || rc=$?
if [ "$rc" -eq 0 ] && printf '%s\n' "$out" | grep -q "SSRF_AND_PORTS_OK"; then
    pass "SSRF blocks loopback, HTTP restricts port 80, CONNECT restricts port 443 and refuses @"
else
    fail "SSRF / port defense (rc=$rc out=$out)"
fi

# 4. Live `backmux network disconnect` cuts an ALREADY-OPEN CONNECT tunnel + reconnect restores 200.
cat > "$TEST_ROOT/work/live_probe.py" <<'PY'
import os, socket, struct, sys, time, urllib.parse
srv_port = int(sys.argv[1])
status_path = sys.argv[2]
tunnel_path = sys.argv[3]
p = urllib.parse.urlparse(os.environ["HTTP_PROXY"])

def build_hello(sni):
    h = sni.encode()
    entry = b"\x00" + struct.pack("!H", len(h)) + h
    ext = struct.pack("!H", len(entry)) + entry
    exts = struct.pack("!HH", 0x0000, len(ext)) + ext
    body = b"\x03\x03" + b"\x00" * 32 + b"\x00\x00\x02\x13\x01\x01\x00" + struct.pack("!H", len(exts)) + exts
    hs = b"\x01" + len(body).to_bytes(3, "big") + body
    return b"\x16\x03\x01" + struct.pack("!H", len(hs)) + hs

def write_atomic(path, text):
    tmp = path + ".tmp"
    with open(tmp, "w") as f:
        f.write(text)
    os.replace(tmp, path)

# Open a persistent CONNECT tunnel first.
tun = socket.create_connection((p.hostname, p.port), timeout=5)
tun.sendall(f"CONNECT localhost:{srv_port} HTTP/1.1\r\nHost: localhost:{srv_port}\r\n\r\n".encode())
assert tun.recv(1024).startswith(b"HTTP/1.1 200")
tun.sendall(build_hello("localhost"))
assert tun.recv(1024) == b"TLS_HELLO_OK"
tun.settimeout(0.1)
write_atomic(tunnel_path, "OPEN")

while True:
    if tun is not None:
        try:
            d = tun.recv(64)
            if d == b"":
                write_atomic(tunnel_path, "CUT")
                tun.close()
                tun = None
        except socket.timeout:
            pass
        except OSError:
            write_atomic(tunnel_path, "CUT")
            tun.close()
            tun = None
    try:
        with socket.create_connection((p.hostname, p.port), timeout=3) as s:
            s.sendall(f"GET http://127.0.0.1:{srv_port}/ HTTP/1.1\r\nHost: 127.0.0.1:{srv_port}\r\n\r\n".encode())
            head = s.recv(128).decode("utf-8", "replace")
            code = head.split(" ")[1] if len(head.split(" ")) > 1 else "ERR"
    except Exception:
        code = "ERR"
    write_atomic(status_path, code)
    time.sleep(0.15)
PY

live_id="$(BACKMUX_TEST_PROXY_ALLOW_LOOPBACK=1 "$BIN" run -d --name live_net --sandbox --network testallow -- \
    python3 "$TEST_ROOT/work/live_probe.py" "$SRV_PORT" "$TEST_ROOT/work/live_status.txt" "$TEST_ROOT/work/tunnel_state.txt")"

wait_file() {
    local path="$1" want="$2"
    for _ in $(seq 1 40); do
        if [ -f "$path" ] && [ "$(cat "$path")" = "$want" ]; then
            return 0
        fi
        sleep 0.1
    done
    return 1
}

if wait_file "$TEST_ROOT/work/tunnel_state.txt" "OPEN" && \
   wait_file "$TEST_ROOT/work/live_status.txt" "200" && \
   grep -q '"sandbox_dir":' "$HOME/.local/state/backmux/$live_id.json" && \
   [ ! -e "$HOME/.local/state/backmux/sandbox/$live_id.active" ]; then
    pass "live sandboxed process opens CONNECT tunnel, records sandbox_dir (no .active), returns 200"
else
    fail "live initial state (tun=$(cat "$TEST_ROOT/work/tunnel_state.txt" 2>/dev/null) st=$(cat "$TEST_ROOT/work/live_status.txt" 2>/dev/null))"
fi

"$BIN" network disconnect live_net
if wait_file "$TEST_ROOT/work/tunnel_state.txt" "CUT" && \
   wait_file "$TEST_ROOT/work/live_status.txt" "403" && \
   grep -q '"sandbox_network": "none"' "$HOME/.local/state/backmux/$live_id.json"; then
    pass "live network disconnect cuts open CONNECT tunnel, returns 403, updates record"
else
    fail "live network disconnect (tun=$(cat "$TEST_ROOT/work/tunnel_state.txt" 2>/dev/null) st=$(cat "$TEST_ROOT/work/live_status.txt" 2>/dev/null))"
fi

"$BIN" network connect testallow live_net
if wait_file "$TEST_ROOT/work/live_status.txt" "200" && \
   grep -q '"sandbox_network": "testallow"' "$HOME/.local/state/backmux/$live_id.json"; then
    pass "live network connect restores 200 and updates record"
else
    fail "live network connect (st=$(cat "$TEST_ROOT/work/live_status.txt" 2>/dev/null))"
fi

"$BIN" kill live_net >/dev/null 2>&1 || true
for _ in $(seq 1 30); do
    if ! ls "$HOME/.local/state/backmux/sandbox/$live_id".* >/dev/null 2>&1; then
        break
    fi
    sleep 0.1
done
if ! ls "$HOME/.local/state/backmux/sandbox/$live_id".* >/dev/null 2>&1; then
    pass "host proxy cleans up unique sandbox dir on process exit"
else
    fail "sandbox dir for $live_id still exists after process exit"
fi

# 5. Live connect/disconnect refused on non-sandboxed process.
"$BIN" run -d --name nosb_proc -- sleep 30 >/dev/null
out=""
rc=0
out="$("$BIN" network disconnect nosb_proc 2>&1)" || rc=$?
if [ "$rc" -ne 0 ] && printf '%s\n' "$out" | grep -qi "not running in a sandbox"; then
    pass "network disconnect refused on non-sandboxed process"
else
    fail "network disconnect non-sandboxed refusal (rc=$rc out=$out)"
fi
"$BIN" kill nosb_proc >/dev/null 2>&1 || true

# 6. Port forwarding -p HOSTPORT:PORT inside --sandbox --network none.
read -r HOST_PORT IN_PORT <<EOF
$(python3 -c '
import socket
s1 = socket.socket(); s1.bind(("127.0.0.1", 0)); p1 = s1.getsockname()[1]; s1.close()
s2 = socket.socket(); s2.bind(("127.0.0.1", 0)); p2 = s2.getsockname()[1]; s2.close()
print(p1, p2)
')
EOF

cat > "$TEST_ROOT/work/in_srv.py" <<'PY'
import http.server, socketserver, sys

class H(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        body = b"PORT_FWD_PAYLOAD_OK"
        self.send_response(200)
        self.send_header("Content-Length", str(len(body)))
        self.send_header("Connection", "close")
        self.end_headers()
        self.wfile.write(body)
    def log_message(self, fmt, *args):
        pass

with socketserver.TCPServer(("127.0.0.1", int(sys.argv[1])), H) as httpd:
    httpd.serve_forever()
PY

fwd_id="$("$BIN" run -d --name sb_portfwd --sandbox --network none -p "$HOST_PORT:$IN_PORT" -- \
    python3 "$TEST_ROOT/work/in_srv.py" "$IN_PORT")"

fwd_body=""
for _ in $(seq 1 40); do
    fwd_body="$(python3 - "$HOST_PORT" <<'PY' 2>/dev/null || true
import sys, urllib.request
with urllib.request.urlopen(f"http://127.0.0.1:{sys.argv[1]}/", timeout=1) as r:
    print(r.status, r.read().decode())
PY
)"
    if printf '%s\n' "$fwd_body" | grep -q "200 PORT_FWD_PAYLOAD_OK"; then
        break
    fi
    sleep 0.15
done
if printf '%s\n' "$fwd_body" | grep -q "200 PORT_FWD_PAYLOAD_OK" && \
   grep -q "\"sandbox_ports\": \[\"$HOST_PORT:$IN_PORT\"\]" "$HOME/.local/state/backmux/$fwd_id.json"; then
    pass "-p HOSTPORT:PORT forwards traffic into CLONE_NEWNET and persists sandbox_ports"
else
    fail "-p port forwarding (body=$fwd_body rec=$(cat "$HOME/.local/state/backmux/$fwd_id.json" 2>/dev/null))"
fi
"$BIN" kill sb_portfwd >/dev/null 2>&1 || true

echo "=== test_sandbox_proxy.sh: $PASS passed, $FAIL failed ==="
[ "$FAIL" -eq 0 ]
