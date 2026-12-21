#!/usr/bin/env bash
# Integration test for operator context features:
# 1. `BACKMUX_ROLE` is stripped from child processes launched by Backmux.
# 2. `backmux open` (with BACKMUX_PANE/BACKMUX_ID unset) opens a command in a
#    visible pane, honors --cwd/--name, refuses invalid flags/inapplicable --cwd,
#    handles short-lived programs cleanly, fails cleanly when no terminal runs,
#    and reopens an ended record in a visible pane.
# 3. Role-aware `backmux help` with BACKMUX_ROLE=operator returns the operator
#    overview (with agent identity header) and real pane/command help while
#    keeping worker help unchanged.
set -euo pipefail
. "$(dirname "$0")/as_test_user.sh"

if [ "${BACKMUX_CONSOLE_TRANSPORT:-}" = fifo ]; then
  echo "test_operator_context: SKIP (ACP broker requires Unix sockets; BACKMUX_CONSOLE_TRANSPORT=fifo)"
  exit 0
fi

ROOT="$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)"
BM="${BACKMUX_TEST_BIN:-$ROOT/backmux-test}"

if [ ! -x "$BM" ]; then
  echo "test_operator_context: $BM not found; run 'make backmux-test' first" >&2
  exit 1
fi
BM="$(CDPATH= cd -- "$(dirname -- "$BM")" && pwd)/$(basename -- "$BM")"

TMP="$(mktemp -d "${TMPDIR:-/tmp}/backmux-operator-ctx.XXXXXX")"
export HOME="$TMP"
export XDG_STATE_HOME="$TMP/.local/state"
export XDG_CONFIG_HOME="$TMP/.config"
printf '{"version":"test","agents":[]}\n' >"$TMP/registry.json"
export BACKMUX_AGENT_REGISTRY_FILE="$TMP/registry.json"
unset BACKMUX_ID BACKMUX_NAME BACKMUX_PANE BACKMUX_ROLE

cleanup() {
  local id
  for id in $("$BM" list 2>/dev/null | awk '$3 == "Service" { print $1 }'); do
    "$BM" end "$id" >/dev/null 2>&1 || true
    "$BM" wait "$id" --exit --timeout 5000 >/dev/null 2>&1 || true
  done
  "$BM" purge all >/dev/null 2>&1 || true
  rm -rf "$TMP"
}
trap cleanup EXIT

fail() {
  echo "test_operator_context: FAIL: $*" >&2
  exit 1
}

expect() {
  "$BM" wait "$1" --match "$2" --timeout 8000 >/dev/null || fail "$1 never showed '$2': $("$BM" screenshot "$1")"
}

wait_file_lines() {
  python3 "$ROOT/tests/wait_file.py" "$1" --lines "$2" --timeout "${3:-8}" ||
    fail "timed out waiting for $2 lines in $1"
}

"$BM" config set wizard skipped >/dev/null || fail "config set wizard failed"
"$BM" config set chat-name tester >/dev/null || fail "config set chat-name failed"

# 1. Child processes launched by Backmux never inherit BACKMUX_ROLE.
BACKMUX_ROLE=operator "$BM" -dt --name stripped -- /bin/sh -c 'printf "ROLE=[%s]\n" "${BACKMUX_ROLE:-}"; exec cat' >/dev/null ||
  fail "failed to launch stripped child"
expect stripped 'ROLE=[]'
"$BM" end stripped >/dev/null || fail "failed to end stripped"
"$BM" wait stripped --exit --timeout 5000 >/dev/null || fail "stripped did not exit"

# 2. `backmux open` argument validation and no-terminal error.
if "$BM" open --name 2>"$TMP/open_noname.err"; then
  fail "backmux open --name without value succeeded"
fi
grep -q -- '--name requires a value' "$TMP/open_noname.err" ||
  fail "wrong error for missing --name value: $(cat "$TMP/open_noname.err")"

if "$BM" open --name stray -- /bin/sh -c 'sleep 30' 2>"$TMP/open_none.err"; then
  fail "backmux open succeeded with no terminal running"
fi
grep -q 'no terminal is showing panes' "$TMP/open_none.err" ||
  fail "missing clear error when no terminal runs: $(cat "$TMP/open_none.err")"
if "$BM" inspect stray >/dev/null 2>&1; then
  fail "backmux open launched stray process when no terminal was running"
fi

# Start a Backmux terminal showing a shell pane.
# The resolved path: on macOS the program's pwd -P shows /private/var, not /var.
mkdir -p "$TMP/open-cwd"
WORKDIR="$(cd "$TMP/open-cwd" && pwd -P)"
"$BM" -dt --size 120 30 --name term -- "$BM" shell --name myshell /bin/sh </dev/null >/dev/null ||
  fail "failed to start workspace terminal"
expect term '┥ myshell ┝'
if "$BM" screenshot term | grep -q 'Chat'; then
  "$BM" send term -k C-Space c >/dev/null || true
fi

# Short-lived program via `backmux open` completes cleanly without spurious error.
QUICK_ID="$(env -u BACKMUX_PANE -u BACKMUX_ID "$BM" open --name quick -- true 2>"$TMP/quick.err")" ||
  fail "backmux open short-lived program failed: $(cat "$TMP/quick.err")"
