#!/usr/bin/env bash
# End-to-end verification for FluiTTY 1.0 RC2 Host Track 5 (S2, V05–V08):
# - V05: Lower-left viewport pinning (160x50 in 80x22, 60x12 in 80x22), wide-glyph crop guard,
#        panning, and blank padding mouse rejection.
# - V06: KeepResolution vs FitApplication zoom modes (also tested with slide motion in test_motion.sh).
# - V07: Unified session-broker resize authority across simultaneously attached native TUI mux
#        and browser WebSocket client (SetResolution / ProposeSize / SizeResult / SizeCommitted + stale epoch).
# - V08: In-place TUI Playback & Find history inspection without resizing the live PTY.

set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
BM="${BACKMUX_BIN:-$ROOT/backmux}"

TMP="$(mktemp -d /tmp/bm-s2.XXXXXX)"
cleanup() {
  HOME="$TMP/home" XDG_STATE_HOME="$TMP/state" XDG_CONFIG_HOME="$TMP/cfg" \
    "$BM" web stop >/dev/null 2>&1 || true
  HOME="$TMP/home" XDG_STATE_HOME="$TMP/state" XDG_CONFIG_HOME="$TMP/cfg" \
    "$BM" purge all >/dev/null 2>&1 || true
  rm -rf "$TMP"
}
trap cleanup EXIT

mkdir -p "$TMP/home" "$TMP/state" "$TMP/cfg"
export HOME="$TMP/home"
export XDG_STATE_HOME="$TMP/state"
export XDG_CONFIG_HOME="$TMP/cfg"
export BACKMUX_ACTOR_HOME="$HOME"
export TERM="xterm-256color"

"$BM" config set wizard skipped

cat >"$TMP/app.py" <<'PY'
import os, signal, sys, termios, tty

fd = sys.stdin.fileno()
old = termios.tcgetattr(fd)
tty.setraw(fd)

clicks = []
winches = []

def render(tag="DRAW"):
    cols, rows = os.get_terminal_size()
    winches.append(f"{cols}x{rows}")
    out = ["\033[?1049h\033[?1000h\033[?1006h\033[2J"]
    out.append("\033[1;1HTL_CORNER")
    out.append(f"\033[1;{max(1, cols - 8)}HTR_{cols}x{rows}")
    if cols >= 81 and rows >= 2:
        # Place a 2-column CJK ideograph spanning columns 80..81 on row (rows - 1)
        # so an 80-col unpanned viewport crops its right half cleanly!
        out.append(f"\033[{rows - 1};80H漢")
    click_str = ",".join(clicks[-3:]) if clicks else "NONE"
    out.append(f"\033[{rows};1HBL_{tag}_{cols}x{rows}_W{len(winches)}_C[{click_str}]")
    if cols >= 30:
        out.append(f"\033[{rows};{max(1, cols - 10)}HBR_END_{cols}")
    os.write(1, "".join(out).encode("utf-8"))

def on_winch(*_):
    render("WINCH")

signal.signal(signal.SIGWINCH, on_winch)
render("INIT")

buf = b""
try:
    while True:
        chunk = os.read(fd, 256)
        if not chunk:
            break
        buf += chunk
        while b"\033[<" in buf:
            start = buf.index(b"\033[<")
            rest = buf[start + 3:]
            end_m = -1
            for idx, ch in enumerate(rest):
                if ch in (ord("M"), ord("m")):
                    end_m = idx
                    break
            if end_m < 0:
                break
            seq = rest[:end_m].decode("ascii", "replace")
            kind = chr(rest[end_m])
            buf = rest[end_m + 1:]
            parts = seq.split(";")
            if len(parts) == 3 and kind == "M":
                clicks.append(f"{parts[1]}:{parts[2]}")
                render("CLICK")
        if b"q" in buf:
            break
finally:
    os.write(1, b"\033[?1006l\033[?1000l\033[?1049l")
    termios.tcsetattr(fd, termios.TCSADRAIN, old)
PY

# Start an 80x24 native TUI mux hosting app.py (pane interior is 80x22: rows 1..22, 0-based; 1-based ruler: y=2..23).
"$BM" -dt --name host --size 80 24 -- "$BM" shell --name app python3 "$TMP/app.py"
"$BM" wait host --regex "BL_(INIT|WINCH)_80x22" --timeout 6000

