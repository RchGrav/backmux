#!/usr/bin/env bash
# Integration test for inline viewport shrink/reposition polish in
# `backmux interface` at both 80x24 and 120x30 terminal sizes.
set -euo pipefail
. "$(dirname "$0")/as_test_user.sh"

if [ "${BACKMUX_CONSOLE_TRANSPORT:-}" = fifo ]; then
  echo "test_interface_polish: SKIP (ACP broker requires Unix sockets; BACKMUX_CONSOLE_TRANSPORT=fifo)"
  exit 0
fi

ROOT="$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)"
BM="${BACKMUX_TEST_BIN:-$ROOT/backmux-test}"

if [ ! -x "$BM" ]; then
  echo "test_interface_polish: $BM not found; run 'make backmux-test' first" >&2
  exit 1
fi
BM="$(CDPATH= cd -- "$(dirname -- "$BM")" && pwd)/$(basename -- "$BM")"
FAKE="$ROOT/tests/fake_acp_agent.py"

TMP="$(mktemp -d "${TMPDIR:-/tmp}/backmux-polish-test.XXXXXX")"
export HOME="$TMP"
export XDG_STATE_HOME="$TMP/.local/state"
export XDG_CONFIG_HOME="$TMP/.config"
printf '{"version":"test","agents":[]}\n' >"$TMP/registry.json"
export BACKMUX_ACP_REGISTRY_FILE="$TMP/registry.json"
unset BACKMUX_ID BACKMUX_NAME

cleanup() {
  local id
  for id in $("$BM" list 2>/dev/null | awk '$3 == "Service" { print $1 }'); do
    "$BM" end "$id" >/dev/null 2>&1 || true
  done
  "$BM" purge all >/dev/null 2>&1 || true
  rm -rf "$TMP"
}
trap cleanup EXIT

fail() {
  echo "test_interface_polish: FAIL: $*" >&2
  exit 1
}

expect() {
  "$BM" wait "$1" --match "$2" --timeout 8000 >/dev/null \
    || fail "$1 never showed '$2': $("$BM" screenshot "$1")"
}

# Verify that the status line sits on the very last row (H) with zero trailing
# blank rows below it, the lower rule is on row H-1, the upper rule is on row
# H-3, and none of the forbidden ghost patterns appear anywhere on screen.
assert_clean_bottom() {
  local pane="$1" rows="$2" status_re="$3" context="$4"
  shift 4
  local screen
  screen="$("$BM" screenshot "$pane")"
  python3 - "$rows" "$status_re" "$context" "$screen" "$@" <<'PY'
import re, sys

rows = int(sys.argv[1])
status_re = sys.argv[2]
context = sys.argv[3]
screen = sys.argv[4]
forbidden = sys.argv[5:]

lines = screen.splitlines()
if len(lines) != rows:
    sys.stderr.write(f"test_interface_polish: FAIL ({context}): expected {rows} rows, got {len(lines)}\n{screen}\n")
    sys.exit(1)

bottom = lines[-1]
lower_rule = lines[-2]
upper_rule = lines[-4]

if not re.search(status_re, bottom):
    sys.stderr.write(
        f"test_interface_polish: FAIL ({context}): bottom row {rows} did not match {status_re!r}: "
        f"got {bottom!r}\n{screen}\n"
    )
    sys.exit(1)

if not lower_rule.startswith("────"):
    sys.stderr.write(
        f"test_interface_polish: FAIL ({context}): row {rows-1} is not lower rule: {lower_rule!r}\n{screen}\n"
    )
    sys.exit(1)

if not upper_rule.startswith("────"):
    sys.stderr.write(
        f"test_interface_polish: FAIL ({context}): row {rows-3} is not upper rule: {upper_rule!r}\n{screen}\n"
    )
    sys.exit(1)

rule_count = sum(1 for l in lines if l.startswith("────"))
if rule_count != 2:
    sys.stderr.write(
        f"test_interface_polish: FAIL ({context}): expected 2 input rules, found {rule_count}\n{screen}\n"
    )
    sys.exit(1)

for pat in forbidden:
    if re.search(pat, screen):
        sys.stderr.write(
            f"test_interface_polish: FAIL ({context}): ghost pattern {pat!r} remained on screen\n{screen}\n"
        )
        sys.exit(1)
PY
}

assert_primary_screen() {
  local pane="$1" context="$2"
  local meta
  meta="$("$BM" screenshot "$pane" --json)"
  grep -Eq '"alt_screen":[[:space:]]*false' <<<"$meta" \
    || fail "($context) interface entered alternate screen: $meta"
}