[ -n "$QUICK_ID" ] || fail "backmux open short-lived program printed no ID"
if grep -qi 'error\|has ended' "$TMP/quick.err"; then
  fail "spurious error on short-lived program: $(cat "$TMP/quick.err")"
fi

# Open a new command in a visible pane with BACKMUX_PANE and BACKMUX_ID unset.
OPEN_ID="$(env -u BACKMUX_PANE -u BACKMUX_ID "$BM" open --name opened --cwd "$WORKDIR" -- /bin/sh -c 'echo OPEN-OK; [ "$(pwd -P)" = "$1" ] && echo CWD-OK; exec cat' sh "$WORKDIR")" ||
  fail "backmux open failed"
[ -n "$OPEN_ID" ] || fail "backmux open printed no ID"
expect term '┥ opened ┝'
expect opened 'OPEN-OK'
expect opened 'CWD-OK'

# `--cwd` is refused when attaching an already-running process record.
if env -u BACKMUX_PANE -u BACKMUX_ID "$BM" open --cwd "$WORKDIR" opened 2>"$TMP/open_cwd_run.err"; then
  fail "backmux open --cwd on running record should fail"
fi
grep -q -- '--cwd cannot be used' "$TMP/open_cwd_run.err" ||
  fail "missing --cwd refusal error: $(cat "$TMP/open_cwd_run.err")"

# End the record (event-driven wait), then reopen it via `backmux open <record>`.
"$BM" end opened >/dev/null || fail "failed to end opened"
"$BM" wait opened --exit --timeout 5000 >/dev/null || fail "opened did not exit"

REOPEN_ID="$(env -u BACKMUX_PANE -u BACKMUX_ID "$BM" open opened)" ||
  fail "backmux open <ended_record> failed"
[ "$REOPEN_ID" = "$OPEN_ID" ] || fail "reopened ID mismatch: got $REOPEN_ID want $OPEN_ID"
expect term '┥ opened ┝'
st="$("$BM" inspect --format '{{.State.Status}}' opened)"
[ "$st" = running ] || fail "reopened record is not running: $st"

"$BM" end opened myshell term >/dev/null 2>&1 || true
"$BM" wait term --exit --timeout 5000 >/dev/null 2>&1 || true

# 3. Role-aware `backmux help` (including agent identity header and `help operator`).
op_panes="$(BACKMUX_ROLE=operator BACKMUX_TEST_HELP_READER=agent "$BM" help panes)" ||
  fail "operator help panes failed"
grep -q "backmux help panes --page 2" <<<"$op_panes" || fail "missing pane reference link"
op_panes+="$(BACKMUX_ROLE=operator BACKMUX_TEST_HELP_READER=agent "$BM" help panes --page 2)" ||
  fail "operator help panes page 2 failed"
grep -q 'Subquads in a pane' <<<"$op_panes" || fail "operator help panes missing real content"
if grep -q "Use labels such as 2C" <<<"$op_panes"; then
  fail "operator help panes showed worker stub"
fi

op_swap="$(BACKMUX_ROLE=operator BACKMUX_TEST_HELP_READER=agent "$BM" help swap)" ||
  fail "operator help swap failed"
grep -q "Swap processes or shells" <<<"$op_swap" || fail "operator help swap missing real content"
if grep -q "don't need this command" <<<"$op_swap"; then
  fail "operator help swap showed worker stub"
fi

op_bare="$(BACKMUX_ROLE=operator BACKMUX_NAME=myop BACKMUX_TEST_HELP_READER=agent "$BM" help)" ||
  fail "operator bare help failed"
grep -q 'backmux operator help' <<<"$op_bare" || fail "operator bare help missing header"
grep -q 'Your Agent ID: Myop (myop)' <<<"$op_bare" || fail "operator help missing agent identity header: $op_bare"
grep -q 'backmux open' <<<"$op_bare" || fail "operator bare help missing open"
grep -q 'backmux help panes' <<<"$op_bare" || fail "operator bare help missing panes guide"
grep -q 'backmux help messaging' <<<"$op_bare" || fail "operator bare help missing messaging guide"

op_topic="$(BACKMUX_TEST_HELP_READER=person "$BM" help operator)" ||
  fail "backmux help operator failed"
grep -q 'backmux operator help' <<<"$op_topic" || fail "help operator topic missing header"

worker_panes="$(env -u BACKMUX_ROLE BACKMUX_TEST_HELP_READER=agent "$BM" help panes)" ||
  fail "worker help panes failed"
grep -q "Use labels such as 2C" <<<"$worker_panes" || fail "worker help panes lost worker stub"

worker_swap="$(env -u BACKMUX_ROLE BACKMUX_TEST_HELP_READER=agent "$BM" help swap)" ||
  fail "worker help swap failed"
grep -q "don't need this command" <<<"$worker_swap" || fail "worker help swap lost worker stub"

worker_bare="$(env -u BACKMUX_ROLE BACKMUX_TEST_HELP_READER=agent "$BM" help)" ||
  fail "worker bare help failed"
grep -q 'backmux agent help' <<<"$worker_bare" || fail "worker bare help changed unexpectedly"

echo "test_operator_context: PASS"