# Start web server on an ephemeral loopback port so we can drive unified broker SizeControlCmd over WebSocket
# WHILE the native TUI mux (`host`) stays live-attached!
PORT="$(python3 -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1",0)); print(s.getsockname()[1]); s.close()')"
"$BM" api web.control "{\"action\":\"configure\",\"mode\":\"http-only\",\"http_only_addr\":\"127.0.0.1:$PORT\"}" >/dev/null
"$BM" web start >/dev/null

APP_ID="$("$BM" api process.observe '{"target":"app"}' | python3 -c 'import json,sys; print(json.load(sys.stdin)["data"]["id"])')"
OP_TOK="$(cat "$XDG_STATE_HOME/backmux/web/operator.token")"

python3 - "$PORT" "$APP_ID" "$OP_TOK" "$BM" <<'PY'
import http.client, json, os, socket, struct, subprocess, sys, time

port, sid, tok, bm = int(sys.argv[1]), sys.argv[2], sys.argv[3].strip(), sys.argv[4]

conn = http.client.HTTPConnection("127.0.0.1", port, timeout=10)
conn.request(
    "POST", "/api/auth/login",
    body=json.dumps({"token": tok}).encode(),
    headers={"Content-Type": "application/json", "Origin": f"http://127.0.0.1:{port}"},
)
resp = conn.getresponse()
assert resp.status == 200, f"login failed: {resp.status}"
cookie = resp.getheader("Set-Cookie").split(";")[0]
conn.close()

sock = socket.create_connection(("127.0.0.1", port), timeout=10)
key = "dGhlIHNhbXBsZSBub25jZQ=="
req = (
    f"GET /ws/terminal/{sid}?view=browser-1 HTTP/1.1\r\n"
    f"Host: 127.0.0.1:{port}\r\n"
    f"Origin: http://127.0.0.1:{port}\r\n"
    f"Cookie: {cookie}\r\n"
    "Upgrade: websocket\r\nConnection: Upgrade\r\n"
    f"Sec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n\r\n"
)
sock.sendall(req.encode())
hdr = b""
while b"\r\n\r\n" not in hdr:
    hdr += sock.recv(4096)
assert b"101" in hdr.splitlines()[0], hdr

def recv_exact(n):
    b = bytearray()
    while len(b) < n:
        c = sock.recv(n - len(b))
        if not c:
            raise EOFError("ws closed")
        b.extend(c)
    return bytes(b)

text_q = []
def pump_until(pred, timeout=5.0):
    dl = time.monotonic() + timeout
    while time.monotonic() < dl:
        for i, m in enumerate(list(text_q)):
            if pred(m):
                del text_q[i]
                return m
        sock.settimeout(max(0.05, dl - time.monotonic()))
        b = sock.recv(2)
        op, ln = b[0] & 0x0F, b[1] & 0x7F
        if ln == 126:
            ln = struct.unpack("!H", recv_exact(2))[0]
        elif ln == 127:
            ln = struct.unpack("!Q", recv_exact(8))[0]
        data = recv_exact(ln) if ln else b""
        if op == 1:
            text_q.append(json.loads(data.decode()))
    raise AssertionError(f"timeout waiting for WS SizeStreamMsg (seen={text_q!r})")

def send_json(obj):
    raw = json.dumps(obj).encode()
    mask = os.urandom(4)
    h = bytearray([0x81])
    if len(raw) < 126:
        h.append(0x80 | len(raw))
    else:
        h.append(0x80 | 126)
        h.extend(struct.pack("!H", len(raw)))
    h.extend(mask)
    sock.sendall(bytes(h) + bytes(b ^ mask[i % 4] for i, b in enumerate(raw)))

# 1. Verify initial non-stealing attach state (console owns Fit).
st0 = pump_until(lambda m: m.get("type") == "size_state")
assert st0["policy"] == {"mode": "fit", "controller": "console"}, st0
old_epoch = st0["control_epoch"]

