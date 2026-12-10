#!/usr/bin/env bash
# Integration test for operator context features:
# 1. `backmux open` with BACKMUX_PANE/BACKMUX_ID unset opens a command in a
#    visible pane in the active terminal (honoring --cwd/--name), fails cleanly
#    when no terminal is running, and reopens an ended record in a visible pane.
# 2. Role-aware `backmux help` with BACKMUX_ROLE=operator returns the operator
#    overview and real pane/command help while keeping worker help unchanged.
# 3. `backmux interface` starts its ACP broker with `--role operator`: the agent
#    gets BACKMUX_ROLE=operator, turn 1 receives [Backmux operator context] +
#    the user prompt, turn 2 does not repeat it, and the UI transcript hides it.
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
FAKE="$ROOT/tests/fake_acp_agent.py"

TMP="$(mktemp -d "${TMPDIR:-/tmp}/backmux-operator-ctx.XXXXXX")"
export HOME="$TMP"
export XDG_STATE_HOME="$TMP/.local/state"
export XDG_CONFIG_HOME="$TMP/.config"
printf '{"version":"test","agents":[]}\n' >"$TMP/registry.json"
export BACKMUX_ACP_REGISTRY_FILE="$TMP/registry.json"
unset BACKMUX_ID BACKMUX_NAME BACKMUX_PANE BACKMUX_ROLE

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
  echo "test_operator_context: FAIL: $*" >&2
  exit 1
}

expect() {
  "$BM" wait "$1" --match "$2" --timeout 8000 >/dev/null || fail "$1 never showed '$2': $("$BM" peek "$1")"
}

"$BM" config set wizard skipped >/dev/null || fail "config set wizard failed"
"$BM" config set chat-name tester >/dev/null || fail "config set chat-name failed"

# 1. `backmux open` fails cleanly when no Backmux terminal is running.
if "$BM" open --name stray -- /bin/sh -c 'sleep 30' 2>"$TMP/open_none.err"; then
  fail "backmux open succeeded with no terminal running"
fi
grep -q 'no terminal is showing panes' "$TMP/open_none.err" ||
  fail "missing clear error when no terminal runs: $(cat "$TMP/open_none.err")"
if "$BM" inspect stray >/dev/null 2>&1; then
  fail "backmux open launched stray process when no terminal was running"
fi

# Start a Backmux terminal showing a shell pane.
WORKDIR="$TMP/open-cwd"
mkdir -p "$WORKDIR"
"$BM" -dt --size 120 30 --name term -- "$BM" shell --name myshell /bin/sh </dev/null >/dev/null ||
  fail "failed to start workspace terminal"
expect term '┤ myshell ├'
# Hide chat overlay if open so panes are visible.
if "$BM" peek term | grep -q 'Chat'; then
  "$BM" send term -k C-Space c >/dev/null || true
fi

# Open a new command in a visible pane with BACKMUX_PANE and BACKMUX_ID unset.
OPEN_ID="$(env -u BACKMUX_PANE -u BACKMUX_ID "$BM" open --name opened --cwd "$WORKDIR" -- /bin/sh -c 'echo OPEN-OK; pwd; exec cat')" ||
  fail "backmux open failed"
[ -n "$OPEN_ID" ] || fail "backmux open printed no ID"
expect term '┤ opened ├'
expect opened 'OPEN-OK'
expect opened "$WORKDIR"

# End the record, wait for exited state, then reopen it via `backmux open <record>`.
"$BM" end opened >/dev/null || fail "failed to end opened"
"$BM" wait opened --exit --timeout 5000 >/dev/null || true
for _ in $(seq 1 50); do
  st="$("$BM" inspect --format '{{.State.Status}}' opened 2>/dev/null || true)"
  [ "$st" = exited ] && break
  sleep 0.1
done
[ "${st:-}" = exited ] || fail "opened did not reach exited state: ${st:-}"

REOPEN_ID="$(env -u BACKMUX_PANE -u BACKMUX_ID "$BM" open opened)" ||
  fail "backmux open <ended_record> failed"
[ "$REOPEN_ID" = "$OPEN_ID" ] || fail "reopened ID mismatch: got $REOPEN_ID want $OPEN_ID"
expect term '┤ opened ├'
st="$("$BM" inspect --format '{{.State.Status}}' opened)"
[ "$st" = running ] || fail "reopened record is not running: $st"

"$BM" end opened myshell term >/dev/null 2>&1 || true

# 2. Role-aware `backmux help`.
op_panes="$(BACKMUX_ROLE=operator BACKMUX_TEST_HELP_READER=agent "$BM" help panes)" ||
  fail "operator help panes failed"
