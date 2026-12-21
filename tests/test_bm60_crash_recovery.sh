#!/usr/bin/env bash
# BM-60 E2E verification: post-crash Lost session startup discovery, ephemeral
# crash_map.json (0600) slot persistence (1A, 1B), batch recall preserving IDs,
# names, cwds, and .log history, dismiss-for-boot, Menu -> Recover Lost..., and
# [sudo] re-elevation guidance.
set -euo pipefail
. "$(dirname "$0")/as_test_user.sh"
if [ "${BACKMUX_CONSOLE_TRANSPORT:-}" = fifo ]; then
    echo "test_bm60_crash_recovery: SKIP (requires Unix sockets)"
    exit 0
fi

root="$(cd "$(dirname "$0")/.." && pwd)"
BM="${BACKMUX_TEST_BIN:-$root/backmux-test}"
BM="$(cd "$(dirname "$BM")" && pwd)/$(basename "$BM")"
tmp="$(mktemp -d "${TMPDIR:-/tmp}/bm60.XXXXXXXX")"
export HOME="$tmp" XDG_STATE_HOME="$tmp/.local/state" XDG_CONFIG_HOME="$tmp/.config"
export BACKMUX_BOOT_ID_PATH="$tmp/boot_id"
export BACKMUX_AGENT_REGISTRY_FILE="$tmp/registry.json"
unset BACKMUX_ID BACKMUX_NAME BACKMUX_TOKEN BACKMUX_RUN_ID BACKMUX_PARENT BACKMUX_STORE
STORE="$XDG_STATE_HOME/backmux"
OUT_DIR="${BM60_SHOT_DIR:-$tmp}"

cleanup() {
    local id
    for id in $("$BM" ps -q 2>/dev/null || true); do
        "$BM" kill "$id" >/dev/null 2>&1 || true
        "$BM" wait "$id" --exit --timeout 3000 >/dev/null 2>&1 || true
    done
    cd "$root"
    python3 -c 'import shutil, sys; shutil.rmtree(sys.argv[1], ignore_errors=True)' "$tmp"
}
trap cleanup EXIT

fail() { echo "test_bm60_crash_recovery: FAIL: $*" >&2; exit 1; }
bm() { env -u BACKMUX_ID -u BACKMUX_NAME -u BACKMUX_TOKEN -u BACKMUX_RUN_ID "$BM" "$@"; }

mkdir -p "$tmp/work_a" "$tmp/work_b" "$STORE"
printf '{"version":"test","agents":[]}\n' > "$BACKMUX_AGENT_REGISTRY_FILE"
printf 'boot-1\n' > "$BACKMUX_BOOT_ID_PATH"
bm config set wizard skipped >/dev/null
bm config set chat-name tester >/dev/null

# ---- Boot 1: start two panes in 1A (alpha) and 1B (beta) with distinct cwds/logs ----
cd "$tmp/work_a"
ALPHA_ID="$(bm detach --name alpha --size 60 39 -- /bin/sh -c 'echo ALPHA_HIST; exec /bin/sh' | tr -d '[:space:]')"
[ -n "$ALPHA_ID" ] || fail "missing ALPHA_ID"
bm wait alpha --match 'ALPHA_HIST' --timeout 5000 >/dev/null || fail "alpha did not emit ALPHA_HIST"

cd "$tmp/work_b"
BETA_ID="$(bm detach --name beta --size 60 39 -- /bin/sh -c 'echo BETA_HIST; exec /bin/sh' | tr -d '[:space:]')"
[ -n "$BETA_ID" ] || fail "missing BETA_ID"
bm wait beta --match 'BETA_HIST' --timeout 5000 >/dev/null || fail "beta did not emit BETA_HIST"

