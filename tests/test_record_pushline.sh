#!/usr/bin/env bash
# Integration test for primary-screen spatial scrollback recording
# (src/console/record_pushline.c): a program that uses primary-screen cursor
# positioning and DECSTBM(1, scroll_rows) with a bottom-pinned footer pushes
# evicted top rows into Backmux pane scrollback (Shift-PgUp / Home / End).
set -euo pipefail

ROOT="$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)"
BM="${BACKMUX_TEST_BIN:-$ROOT/backmux-test}"
if [ ! -x "$BM" ]; then
  echo "test_record_pushline: $BM not found; run 'make backmux-test' first" >&2
  exit 1
fi
BM="$(CDPATH= cd -- "$(dirname -- "$BM")" && pwd)/$(basename -- "$BM")"

TMP="$(mktemp -d "${TMPDIR:-/tmp}/backmux-pushline-test.XXXXXX")"
export HOME="$TMP"
export XDG_STATE_HOME="$TMP/.local/state"
export XDG_CONFIG_HOME="$TMP/.config"
unset BACKMUX_ID BACKMUX_NAME

cleanup() {
  "$BM" end sb-push >/dev/null 2>&1 || true
  "$BM" purge all >/dev/null 2>&1 || true
  rm -rf "$TMP"
}
trap cleanup EXIT

fail() {
  echo "test_record_pushline: FAIL: $*" >&2
  exit 1
}

"$BM" config set wizard skipped >/dev/null || fail "config wizard failed"
"$BM" config set chat-name tester >/dev/null || fail "config chat-name failed"

# Minimal primary-screen TUI with a bottom-pinned footer and DECSTBM(1, 18) scroll region.
cat >"$TMP/tui.py" <<'PY'
import sys, time
out = sys.stdout
out.write("\x1b[2J\x1b[H")
# Draw bottom-pinned footer on rows 19..22 (inside 80x22 mux pane).
out.write("\x1b[19;1H" + ("─" * 60))
out.write("\x1b[20;1H> pinned-footer")
out.write("\x1b[21;1H" + ("─" * 60))
out.write("\x1b[22;1HPUSHLINE_TUI_READY")
# Print 40 lines through DECSTBM(1, 18) so rows 1..22 scroll into pushline.
out.write("\x1b[0m\x1b[1;18r")
for i in range(1, 41):
    if i <= 18:
        out.write(f"\x1b[{i};1Hpushline-row-{i:03d}")
    else:
        out.write(f"\x1b[18;1H\r\npushline-row-{i:03d}")
out.write("\x1b[r\x1b[20;16H")
out.flush()
time.sleep(30)
PY

"$BM" detach --name sb-push --size 80 24 -- "$BM" shell -- python3 "$TMP/tui.py" >/dev/null \
  || fail "detach sb-push failed"
"$BM" wait sb-push --match 'PUSHLINE_TUI_READY' --timeout 5000 >/dev/null \
  || fail "TUI did not start: $("$BM" peek sb-push)"
"$BM" wait sb-push --match 'pushline-row-040' --timeout 5000 >/dev/null \
  || fail "TUI did not print row 40: $("$BM" peek sb-push)"
"$BM" wait sb-push --idle 400 --timeout 3000 >/dev/null || true

# Enter Backmux pane scrollback and jump to Home: evicted top rows must appear.
"$BM" send sb-push -k S-PageUp -k Home || fail "send S-PageUp Home failed"
"$BM" wait sb-push --idle 400 --timeout 3000 >/dev/null || true
screen="$("$BM" peek sb-push)"
grep -q 'pushline-row-001' <<<"$screen" \
  || fail "scrollback Home missing pushline-row-001:\n$screen"
grep -q 'pushline-row-010' <<<"$screen" \
  || fail "scrollback Home missing pushline-row-010:\n$screen"

# End returns to the live pane.
"$BM" send sb-push -k End || fail "send End failed"
"$BM" wait sb-push --match 'PUSHLINE_TUI_READY' --timeout 5000 >/dev/null \
  || fail "End did not return to live pane: $("$BM" peek sb-push)"

echo "test_record_pushline: PASS"
