#!/usr/bin/env bash
# Targeted regression checks for Wave 3A CLI/status-bar polish:
# - BM-13: `kill` on an exited record prints one stderr line pointing to `backmux help delete`
# - BM-14: `purge all` reports exited ACP services retained for pending/malformed queued messages (and --quiet suppresses)
# - BM-8: status bar labels saved disk bytes separately from live capture (Off / Cap Screen / Cap Full)
set -euo pipefail

ROOT="$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)"
BM="${BACKMUX_TEST_BIN:-$ROOT/backmux-test}"
[ -x "$BM" ] || { echo "test_wave3a_polish: $BM not found" >&2; exit 1; }

TEST_ROOT="$(mktemp -d "${TMPDIR:-/tmp}/backmux-wave3a-polish.XXXXXX")"
mkdir -p "$TEST_ROOT/home" "$TEST_ROOT/run" "$TEST_ROOT/sys"
export HOME="$TEST_ROOT/home"
export XDG_STATE_HOME="$TEST_ROOT/home/.local/state"
export XDG_CONFIG_HOME="$TEST_ROOT/home/.config"
export XDG_RUNTIME_DIR="$TEST_ROOT/run"
export BACKMUX_TEST_SYSTEM_STATE_DIR="$TEST_ROOT/sys"
export SHELL=/bin/sh

cleanup() {
  "$BM" purge all >/dev/null 2>&1 || true
  rm -rf "$TEST_ROOT"
}
trap cleanup EXIT

fail() {
  echo "test_wave3a_polish: FAIL: $*" >&2
  exit 1
}

# BM-13: killing an exited record emits exactly one error line pointing to help delete.
"$BM" run -di --name bm13-exited /bin/sh -c 'exit 0' >/dev/null
"$BM" wait bm13-exited >/dev/null
set +e
kill_err="$("$BM" kill bm13-exited 2>&1 >/dev/null)"
kill_rc=$?
set -e
[ "$kill_rc" -ne 0 ] || fail "BM-13: kill on exited record succeeded"
line_count=$(printf '%s\n' "$kill_err" | wc -l | tr -d ' ')
[ "$line_count" -eq 1 ] || fail "BM-13: expected 1 stderr line, got $line_count: $kill_err"
printf '%s\n' "$kill_err" | grep -q 'backmux help delete' || fail "BM-13: missing help delete pointer: $kill_err"

# BM-14: purge all retains exited ACP broker with malformed/pending queue and reports it.
STORE="$XDG_STATE_HOME/backmux"
FAKE_ID="$("$BM" run -di --name bm14-acp /bin/sh -c 'exit 0')"
"$BM" wait "$FAKE_ID" >/dev/null
python3 - "$STORE/$FAKE_ID.json" <<'PY'
import json, sys
p = sys.argv[1]
d = json.load(open(p))
d["acp_broker"] = True
json.dump(d, open(p, "w"))
PY
printf '{not-valid-json\n' >"$STORE/$FAKE_ID.acp.queue"
purge_out="$("$BM" purge all 2>&1)"
printf '%s\n' "$purge_out" | grep -q 'with pending or malformed queued messages' || \
  fail "BM-14: purge all did not report retained ACP queue: $purge_out"
[ -f "$STORE/$FAKE_ID.json" ] && [ -f "$STORE/$FAKE_ID.acp.queue" ] || \
  fail "BM-14: purge all deleted queued ACP record"
purge_quiet="$("$BM" purge all --quiet 2>&1)"
[ -z "$purge_quiet" ] || fail "BM-14: purge all --quiet emitted output: $purge_quiet"
rm -f "$STORE/$FAKE_ID.json" "$STORE/$FAKE_ID.acp.queue"

# BM-8: bar distinguishes Saved storage from active Cap Screen / Cap Full.
"$BM" config set wizard skipped >/dev/null
"$BM" detach --name bm8-pane --size 120 30 -- "$BM" shell /bin/sh >/dev/null
"$BM" wait bm8-pane --match 'Records' --timeout 8000 >/dev/null || { "$BM" screenshot bm8-pane >&2; fail "BM-8: workspace did not start"; }
"$BM" send bm8-pane --text "seq 1 400" -k Enter >/dev/null
"$BM" wait bm8-pane --regex 'Saved [1-9][0-9]*[KMG]' --timeout 8000 >/dev/null || { "$BM" screenshot bm8-pane >&2; fail "BM-8: Saved storage label missing"; }
if "$BM" screenshot bm8-pane | tail -1 | grep -q 'REC '; then
  fail "BM-8: status bar still uses ambiguous REC label"
fi
"$BM" send bm8-pane -k C-Space R >/dev/null
"$BM" wait bm8-pane --match 'Cap Screen' --timeout 5000 >/dev/null || { "$BM" screenshot bm8-pane >&2; fail "BM-8: Cap Screen badge missing"; }
"$BM" send bm8-pane -k C-Space R >/dev/null
"$BM" wait bm8-pane --match 'Cap Full' --timeout 5000 >/dev/null || { "$BM" screenshot bm8-pane >&2; fail "BM-8: Cap Full badge missing"; }
"$BM" send bm8-pane -k C-Space R >/dev/null
"$BM" wait bm8-pane --regex 'Saved [1-9][0-9]*[KMG]' --timeout 5000 >/dev/null || { "$BM" screenshot bm8-pane >&2; fail "BM-8: Saved label lost after cycling Off"; }
if "$BM" screenshot bm8-pane | tail -1 | grep -q 'Cap '; then
  fail "BM-8: Cap badge remained after cycling Off"
fi
"$BM" send bm8-pane -k C-Space x >/dev/null
"$BM" wait bm8-pane --exit --timeout 8000 >/dev/null

echo "test_wave3a_polish: PASS"