# 2. V05: Set fixed resolution 160x50 while native 80x24 mux is attached!
send_json({"type": "set_resolution", "request_id": 1, "target": {"mode": "fixed", "cols": 160, "rows": 50}})
res_fixed = pump_until(lambda m: m.get("type") == "size_result" and m.get("request_id") == 1)
assert res_fixed["status"] == "applied" and (res_fixed["effective_cols"], res_fixed["effective_rows"]) == (160, 50), res_fixed

subprocess.run([bm, "wait", "host", "--match", "BL_WINCH_160x50", "--timeout", "5000"], check=True)
shot = subprocess.check_output([bm, "screenshot", "host", "--text"], text=True)
# Lower-left pinning: BL_WINCH_160x50 is visible at bottom-left, TL_CORNER is off-screen above,
# and the cropped wide CJK glyph '漢' at col 80..81 is blanked (never leaving a dangling half)!
assert "BL_WINCH_160x50" in shot, shot
assert "TL_CORNER" not in shot, shot
assert "漢" not in shot, shot

# Pan across all 4 corners: top-left (TL_CORNER), top-right (TR_160x50), bottom-right (BR_END_160), and corner reset!
mux_env = dict(os.environ, BACKMUX_ID="host")
subprocess.run([bm, "send", "--mux", "--viewport", "pan,0,49"], env=mux_env, check=True)
subprocess.run([bm, "wait", "host", "--match", "TL_CORNER", "--timeout", "4000"], check=True)
subprocess.run([bm, "send", "--mux", "--viewport", "pan,80,0"], env=mux_env, check=True)
subprocess.run([bm, "wait", "host", "--match", "TR_160x50", "--timeout", "4000"], check=True)
subprocess.run([bm, "send", "--mux", "--viewport", "pan,0,-49"], env=mux_env, check=True)
subprocess.run([bm, "wait", "host", "--match", "BR_END_160", "--timeout", "4000"], check=True)
subprocess.run([bm, "send", "--mux", "--viewport", "corner"], env=mux_env, check=True)
subprocess.run([bm, "wait", "host", "--match", "BL_WINCH_160x50", "--timeout", "4000"], check=True)

# 3. V05 smaller terminal (60x12 inside 80x22 pane): lower-left placement + blank padding mouse rejection!
send_json({"type": "set_resolution", "request_id": 2, "target": {"mode": "fixed", "cols": 60, "rows": 12}})
res_small = pump_until(lambda m: m.get("type") == "size_result" and m.get("request_id") == 2)
assert res_small["status"] == "applied", res_small
subprocess.run([bm, "wait", "host", "--match", "BL_WINCH_60x12", "--timeout", "5000"], check=True)

# Pane interior occupies 0-based ruler rows 1..22 (22 rows), cols 0..79.
# With 60x12 pinned lower-left: dstY = 22 - 12 = 10 -> ruler rows 1..10 are blank top padding,
# ruler rows 11..22 are app rows 0..11 (SGR 1..12); ruler cols 60..79 are blank right padding!
# Click in top blank padding (x=6, y=5) and right blank padding (x=70, y=18) -> MUST NOT register clicks!
subprocess.run([bm, "send", "host", "--mouse", "press,6,5", "--mouse", "release,6,5"], check=True)
subprocess.run([bm, "send", "host", "--mouse", "press,70,18", "--mouse", "release,70,18"], check=True)
# Now click inside lower-left destination (x=6, y=11 -> 0-based app (6,0) -> SGR 1-based 7:1)!
subprocess.run([bm, "send", "host", "--mouse", "press,6,11", "--mouse", "release,6,11"], check=True)
subprocess.run([bm, "wait", "host", "--match", "C[7:1]", "--timeout", "5000"], check=True)
shot_small = subprocess.check_output([bm, "screenshot", "host", "--text"], text=True)
assert "C[7:1]" in shot_small, f"expected ONLY valid click 7:1, got:\n{shot_small}"

# 4. V07: Browser SetResolution(Fit) + ProposeSize while native console attached, plus stale epoch rejection!
send_json({"type": "set_resolution", "request_id": 3, "target": {"mode": "fit", "view_id": "browser-1"}})
st_fit = pump_until(lambda m: m.get("type") == "size_state" and m.get("policy", {}).get("controller") == "browser-1")
browser_epoch = st_fit["control_epoch"]
assert browser_epoch > old_epoch

