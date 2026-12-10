#!/usr/bin/env bash
# End-to-end tests for the host-side sandbox HTTP/HTTPS proxy, CLONE_NEWNET
# bridge, SSRF defense, live `network connect|disconnect`, and `-p` port forwarding.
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

# Start a local host HTTP server on an ephemeral 127.0.0.1 port.
python3 - "$TEST_ROOT/srv_port" <<'PY' &
import http.server, socketserver, sys

class Handler(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        body = b"SANDBOX_PROXY_PAYLOAD_200"
        self.send_response(200)
        self.send_header("Content-Type", "text/plain")
        self.send_header("Content-Length", str(len(body)))
        self.send_header("Connection", "close")
        self.end_headers()
        self.wfile.write(body)
    def log_message(self, fmt, *args):
        pass

with socketserver.TCPServer(("127.0.0.1", 0), Handler) as httpd:
    port = httpd.server_address[1]
    with open(sys.argv[1], "w") as f:
        f.write(str(port))
    httpd.serve_forever()
PY
SRV_PID=$!

for _ in $(seq 1 40); do
    [ -s "$TEST_ROOT/srv_port" ] && break
    sleep 0.1
done
SRV_PORT="$(cat "$TEST_ROOT/srv_port")"

# Create custom allow-list network allowing 127.0.0.1.
"$BIN" network create testallow --allow 127.0.0.1

# 1. Allowed HTTP GET + CONNECT, direct bypass blocked, non-allowed returns 403 + X-Backmux-Blocked.
cat > "$TEST_ROOT/work/proxy_core.py" <<'PY'
import os, socket, sys, urllib.parse

srv_port = int(sys.argv[1])
proxy = os.environ.get("HTTP_PROXY", "")
assert proxy.startswith("http://127.0.0.1:"), f"bad HTTP_PROXY={proxy}"
assert os.environ.get("HTTPS_PROXY") == proxy
assert os.environ.get("NO_PROXY") == "localhost,127.0.0.1"
p = urllib.parse.urlparse(proxy)
phost, pport = p.hostname, p.port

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

# 1a. Plain HTTP GET through proxy -> 200 + exact body.
r1 = raw_proxy(f"GET http://127.0.0.1:{srv_port}/ HTTP/1.1\r\nHost: 127.0.0.1:{srv_port}\r\nProxy-Connection: keep-alive\r\n\r\n".encode())
assert b"200 OK" in r1 and b"SANDBOX_PROXY_PAYLOAD_200" in r1, f"GET failed: {r1!r}"

# 1b. CONNECT tunnel through proxy -> 200 Connection Established + tunneled GET body.
with socket.create_connection((phost, pport), timeout=5) as s:
    s.sendall(f"CONNECT 127.0.0.1:{srv_port} HTTP/1.1\r\nHost: 127.0.0.1:{srv_port}\r\n\r\n".encode())
    head = s.recv(1024)
    assert head.startswith(b"HTTP/1.1 200"), f"CONNECT head failed: {head!r}"
    s.sendall(f"GET / HTTP/1.1\r\nHost: 127.0.0.1:{srv_port}\r\nConnection: close\r\n\r\n".encode())
    chunks = []
    while True:
        d = s.recv(4096)
        if not d:
            break
        chunks.append(d)
    r2 = b"".join(chunks)
    assert b"SANDBOX_PROXY_PAYLOAD_200" in r2, f"CONNECT body failed: {r2!r}"

# 1c. Direct TCP bypass fails (CLONE_NEWNET has only lo).
try:
    with socket.create_connection(("1.1.1.1", 80), timeout=1):
        raise AssertionError("direct connect unexpectedly succeeded")
except OSError:
    pass

# 1d. Disallowed host returns 403 + X-Backmux-Blocked.
r3 = raw_proxy(b"GET http://blocked.example.com/ HTTP/1.1\r\nHost: blocked.example.com\r\n\r\n")
assert r3.startswith(b"HTTP/1.1 403"), f"expected 403: {r3!r}"
assert b"X-Backmux-Blocked: blocked.example.com" in r3, f"missing header: {r3!r}"

print("PROXY_CORE_OK")
PY
out=""
rc=0
out="$(BACKMUX_TEST_PROXY_ALLOW_LOOPBACK=1 "$BIN" run --sandbox --network testallow -- python3 "$TEST_ROOT/work/proxy_core.py" "$SRV_PORT" 2>&1)" || rc=$?
if [ "$rc" -eq 0 ] && printf '%s\n' "$out" | grep -q "PROXY_CORE_OK"; then
    pass "HTTP GET, CONNECT tunnel, direct bypass refusal, and 403 X-Backmux-Blocked"
else
    fail "proxy core checks (rc=$rc out=$out)"
fi

# 2. Default --network default when --sandbox is passed without --network.
out=""
rc=0
out="$("$BIN" run --sandbox -- /bin/sh -c 'test -n "${HTTP_PROXY:-}" && echo DEFAULT_NET_OK' 2>&1)" || rc=$?
if [ "$rc" -eq 0 ] && printf '%s\n' "$out" | grep -q "DEFAULT_NET_OK"; then
    pass "--sandbox without --network defaults to --network default with HTTP_PROXY set"
else
    fail "--sandbox default network (rc=$rc out=$out)"
fi

# 3. SSRF protection WITHOUT BACKMUX_TEST_PROXY_ALLOW_LOOPBACK: even allowed 127.0.0.1 is 403.
cat > "$TEST_ROOT/work/ssrf_probe.py" <<'PY'
import os, socket, sys, urllib.parse
srv_port = int(sys.argv[1])
p = urllib.parse.urlparse(os.environ["HTTP_PROXY"])
with socket.create_connection((p.hostname, p.port), timeout=5) as s:
    s.sendall(f"GET http://127.0.0.1:{srv_port}/ HTTP/1.1\r\nHost: 127.0.0.1:{srv_port}\r\n\r\n".encode())
    resp = s.recv(4096)
assert resp.startswith(b"HTTP/1.1 403"), f"expected SSRF 403: {resp!r}"
assert b"SSRF protection" in resp, f"expected SSRF reason: {resp!r}"
print("SSRF_BLOCK_OK")
PY
out=""
rc=0
out="$(env -u BACKMUX_TEST_PROXY_ALLOW_LOOPBACK "$BIN" run --sandbox --network testallow -- python3 "$TEST_ROOT/work/ssrf_probe.py" "$SRV_PORT" 2>&1)" || rc=$?
if [ "$rc" -eq 0 ] && printf '%s\n' "$out" | grep -q "SSRF_BLOCK_OK"; then
    pass "SSRF defense blocks loopback 127.0.0.1 with 403 even when in allow-list"
else
    fail "SSRF defense (rc=$rc out=$out)"
fi

# 4. Live `backmux network disconnect` and `backmux network connect`.
cat > "$TEST_ROOT/work/live_probe.py" <<'PY'
import os, socket, sys, time, urllib.parse
srv_port = int(sys.argv[1])
out_path = sys.argv[2]
p = urllib.parse.urlparse(os.environ["HTTP_PROXY"])
while True:
    try:
        with socket.create_connection((p.hostname, p.port), timeout=3) as s:
            s.sendall(f"GET http://127.0.0.1:{srv_port}/ HTTP/1.1\r\nHost: 127.0.0.1:{srv_port}\r\n\r\n".encode())
            head = s.recv(128).decode("utf-8", "replace")
            code = head.split(" ")[1] if len(head.split(" ")) > 1 else "ERR"
    except Exception:
        code = "ERR"
    tmp = out_path + ".tmp"
    with open(tmp, "w") as f:
        f.write(code)
    os.replace(tmp, out_path)
    time.sleep(0.15)
PY

live_id="$(BACKMUX_TEST_PROXY_ALLOW_LOOPBACK=1 "$BIN" run -d --name live_net --sandbox --network testallow -- \
    python3 "$TEST_ROOT/work/live_probe.py" "$SRV_PORT" "$TEST_ROOT/work/live_status.txt")"

wait_status() {
    local want="$1"
    for _ in $(seq 1 40); do
        if [ -f "$TEST_ROOT/work/live_status.txt" ] && [ "$(cat "$TEST_ROOT/work/live_status.txt")" = "$want" ]; then
            return 0
        fi
        sleep 0.1
    done
    return 1
}

if wait_status 200; then
    pass "live sandboxed process reaches allowed host (200)"
else
    fail "live sandboxed process initial status (got $(cat "$TEST_ROOT/work/live_status.txt" 2>/dev/null || echo none))"
fi

"$BIN" network disconnect live_net
if wait_status 403 && grep -q '"sandbox_network": "none"' "$HOME/.local/state/backmux/$live_id.json"; then
    pass "live network disconnect switches proxy to 403 and updates record"
else
    fail "live network disconnect (status=$(cat "$TEST_ROOT/work/live_status.txt" 2>/dev/null || echo none))"
fi

"$BIN" network connect testallow live_net
if wait_status 200 && grep -q '"sandbox_network": "testallow"' "$HOME/.local/state/backmux/$live_id.json"; then
    pass "live network connect restores 200 and updates record"
else
    fail "live network connect (status=$(cat "$TEST_ROOT/work/live_status.txt" 2>/dev/null || echo none))"
fi

"$BIN" kill live_net >/dev/null 2>&1 || true
for _ in $(seq 1 30); do
    [ ! -d "$HOME/.local/state/backmux/sandbox/$live_id" ] && break
    sleep 0.1
done
if [ ! -d "$HOME/.local/state/backmux/sandbox/$live_id" ]; then
    pass "host proxy cleans up sandbox/<id> directory on process exit"
else
    fail "sandbox/$live_id directory still exists after process exit"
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
