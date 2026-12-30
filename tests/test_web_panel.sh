#!/usr/bin/env bash
# End-to-end isolated TUI verification for the unified Guided & Advanced
# Web & ACME Server window (A1 #197, A2 #84, A3 #198) at compact (64x18),
# 80x24, and 120x40 sizes, plus web.status / web.control / web.open and
# lifecycle checks.
set -euo pipefail
. "$(dirname "$0")/as_test_user.sh"
if [ "${BACKMUX_CONSOLE_TRANSPORT:-}" = fifo ]; then
    echo "test_web_panel: SKIP (requires Unix sockets)"
    exit 0
fi
root="$(cd "$(dirname "$0")/.." && pwd)"
BM="${BACKMUX_TEST_BIN:-$root/backmux-test}"
BM="$(cd "$(dirname "$BM")" && pwd)/$(basename "$BM")"
tmp="$(cd "$(mktemp -d "${TMPDIR:-/tmp}/bm-webpanel.XXXXXXXX")" && pwd -P)"
export HOME="$tmp/home" XDG_STATE_HOME="$tmp/state" XDG_CONFIG_HOME="$tmp/config"
export BACKMUX_ACTOR_HOME="$HOME" BACKMUX_TEST_HELP_READER="person"
unset BACKMUX_ID BACKMUX_NAME BACKMUX_PARENT BACKMUX_STORE
blocker_pid=""
cleanup() {
    if [ "$?" -ne 0 ]; then "$BM" screenshot webhost --ruler >&2 || true; fi
    if [ -n "$blocker_pid" ]; then
        kill "$blocker_pid" >/dev/null 2>&1 || true
    fi
    "$BM" api web.control '{"action":"stop"}' >/dev/null 2>&1 || true
    local id
    for id in $("$BM" ps -q 2>/dev/null || true); do
        "$BM" kill "$id" >/dev/null 2>&1 || true
        "$BM" wait "$id" --exit --timeout 5000 >/dev/null 2>&1 || true
    done
    cd "$root"
    python3 -c 'import shutil, sys; shutil.rmtree(sys.argv[1], ignore_errors=True)' "$tmp"
}
trap cleanup EXIT

mkdir -p "$HOME/proj" "$XDG_STATE_HOME" "$XDG_CONFIG_HOME"
cd "$HOME/proj"
git init -q
git -c user.name=Test -c user.email=test@example.org commit -qm init --allow-empty
"$BM" config set wizard skipped >/dev/null
"$BM" config set chat-name tester >/dev/null

read -r PORT PORT2 < <(python3 -c '
import socket
s1 = socket.socket(); s1.bind(("127.0.0.1", 0))
s2 = socket.socket(); s2.bind(("127.0.0.1", 0))
print(s1.getsockname()[1], s2.getsockname()[1])
s1.close(); s2.close()
')

# 1. Configure via API and verify web.status exposes no secrets.
cfg_out="$("$BM" api web.control "{\"action\":\"configure\",\"mode\":\"http-only\",\"http_only_addr\":\"127.0.0.1:$PORT\",\"domains\":[\"panel.test\"]}")"
python3 - "$cfg_out" "$PORT" <<'PY'
import json, sys
d = json.loads(sys.argv[1])
assert d["status"] == "ok", d
assert d["data"]["running"] is False
assert d["data"]["config"]["mode"] == "http-only"
assert d["data"]["config"]["http_only_addr"] == f"127.0.0.1:{sys.argv[2]}"
assert d["data"]["config"]["domains"] == ["panel.test"]
PY

# 2. Launch nested compositor at 80x24, open Server panel via '≡' Menu -> Server.
"$BM" detach --name webhost --size 80 24 -- "$BM" shell --name starter /bin/sh
"$BM" wait webhost --regex '≡' --timeout 10000 >/dev/null
"$BM" screenshot webhost --ruler > "$tmp/bar80.txt"
"$BM" send webhost --mouse click,2,23 >/dev/null
"$BM" wait webhost --match 'Server' --timeout 5000 >/dev/null || {
    "$BM" screenshot webhost --ruler >&2
    exit 1
}
"$BM" screenshot webhost --ruler > "$tmp/menu80.txt"
srv_y="$(python3 - "$tmp/menu80.txt" <<'PY'
import sys
lines = open(sys.argv[1], encoding="utf-8").read().splitlines()
for idx, line in enumerate(lines):
    if "Server" in line:
        print(max(0, idx - 2))
        raise SystemExit(0)
raise SystemExit("Server menu item not found")
PY
)"
"$BM" send webhost --mouse "click,6,$srv_y" >/dev/null
"$BM" wait webhost --match 'Server — Web & ACME' --timeout 5000 >/dev/null || {
    "$BM" screenshot webhost --ruler >&2
    exit 1
}
"$BM" screenshot webhost > "$tmp/panel80.txt"
"$BM" send webhost "i"
"$BM" wait webhost --match 'Windows / WSL' --timeout 5000 >/dev/null
"$BM" screenshot webhost --image "$tmp/access80.png"
"$BM" send webhost -k Escape
"$BM" wait webhost --match 'Server — Web & ACME' --timeout 5000 >/dev/null
grep -q 'Stopped' "$tmp/panel80.txt"
grep -q 'Guided' "$tmp/panel80.txt"
grep -q 'Advanced' "$tmp/panel80.txt"