send_json({"type": "propose_size", "view_id": "browser-1", "epoch": old_epoch, "request_id": 4, "cols": 111, "rows": 33})
res_stale = pump_until(lambda m: m.get("type") == "size_result" and m.get("request_id") == 4)
assert res_stale["status"] == "stale", res_stale

send_json({"type": "propose_size", "view_id": "browser-1", "epoch": browser_epoch, "request_id": 5, "cols": 96, "rows": 30})
res_ok = pump_until(lambda m: m.get("type") == "size_result" and m.get("request_id") == 5)
assert res_ok["status"] == "applied" and (res_ok["effective_cols"], res_ok["effective_rows"]) == (96, 30), res_ok
comm = pump_until(lambda m: m.get("type") == "size_committed" and m.get("cols") == 96)
assert (comm["cols"], comm["rows"]) == (96, 30), comm
subprocess.run([bm, "wait", "host", "--match", "BL_WINCH_96x30", "--timeout", "5000"], check=True)

# 4b. V07 multi-tab colliding ?view=browser-1 regression: second WS receives view_bound rename
#     and self-referential SetResolution(Fit) elects sock2's canonical ID, never sock1!
sock2 = socket.create_connection(("127.0.0.1", port), timeout=10)
sock2.sendall(req.encode())
hdr2 = b""
while b"\r\n\r\n" not in hdr2:
    hdr2 += sock2.recv(4096)
assert b"101" in hdr2.splitlines()[0], hdr2

def recv_exact2(n):
    b = bytearray()
    while len(b) < n:
        c = sock2.recv(n - len(b))
        if not c:
            raise EOFError("ws2 closed")
        b.extend(c)
    return bytes(b)

text_q2 = []
def pump_until2(pred, timeout=5.0):
    dl = time.monotonic() + timeout
    while time.monotonic() < dl:
        for i, m in enumerate(list(text_q2)):
            if pred(m):
                del text_q2[i]
                return m
        sock2.settimeout(max(0.05, dl - time.monotonic()))
        b = sock2.recv(2)
        op, ln = b[0] & 0x0F, b[1] & 0x7F
        if ln == 126:
            ln = struct.unpack("!H", recv_exact2(2))[0]
        elif ln == 127:
            ln = struct.unpack("!Q", recv_exact2(8))[0]
        data = recv_exact2(ln) if ln else b""
        if op == 1:
            text_q2.append(json.loads(data.decode()))
    raise AssertionError(f"timeout waiting for WS2 SizeStreamMsg (seen={text_q2!r})")

vb2 = pump_until2(lambda m: m.get("type") == "view_bound" and m.get("view_id", "").startswith("browser-1#"))
canon2 = vb2["view_id"]
assert canon2 != "browser-1", vb2

raw_cmd2 = json.dumps({"type": "set_resolution", "request_id": 9, "target": {"mode": "fit", "view_id": "browser-1"}}).encode()
mask2 = os.urandom(4)
h2 = bytearray([0x81, 0x80 | len(raw_cmd2)]) + mask2
sock2.sendall(bytes(h2) + bytes(b ^ mask2[i % 4] for i, b in enumerate(raw_cmd2)))
st_c2 = pump_until2(lambda m: m.get("type") == "size_state" and m.get("policy", {}).get("controller") == canon2)
assert st_c2["policy"]["controller"] == canon2, st_c2
sock2.close()
sock.close()
PY

# 5. V08: Enter in-place TUI copy/history mode (`Ctrl-Space [`) and exit (`Escape`) ->
#    verify zero extra SIGWINCH resizes occurred (the exact W<N> counter before & after is identical)!
BEFORE_TOK="$("$BM" screenshot host --text | grep -Eo 'BL_WINCH_96x30_W[0-9]+_')"
[ -n "$BEFORE_TOK" ]
"$BM" send host -k C-Space -k '['
"$BM" send host -k Escape
"$BM" wait host --match "$BEFORE_TOK" --timeout 4000
AFTER_TOK="$("$BM" screenshot host --text | grep -Eo 'BL_WINCH_96x30_W[0-9]+_')"
[ "$BEFORE_TOK" = "$AFTER_TOK" ]

echo "PASS test_fluitty_s2 (V05, V06, V07, V08)"