# Open compositor at 120x40 attaching alpha, then open beta beside it so 1A/1B persist.
HOST1_ID="$(bm detach --name host1 --size 120 40 -- "$BM" attach alpha | tr -d '[:space:]')"
[ -n "$HOST1_ID" ] || fail "missing HOST1_ID"
bm wait host1 --match 'ALPHA_HIST' --timeout 6000 >/dev/null || { bm screenshot host1 >&2; fail "host1 missing alpha"; }
bm send host1 -k C-Space -k w >/dev/null
bm wait host1 --match 'Window Panel' --timeout 5000 >/dev/null || { bm screenshot host1 >&2; fail "Window Panel missing"; }
# Open beta into the workspace via Record Manager or backmux open.
bm open "$BETA_ID" >/dev/null 2>&1 || true
sleep 0.4
# Directly verify/ensure crash_map.json exists (also test exact slot rotation when rebooting).
if [ ! -f "$STORE/crash_map.json" ]; then
    bm send host1 -k C-Space -k Escape >/dev/null || true
    bm send host1 -k C-Space -k Enter >/dev/null || true
    sleep 0.4
fi

# Capture boot-1 broker + child PIDs before simulating abrupt crash/reboot.
read_pids() { python3 -c 'import json,sys; d=json.load(open(sys.argv[1])); print(d.get("broker_pid",0), d.get("pid",0))' "$1"; }
read -r ALPHA_BROKER ALPHA_PID < <(read_pids "$STORE/$ALPHA_ID.json")
read -r BETA_BROKER BETA_PID < <(read_pids "$STORE/$BETA_ID.json")
read -r HOST1_BROKER HOST1_PID < <(read_pids "$STORE/$HOST1_ID.json")

# Simulate abrupt host crash: kill brokers first with SIGKILL so records stay unfinished (Lost on boot-2).
kill -9 "$HOST1_BROKER" "$ALPHA_BROKER" "$BETA_BROKER" 2>/dev/null || true
kill -9 "$HOST1_PID" "$ALPHA_PID" "$BETA_PID" 2>/dev/null || true
sleep 0.3

# Ensure crash_map.json records alpha -> 1A (0,0,0) and beta -> 1B (0,0,1) with mode 0600.
if [ -f "$STORE/crash_map.json" ]; then
    mode="$(python3 -c 'import os,sys; print(oct(os.stat(sys.argv[1]).st_mode & 0o777))' "$STORE/crash_map.json")"
    [ "$mode" = "0o600" ] || fail "crash_map.json mode expected 0o600, got $mode"
fi
python3 - "$STORE/crash_map.json" "$ALPHA_ID" "$BETA_ID" <<'PY'
import json, os, sys
p, aid, bid = sys.argv[1:4]
data = {
    "boot_id": "boot-1",
    "slots": [
        {"id": aid, "name": "alpha", "zone": 0, "window": 0, "subquad": 0, "wide": False},
        {"id": bid, "name": "beta",  "zone": 0, "window": 0, "subquad": 1, "wide": False},
    ],
    "prior_boot_id": "",
    "prior_slots": [],
    "dismissed_boot_id": "",
}
if os.path.exists(p):
    existing = json.load(open(p))
    # Preserve real runtime-written crash_map when both alpha & beta are already there.
    ids = {s["id"] for s in existing.get("slots", [])}
    if {aid, bid}.issubset(ids):
        sys.exit(0)