# The integrated MCP tab remains reachable beside Guided and Advanced.
"$BM" send webhost "5" >/dev/null
"$BM" wait webhost --match 'Todo HTTP' --timeout 5000 >/dev/null
"$BM" screenshot webhost > "$tmp/mcp80.txt"
grep -q 'Private: outbound only' "$tmp/mcp80.txt"
"$BM" send webhost "1" >/dev/null
"$BM" wait webhost --match 'This computer' --timeout 5000 >/dev/null

# Switch to Advanced ('2') and verify saved domain from same underlying config, then back to Guided ('1').
"$BM" send webhost "2" -k Down -k Down -k Down -k Down -k Down -k Down -k Down >/dev/null
"$BM" wait webhost --match 'Proxy mode' --timeout 5000 >/dev/null || {
    "$BM" screenshot webhost --ruler >&2
    exit 1
}
"$BM" send webhost "1" >/dev/null
"$BM" wait webhost --match 'This computer' --timeout 5000 >/dev/null || {
    "$BM" screenshot webhost --ruler >&2
    exit 1
}

# 3. Real mux keystrokes in Guided & Advanced:
# 3a. Edit last octet in place and verify port stays independent.
"$BM" send webhost -k Down -k Enter -k Left -k Delete --text 2 -k Enter
"$BM" wait webhost --match '127.0.0.2' --timeout 5000 >/dev/null
"$BM" screenshot webhost > "$tmp/fields.txt"
grep -F "Local IP" "$tmp/fields.txt" | grep -Fq "127.0.0.2"
grep -F "Local port" "$tmp/fields.txt" | grep -Fq "$PORT"

# 3b. Edit first octet only, then Esc cancel restores previous draft value.
"$BM" send webhost -k Enter -k Home -k Right -k Delete --text 3 -k End
"$BM" wait webhost --match '137.0.0.2' --timeout 5000 >/dev/null
"$BM" send webhost -k Escape
"$BM" wait webhost --match '127.0.0.2' --timeout 5000 >/dev/null

# 3c. Retry in place on invalid port (65536), then fix in place and commit.
"$BM" send webhost -k Down -k Enter --text 65536 -k Enter
"$BM" wait webhost --match 'Invalid port' --timeout 5000 >/dev/null
"$BM" send webhost -k C-u --text "$PORT2" -k Enter
"$BM" wait webhost --match "$PORT2" --timeout 5000 >/dev/null

# 3d. Bracketed paste of wildcard endpoint (0.0.0.0:PORT2) and mode switch preservation.
"$BM" send webhost -k Up -k Enter
"$BM" send webhost --paste "0.0.0.0:$PORT2"
"$BM" send webhost -k Enter
"$BM" wait webhost --match 'Local network' --timeout 5000 >/dev/null
"$BM" screenshot webhost > "$tmp/wild.txt"
grep -Fq "Wildcard 0.0.0.0:$PORT2" "$tmp/wild.txt"
"$BM" send webhost "2" >/dev/null
"$BM" wait webhost --match '0.0.0.0' --timeout 5000 >/dev/null
"$BM" send webhost "1" >/dev/null
"$BM" wait webhost --match 'Local network' --timeout 5000 >/dev/null