grep -q 'THE MAP: ZONES, WINDOWS AND QUADS' <<<"$op_panes" || fail "operator help panes missing real content"
if grep -q "person's view" <<<"$op_panes"; then
  fail "operator help panes showed worker stub"
fi

op_swap="$(BACKMUX_ROLE=operator BACKMUX_TEST_HELP_READER=agent "$BM" help swap)" ||
  fail "operator help swap failed"
grep -q "Exchange two panes' places" <<<"$op_swap" || fail "operator help swap missing real content"
if grep -q "don't need this command" <<<"$op_swap"; then
  fail "operator help swap showed worker stub"
fi

op_bare="$(BACKMUX_ROLE=operator BACKMUX_TEST_HELP_READER=agent "$BM" help)" ||
  fail "operator bare help failed"
grep -q 'backmux operator help' <<<"$op_bare" || fail "operator bare help missing header"
grep -q 'backmux open' <<<"$op_bare" || fail "operator bare help missing open"
grep -q 'backmux help panes' <<<"$op_bare" || fail "operator bare help missing panes guide"
grep -q 'backmux help launch' <<<"$op_bare" || fail "operator bare help missing launch guide"
grep -q 'backmux help agents' <<<"$op_bare" || fail "operator bare help missing agents guide"
grep -q 'backmux help msg' <<<"$op_bare" || fail "operator bare help missing msg guide"

worker_panes="$(env -u BACKMUX_ROLE BACKMUX_TEST_HELP_READER=agent "$BM" help panes)" ||
  fail "worker help panes failed"
grep -q "person's view" <<<"$worker_panes" || fail "worker help panes lost worker stub"

worker_swap="$(env -u BACKMUX_ROLE BACKMUX_TEST_HELP_READER=agent "$BM" help swap)" ||
  fail "worker help swap failed"
grep -q "don't need this command" <<<"$worker_swap" || fail "worker help swap lost worker stub"

worker_bare="$(env -u BACKMUX_ROLE BACKMUX_TEST_HELP_READER=agent "$BM" help)" ||
  fail "worker bare help failed"
grep -q 'backmux agent help' <<<"$worker_bare" || fail "worker bare help changed unexpectedly"

# 3. `backmux interface` operator broker: env + turn-1 primer + hidden from UI.
PROMPT_LOG="$TMP/prompts.jsonl"
"$BM" detach --name ui-a --size 80 24 -- "$BM" interface >/dev/null || fail "detach ui-a failed"
expect ui-a 'idle · no agent'
"$BM" send ui-a "/agent fake -- python3 $FAKE --log $PROMPT_LOG" --enter || fail "send /agent failed"
expect ui-a 'idle · controller'

"$BM" send ui-a 'Hello operator' --enter || fail "send turn 1 failed"
expect ui-a 'Fake reply to Hello operator.'

"$BM" send ui-a 'Second turn' --enter || fail "send turn 2 failed"
expect ui-a 'Fake reply to Second turn.'

screen="$("$BM" peek ui-a)"
grep -q '> Hello operator' <<<"$screen" || fail "turn 1 user prompt missing from UI: $screen"
grep -q '> Second turn' <<<"$screen" || fail "turn 2 user prompt missing from UI: $screen"
if grep -q 'Backmux operator context' <<<"$screen"; then
  fail "operator context leaked into UI transcript: $screen"
fi

python3 - "$PROMPT_LOG" <<'PY' || fail "prompt log assertions failed"
import json, sys
rows = [json.loads(l) for l in open(sys.argv[1]) if l.strip()]
assert len(rows) == 2, f"expected 2 prompts, got {len(rows)}: {rows}"
assert rows[0]["env_role"] == "operator", f"turn 1 env_role={rows[0]['env_role']!r}"
assert rows[1]["env_role"] == "operator", f"turn 2 env_role={rows[1]['env_role']!r}"
p1 = rows[0]["prompt"]
assert len(p1) == 2, f"expected 2 blocks on turn 1, got {p1}"
assert p1[0]["text"].startswith("[Backmux operator context]\n"), f"missing primer header: {p1[0]}"
assert "backmux open [--name N] <cmd...>" in p1[0]["text"], f"missing open in primer: {p1[0]}"
assert "backmux help open | panes | swap | layout" in p1[0]["text"], f"missing help map in primer: {p1[0]}"
assert p1[1]["text"] == "Hello operator", f"unexpected turn 1 user block: {p1[1]}"
p2 = rows[1]["prompt"]
assert len(p2) == 1, f"expected 1 block on turn 2 (no repeated primer), got {p2}"
assert p2[0]["text"] == "Second turn", f"unexpected turn 2 block: {p2[0]}"
PY

echo "test_operator_context: PASS"
