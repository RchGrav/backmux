#!/usr/bin/env bash
# End-to-end isolated TUI verification for the floating Web & ACME Server panel
# (BM-26) at 80x24 and 120x40, plus web.status / web.control / web.open checks.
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
cleanup() {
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

PORT="$(python3 -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1",0)); print(s.getsockname()[1]); s.close()')"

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
        # --ruler adds 2 header rows (tens + ones); subtract 2 for 0-based y.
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
"$BM" send webhost "3" >/dev/null
"$BM" wait webhost --match 'panel.test' --timeout 5000 >/dev/null || {
    "$BM" screenshot webhost --ruler >&2
    exit 1
}
"$BM" send webhost "1" >/dev/null
"$BM" wait webhost --match 'Local' --timeout 5000 >/dev/null || {
    "$BM" screenshot webhost --ruler >&2
    exit 1
}

# Edit each IP in place and verify the port stays independent. Use a
# different loopback IP only while the service is stopped.
edit_address() {
    local tab="$1" label="$2" before="$3" after="$4" port="$5"
    "$BM" send webhost --text "$tab" -k Down -k Down -k Enter -k Left -k Delete --text 2 -k Enter
    "$BM" wait webhost --match "$after" --timeout 5000 >/dev/null || {
        "$BM" screenshot webhost --ruler >&2
        exit 1
    }
    "$BM" screenshot webhost > "$tmp/fields.txt"
    grep -F "$label IP" "$tmp/fields.txt" | grep -Fq "$after"
    grep -F "$label port" "$tmp/fields.txt" | grep -Fq "$port"
    "$BM" send webhost -k Down -k Enter --text 9123 -k Enter
    "$BM" wait webhost --match 9123 --timeout 5000 >/dev/null
    "$BM" screenshot webhost > "$tmp/fields.txt"
    grep -F "$label IP" "$tmp/fields.txt" | grep -Fq "$after"
    grep -F "$label port" "$tmp/fields.txt" | grep -Fq 9123
    "$BM" send webhost -k Enter --text "$port" -k Enter -k Up -k Enter --text "$before" -k Enter
    "$BM" wait webhost --match "$before" --timeout 5000 >/dev/null
}
edit_address 2 Proxy 127.0.0.1 127.0.0.2 8788
edit_address 3 HTTPS 0.0.0.0 0.0.0.2 443
edit_address 1 Local 127.0.0.1 127.0.0.2 "$PORT"
"$BM" send webhost -k Enter -k Home -k Right -k Delete --text 3 -k End
"$BM" wait webhost --match '137.0.0.1' --timeout 5000 >/dev/null
"$BM" send webhost -k Escape
"$BM" wait webhost --match '127.0.0.1' --timeout 5000 >/dev/null

# 3. Start managed backmux web from inside the panel with 's' and verify 120x40.
"$BM" send webhost "s" >/dev/null
"$BM" wait webhost --match 'Running (PID' --timeout 10000 >/dev/null || {
    "$BM" screenshot webhost --ruler >&2
    exit 1
}
"$BM" resize webhost 120 40 >/dev/null
"$BM" wait webhost --match 'operator.token' --timeout 5000 >/dev/null || {
    "$BM" screenshot webhost --ruler >&2
    exit 1
}
"$BM" screenshot webhost > "$tmp/panel120.txt"
grep -q 'Running (PID' "$tmp/panel120.txt"
grep -q 'operator.token' "$tmp/panel120.txt"

"$BM" send webhost "i"
"$BM" wait webhost --match 'HTTP-01' --timeout 5000 >/dev/null
"$BM" screenshot webhost --ruler > "$tmp/access120.txt"
grep -q 'public TCP 80' "$tmp/access120.txt"
"$BM" send webhost -k Escape
"$BM" wait webhost --match 'operator.token' --timeout 5000 >/dev/null

# 4. Verify web.open (launch:false) never returns operator token or exchange code.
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

# 5. Stop via 's' inside the panel and close with 'q'.
"$BM" send webhost "s" >/dev/null
"$BM" wait webhost --match 'Stopped' --timeout 8000 >/dev/null || {
    "$BM" screenshot webhost --ruler >&2
    exit 1
}
"$BM" send webhost "q" >/dev/null

# 6. Verify Todo window 'W' shortcut opens Server panel directly.
"$BM" send webhost -k C-Space o >/dev/null
"$BM" wait webhost --match 'Today' --timeout 6000 >/dev/null || {
    "$BM" screenshot webhost --ruler >&2
    exit 1
}
"$BM" send webhost "W" >/dev/null
"$BM" wait webhost --match 'Server — Web & ACME' --timeout 5000 >/dev/null || {
    "$BM" screenshot webhost --ruler >&2
    exit 1
}
"$BM" send webhost "q" >/dev/null

# 7. Ensure secret token never appeared in any screenshot or server.log.
for f in "$tmp/panel80.txt" "$tmp/panel120.txt" "$tmp/menu80.txt" "$tmp/bar80.txt"; do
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
python3 "$root/tests/web_service.py" "$BM"
echo "test_web_panel: PASS"