# 3e. Enter bracketed IPv6 ([::1]:PORT2), then set 127.0.0.1:PORT2 for reopen-and-apply while stopped.
"$BM" send webhost -k Down -k Enter --text "[::1]:$PORT2" -k Enter
"$BM" wait webhost --match '::1' --timeout 5000 >/dev/null
"$BM" send webhost -k Enter --text "127.0.0.1:$PORT2" -k Enter
"$BM" wait webhost --match 'Pending changes' --timeout 5000 >/dev/null

# Repeat the editing gestures at compact size, including bracketed paste and cancel.
compact_edits() {
    local port="$1"
    "$BM" resize webhost 64 18 >/dev/null
    "$BM" send webhost "1" -k Down -k Enter -k Home -k Right -k Delete --text 3 -k End
    "$BM" wait webhost --match '137.0.0.1' --timeout 5000 >/dev/null
    "$BM" send webhost -k Escape
    "$BM" wait webhost --match '127.0.0.1' --timeout 5000 >/dev/null
    "$BM" send webhost -k Enter --paste "0.0.0.0:$port" -k Enter
    "$BM" wait webhost --match 'Local network' --timeout 5000 >/dev/null
    "$BM" send webhost "2" >/dev/null
    "$BM" wait webhost --match '0.0.0.0' --timeout 5000 >/dev/null
    "$BM" send webhost "1" -k Down -k Enter --paste "[::1]:$port" -k Enter
    "$BM" wait webhost --match '::1' --timeout 5000 >/dev/null
    "$BM" send webhost -k Enter --paste "127.0.0.1:$port" -k Enter
    "$BM" wait webhost --match '127.0.0.1' --timeout 5000 >/dev/null
    "$BM" screenshot webhost > "$tmp/compact-fields.txt"
    grep -F 'Local port' "$tmp/compact-fields.txt" | grep -Fq "$port"
}
compact_edits "$PORT2"

# Verify compact terminal size (64x18) renders cleanly without losing pending edits.
"$BM" resize webhost 64 18 >/dev/null
"$BM" wait webhost --match 'Pending changes' --timeout 5000 >/dev/null
"$BM" screenshot webhost > "$tmp/panel64.txt"
grep -q 'Guided' "$tmp/panel64.txt"
"$BM" resize webhost 80 24 >/dev/null

# Close panel ('q'), reopen via Todo ('W'), verify pending draft survived, and Apply ('a') while stopped!
"$BM" send webhost "q" >/dev/null
"$BM" send webhost -k C-Space o >/dev/null
"$BM" wait webhost --match 'Today' --timeout 6000 >/dev/null
"$BM" send webhost "W" >/dev/null
"$BM" wait webhost --match 'Pending changes' --timeout 5000 >/dev/null
"$BM" send webhost "a" >/dev/null
"$BM" wait webhost --match 'Applied configuration' --timeout 5000 >/dev/null

# 4. Start managed backmux web ('s') on PORT2 and verify 120x40 bound-listener truth.
"$BM" send webhost "s" >/dev/null
"$BM" wait webhost --match 'Running (PID' --timeout 10000 >/dev/null || {
    "$BM" screenshot webhost --ruler >&2
    exit 1
}
"$BM" resize webhost 120 40 >/dev/null
"$BM" wait webhost --match "Listening on HTTP 127.0.0.1:$PORT2" --timeout 5000 >/dev/null || {
    "$BM" screenshot webhost --ruler >&2
    exit 1
}
"$BM" screenshot webhost > "$tmp/panel120.txt"
grep -Fq "Listening on HTTP 127.0.0.1:$PORT2" "$tmp/panel120.txt"
grep -Fq "Connect on this computer at http://127.0.0.1:$PORT2" "$tmp/panel120.txt"
"$BM" send webhost --text ']]]]]]]]]]' >/dev/null
"$BM" wait webhost --match 'operator.token' --timeout 5000 >/dev/null
"$BM" screenshot webhost > "$tmp/details120.txt"
grep -q 'operator.token' "$tmp/details120.txt"
"$BM" send webhost --text '[[[[[[[[[[' >/dev/null

# Repeat compact editing while the service is running; it retains its active endpoint.
compact_edits "$PORT2"
"$BM" send webhost "q" >/dev/null
"$BM" wait webhost --match 'Today' --timeout 6000 >/dev/null
"$BM" send webhost --mouse click,20,1 >/dev/null
"$BM" send webhost "W" >/dev/null
"$BM" wait webhost --match 'Running (PID' --timeout 5000 >/dev/null
"$BM" resize webhost 120 40 >/dev/null
"$BM" send webhost "1" >/dev/null