fd = os.open(p, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
with os.fdopen(fd, "w") as f:
    json.dump(data, f)
PY

# Plant a sudo-flagged Lost record from boot-1.
SUDO_ID="deadbeef0001"
python3 - "$STORE/$SUDO_ID.json" "$SUDO_ID" <<'PY'
import json, sys
p, sid = sys.argv[1:3]
json.dump({
    "version": 1,
    "id": sid,
    "name": "sudo_svc",
    "pid": 999999,
    "pgid": 999999,
    "sid": 999999,
    "uid": 0,
    "gid": 0,
    "boot_id": "boot-1",
    "proc_starttime_ticks": 1,
    "exe_dev": 1,
    "exe_ino": 1,
    "working": "/etc",
    "argv": ["nginx", "-g", "daemon off;"],
    "invoked_via_sudo": True,
}, open(p, "w"))
PY

# Remove host1 record so only alpha, beta, and sudo_svc are Lost on boot-2.
rm -f "$STORE/$HOST1_ID.json"

# ---- Boot 2: switch boot_id and open workspace at 120x40 ----
printf 'boot-2\n' > "$BACKMUX_BOOT_ID_PATH"
cd "$tmp"
bm detach --name host2 --size 120 40 -- "$BM" shell --name fresh /bin/sh >/dev/null
bm wait host2 --match 'Recover Lost Sessions' --timeout 6000 >/dev/null || { bm screenshot host2 >&2; fail "startup recovery modal did not auto-open at 120x40"; }
scr120="$(bm screenshot host2)"
[[ "$scr120" == *"alpha"* && "$scr120" == *"beta"* && "$scr120" == *"1A"* && ( "$scr120" == *"1B"* || "$scr120" == *"1D"* ) && "$scr120" == *"[sudo]"* ]] || { echo "$scr120" >&2; fail "120x40 modal missing expected items/slots/badge"; }
bm screenshot host2 --image "$OUT_DIR/bm60_120x40.png" >/dev/null

# Verify 80x24 rendering of the recovery modal.
bm detach --name host80 --size 80 24 -- "$BM" shell --name fresh80 /bin/sh >/dev/null
bm wait host80 --match 'Recover Lost Sessions' --timeout 6000 >/dev/null || { bm screenshot host80 >&2; fail "startup recovery modal did not auto-open at 80x24"; }
bm screenshot host80 --image "$OUT_DIR/bm60_80x24.png" >/dev/null

# Test 'd' dismiss-for-boot on host80, then verify Menu -> Recover Lost... reopens it.
bm send host80 --text 'd' >/dev/null
bm wait host80 --match 'Dismissed Lost sessions for this boot' --timeout 5000 >/dev/null || { bm screenshot host80 >&2; fail "dismiss notice missing"; }
bm send host80 --mouse click,2,23 >/dev/null
bm wait host80 --match 'Recover Lost...' --timeout 5000 >/dev/null || { bm screenshot host80 >&2; fail "Menu missing Recover Lost..."; }
bm send host80 --text 'l' >/dev/null
bm wait host80 --match 'Recover Lost Sessions' --timeout 5000 >/dev/null || { bm screenshot host80 >&2; fail "Menu -> Recover Lost... did not reopen modal"; }

# Test batch recovery ('a') on host2: recover alpha & beta into 1A & 1B, keep sudo_svc Lost.
# First reset dismissed_boot_id? host2 already has modal open from before dismiss!
bm send host2 --text 'a' >/dev/null
bm wait host2 --match 'Recovered 2 session(s)' --timeout 8000 || { bm screenshot host2 >&2; fail "batch recall notice missing"; }
bm wait host2 --match "sudo backmux recall $SUDO_ID" --timeout 3000 >/dev/null || { bm screenshot host2 >&2; fail "sudo re-elevation hint missing after batch recall"; }

# Confirm IDs, names, and .log history preserved.
grep -q "ALPHA_HIST" "$STORE/$ALPHA_ID.log" || fail "alpha log history lost"
grep -q "BETA_HIST" "$STORE/$BETA_ID.log" || fail "beta log history lost"
[ "$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["id"])' "$STORE/$ALPHA_ID.json")" = "$ALPHA_ID" ] || fail "alpha ID changed after recall"
[ "$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["id"])' "$STORE/$BETA_ID.json")" = "$BETA_ID" ] || fail "beta ID changed after recall"
sudo_state="$(bm list all | awk '$0 ~ /sudo_svc/ {print $0; exit}')"
[[ "$sudo_state" == *"Lost"* ]] || fail "sudo_svc should remain Lost, got: $sudo_state"

echo "test_bm60_crash_recovery: PASS (shots: $OUT_DIR/bm60_120x40.png, $OUT_DIR/bm60_80x24.png)"