run_size_suite() {
  local name="$1" cols="$2" rows="$3"
  local tag="${cols}x${rows}"

  "$BM" detach --name "$name" --size "$cols" "$rows" -- "$BM" interface >/dev/null \
    || fail "detach $name ($tag) failed"
  expect "$name" 'idle · no agent'

  # Start fake ACP agent and run an edit turn so the diff panel has content and
  # the transcript fills the screen to the bottom.
  "$BM" send "$name" "/agent fake -- python3 $FAKE" --enter || fail "send /agent ($tag) failed"
  expect "$name" 'idle · controller'
  "$BM" send "$name" 'edit' --enter || fail "send edit ($tag) failed"
  expect "$name" 'Edited two files.'
  "$BM" send "$name" '/help' --enter || fail "send /help ($tag) failed"
  expect "$name" 'Leave the interface'
  "$BM" wait "$name" --idle 300 --timeout 5000 >/dev/null || true
  assert_clean_bottom "$name" "$rows" '^idle · controller' "$tag baseline"
  assert_primary_screen "$name" "$tag baseline"

  # 1. Open and close `/` command menu (`/` then `Esc`).
  "$BM" send "$name" --text '/' || fail "send / ($tag) failed"
  expect "$name" 'fake commands'
  "$BM" send "$name" -k Escape || fail "send Esc to / menu ($tag) failed"
  "$BM" wait "$name" --idle 300 --timeout 5000 >/dev/null || true
  assert_clean_bottom "$name" "$rows" '^idle · controller' "$tag after / menu Esc" \
    'fake commands' 'Tab complete'
  "$BM" send "$name" -k C-u || fail "send C-u ($tag) failed"
  "$BM" wait "$name" --idle 250 --timeout 5000 >/dev/null || true

  # 2. Open and close diff panel (`Ctrl-G` then `Esc`).
  "$BM" send "$name" -k C-g || fail "send C-g ($tag) failed"
  expect "$name" 'Diff · 2 files'
  "$BM" send "$name" -k Escape || fail "send Esc to diff panel ($tag) failed"
  "$BM" wait "$name" --idle 300 --timeout 5000 >/dev/null || true
  assert_clean_bottom "$name" "$rows" '^idle · controller' "$tag after diff Esc" \
    'Diff · ' '@@ -1,13'

  # 3. Open and close wizard (`/wizard` then `Esc`).
  "$BM" send "$name" '/wizard' --enter || fail "send /wizard ($tag) failed"
  expect "$name" 'Set up Backmux · Step 1 of '
  "$BM" send "$name" -k Escape || fail "send Esc to wizard ($tag) failed"
  "$BM" wait "$name" --idle 300 --timeout 5000 >/dev/null || true
  assert_clean_bottom "$name" "$rows" '^idle · controller' "$tag after wizard Esc" \
    'Set up Backmux · ' 'Agent harnesses' 'Enter Continue'

  # 4. Multi-line input grow then shrink (`Ctrl-J` x2 then `Esc Esc`).
  "$BM" send "$name" --text 'lineA' -k C-j --text 'lineB' -k C-j --text 'lineC' \
    || fail "send multiline ($tag) failed"
  expect "$name" 'lineC'
  "$BM" send "$name" -k Escape || fail "send Esc 1 ($tag) failed"
  sleep 0.1
  "$BM" send "$name" -k Escape || fail "send Esc 2 ($tag) failed"
  "$BM" wait "$name" --idle 300 --timeout 5000 >/dev/null || true
  assert_clean_bottom "$name" "$rows" '^idle · controller' "$tag after multiline clear" \
    'lineB' 'lineC'

  assert_primary_screen "$name" "$tag end"

  "$BM" send "$name" '/exit' --enter || fail "send /exit ($tag) failed"
  "$BM" wait "$name" --exit --timeout 5000 >/dev/null || fail "$name did not exit"

  # End the fake broker before the next size starts a clean session.
  local id
  for id in $("$BM" list 2>/dev/null | awk '$3 == "Service" { print $1 }'); do
    "$BM" end "$id" >/dev/null 2>&1 || true
  done
}

"$BM" config set wizard skipped >/dev/null || fail "config set wizard failed"

run_size_suite ui-polish-80x24 80 24
run_size_suite ui-polish-120x30 120 30

echo "test_interface_polish: PASS"