# 5. Occupied port while running -> Apply fails inline, reports surviving listener, and 'c' copies scrubbed diagnostic.
mkfifo "$tmp/hold.fifo"
python3 - "$tmp/hold.fifo" <<'PY' &
import os, signal, socket, sys
s = socket.socket()
s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
s.bind(("127.0.0.1", 0))
s.listen(1)
with open(sys.argv[1], "w") as f:
    f.write(str(s.getsockname()[1]) + "\n")
signal.pause()
PY
blocker_pid=$!
read -r BUSY_PORT < "$tmp/hold.fifo"

"$BM" send webhost -k Down -k Down -k Enter --text "$BUSY_PORT" -k Enter
"$BM" wait webhost --match 'Apply (restarts)' --timeout 5000 >/dev/null
"$BM" send webhost "a" >/dev/null
"$BM" wait webhost --match 'Bind failure' --timeout 8000 >/dev/null || {
    "$BM" screenshot webhost --ruler >&2
    exit 1
}
"$BM" screenshot webhost > "$tmp/fail120.txt"
for detail_line in {1..12}; do
    "$BM" send webhost ']' >/dev/null
    "$BM" wait webhost --idle 20 --timeout 5000 >/dev/null
    "$BM" screenshot webhost >> "$tmp/fail120.txt"
done
grep -Fq "Still active on http://127.0.0.1:$PORT2" "$tmp/fail120.txt"
"$BM" send webhost "c" >/dev/null
"$BM" wait webhost --match 'Copied scrubbed diagnostic' --timeout 5000 >/dev/null
kill "$blocker_pid" >/dev/null 2>&1 || true
wait "$blocker_pid" 2>/dev/null || true
blocker_pid=""

# 6. Apply valid port change ($PORT) while running -> restarts onto $PORT cleanly.
"$BM" send webhost -k Enter --text "$PORT" -k Enter
"$BM" send webhost "a" >/dev/null
"$BM" wait webhost --match "Listening on HTTP 127.0.0.1:$PORT" --timeout 10000 >/dev/null || {
    "$BM" screenshot webhost --ruler >&2
    exit 1
}

"$BM" send webhost "i"
"$BM" wait webhost --match 'HTTP-01' --timeout 5000 >/dev/null
"$BM" screenshot webhost --ruler > "$tmp/access120.txt"
grep -q 'public TCP 80' "$tmp/access120.txt"
"$BM" send webhost -k Escape
"$BM" wait webhost --match 'Server — Web & ACME' --timeout 5000 >/dev/null

# 7. Verify web.open (launch:false) derives active bound URL and never leaks operator token or exchange code.
open_out="$("$BM" api web.open '{"start":false,"launch":false}')"
tok_file="$(find "$XDG_STATE_HOME" -name operator.token | head -1)"
test -n "$tok_file"
secret="$(tr -d '\r\n' < "$tok_file")"
test -n "$secret"
python3 - "$open_out" "$PORT" "$secret" <<'PY'
import json, sys
raw, port, secret = sys.argv[1], sys.argv[2], sys.argv[3]
assert secret not in raw, "operator token leaked in web.open!"
assert "#login=" not in raw, "exchange code fragment leaked in web.open!"
d = json.loads(raw)
assert d["status"] == "ok", d
assert d["data"]["url"] == f"http://127.0.0.1:{port}", d
assert d["data"]["launched"] is False
PY

# 8. Stop sharing via 'x' inside the panel and close with 'q'.
"$BM" send webhost "x" >/dev/null
"$BM" wait webhost --match 'Stopped' --timeout 8000 >/dev/null || {
    "$BM" screenshot webhost --ruler >&2
    exit 1
}
"$BM" send webhost "q" >/dev/null

# 9. Ensure secret token never appeared in any screenshot or server.log.
for f in "$tmp/panel64.txt" "$tmp/panel80.txt" "$tmp/panel120.txt" "$tmp/fail120.txt" "$tmp/menu80.txt" "$tmp/bar80.txt"; do
    if grep -Fq "$secret" "$f"; then
        echo "FAIL: secret token leaked in $f" >&2
        exit 1
    fi
done
log_file="$(find "$XDG_STATE_HOME" -name server.log | head -1)"
if [ -n "$log_file" ] && grep -Fq "$secret" "$log_file"; then
    echo "FAIL: secret token leaked in server.log" >&2
    exit 1
fi
echo "test_web_panel: PASS"
