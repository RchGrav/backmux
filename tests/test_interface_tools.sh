#!/usr/bin/env bash
# Integration test for tool calls, the plan, and permission requests in
# `backmux interface`. The prompt "tools" makes the fake agent
# (tests/fake_acp_agent.py) run a read tool call, send a plan, and ask
# permission for an execute tool call ("rm -rf build"). The controlling pane
# presses Alt+2 to reject the request. The watching pane
# shows "waiting for" the controller and no box. No real agent starts.
set -euo pipefail
. "$(dirname "$0")/as_test_user.sh"

if [ "${BACKMUX_CONSOLE_TRANSPORT:-}" = fifo ]; then
  echo "test_interface_tools: SKIP (ACP broker requires Unix sockets; BACKMUX_CONSOLE_TRANSPORT=fifo)"
  exit 0
fi

ROOT="$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)"
BM="${BACKMUX_TEST_BIN:-$ROOT/backmux-test}"

if [ ! -x "$BM" ]; then
  echo "test_interface_tools: $BM not found; run 'make backmux-test' first" >&2
  exit 1
fi
BM="$(CDPATH= cd -- "$(dirname -- "$BM")" && pwd)/$(basename -- "$BM")"
FAKE="$ROOT/tests/fake_acp_agent.py"

TMP="$(mktemp -d "${TMPDIR:-/tmp}/backmux-tools-test.XXXXXX")"
export HOME="$TMP"
export XDG_STATE_HOME="$TMP/.local/state"
export XDG_CONFIG_HOME="$TMP/.config"
printf '{"version":"test","agents":[]}\n' >"$TMP/registry.json"
export BACKMUX_ACP_REGISTRY_FILE="$TMP/registry.json"
unset BACKMUX_ID BACKMUX_NAME
ANSWERS="$TMP/answers.jsonl"

cleanup() {
  # purge all leaves a server running; end the brokers first.
  local id
  for id in $("$BM" list 2>/dev/null | awk '$3 == "Service" { print $1 }'); do
    "$BM" end "$id" >/dev/null 2>&1 || true
  done
  "$BM" purge all >/dev/null 2>&1 || true
  rm -rf "$TMP"
}
trap cleanup EXIT

fail() {
  echo "test_interface_tools: FAIL: $*" >&2
  exit 1
}

# expect PANE TEXT: waits for TEXT on PANE's screen.
expect() {
  "$BM" wait "$1" --match "$2" --timeout 8000 >/dev/null || fail "$1 never showed '$2': $("$BM" screenshot "$1")"
}

"$BM" config set wizard skipped >/dev/null || fail "config set wizard failed"
"$BM" config set chat-name tester >/dev/null || fail "config set chat-name failed"

# 1. A controlling pane and a watching pane on one fake agent.
"$BM" detach --name ui-a --size 80 24 -- "$BM" interface >/dev/null || fail "detach ui-a failed"
expect ui-a 'idle · no agent'
"$BM" send ui-a "/agent --policy ask fake -- python3 $FAKE --answers $ANSWERS" --enter || fail "send /agent failed"
expect ui-a 'idle · controller'
"$BM" detach --name ui-b --size 80 24 -- "$BM" interface >/dev/null || fail "detach ui-b failed"
expect ui-b 'idle · no agent'
broker_id="$("$BM" list 2>/dev/null | awk '$3 == "Service" && /Running/ { print $1; exit }')"
[ -n "$broker_id" ] || fail "fake broker missing for ui-b"
"$BM" send ui-b "/agent $broker_id" --enter || fail "send /agent to ui-b failed"
expect ui-b 'idle · read-only'

# 2. The turn: the completed read tool call, its folded output, the plan, and
# the permission box with both options.
"$BM" send ui-a 'tools' --enter || fail "send tools failed"
expect ui-a 'Permission request'
screen="$("$BM" screenshot ui-a)"
grep -q '✓ Read README.md  README.md:1' <<<"$screen" || fail "tool line missing: $screen"
grep -q '# Fake project' <<<"$screen" || fail "folded output missing: $screen"
grep -q '☑ Read the README' <<<"$screen" || fail "plan entry 1 missing: $screen"
grep -q '◐ Remove the build folder' <<<"$screen" || fail "plan entry 2 missing: $screen"
grep -q 'Run Remove the build folder' <<<"$screen" || fail "box title missing: $screen"
grep -q 'rm -rf build' <<<"$screen" || fail "box command missing: $screen"
grep -q 'Alt+1  Allow once' <<<"$screen" || fail "option 1 missing: $screen"
grep -q 'Alt+2  Reject' <<<"$screen" || fail "option 2 missing: $screen"
grep -q 'waiting for you (1) · controller' <<<"$screen" || fail "status missing: $screen"

# 3. The watching pane waits for the controller and shows no box.
expect ui-b "waiting for tester's interface · read-only"
"$BM" screenshot ui-b | grep -q 'Permission request' && fail "watching pane shows a box: $("$BM" screenshot ui-b)"

# 4. Input keeps focus: plain 'x', '2', and Esc do NOT answer; Alt+2 rejects; the turn ends.
"$BM" send ui-a --text 'x2' || fail "send x2 failed"
"$BM" send ui-a -k Escape || fail "send Esc failed"
"$BM" wait ui-a --idle 250 --timeout 2000 >/dev/null || true
[ ! -s "$ANSWERS" ] || fail "plain text or Esc answered the permission: $(cat "$ANSWERS")"
screen="$("$BM" screenshot ui-a)"
grep -q '^> x2' <<<"$screen" || fail "input did not keep focus while box was open: $screen"
"$BM" send ui-a --text $'\0332' || fail "send Alt+2 failed"
expect ui-a 'idle · controller'
grep -q '"optionId": "reject-once"' "$ANSWERS" || fail "the agent got no reject: $(cat "$ANSWERS" 2>/dev/null)"
screen="$("$BM" screenshot ui-a)"
grep -q '✗ Run Remove the build folder' <<<"$screen" || fail "failed tool line missing: $screen"
grep -q 'Permission for Remove the build folder' <<<"$screen" && fail "redundant permission line printed: $screen"
grep -q '☑ Remove the build folder' <<<"$screen" || fail "printed plan missing: $screen"
grep -q '^> x2' <<<"$screen" || fail "input text lost after permission answered: $screen"
grep -q 'Permission request' <<<"$screen" && fail "box still open: $screen"
expect ui-b "tester's interface answered a permission request: reject-once."
expect ui-b 'idle · read-only'

# 5. Ctrl-O opens the detailed transcript with both earlier and latest tool inputs/outputs.
"$BM" send ui-a -k C-u || fail "send C-u failed"
"$BM" send ui-a -k C-o || fail "send C-o failed"
expect ui-a 'Detailed transcript'
expect ui-a 'Not run: permission refused.'
"$BM" send ui-a -k Home || fail "send Home in detailed transcript failed"
expect ui-a '# Fake project'
"$BM" send ui-a -k Escape || fail "send Esc failed"

# The preview agent acknowledges the prompt before it reports completion.
"$BM" acp --serve --name preview -- python3 "$ROOT/tests/fake_acp_v2.py" >/dev/null
"$BM" detach --name ui-preview --size 48 16 -- "$BM" interface -r preview >/dev/null
expect ui-preview 'sign-in unverified'
"$BM" send ui-preview /options --enter
expect ui-preview 'Run checks'
"$BM" send ui-preview --mouse click,10,10
expect ui-preview 'Esc Back'
"$BM" send ui-preview --mouse click,8,9
expect ui-preview '▸   On'
"$BM" send ui-preview --enter
expect ui-preview 'Run checks: On'
"$BM" send ui-preview '/help activity' --enter
expect ui-preview '/activity [cancel <number>]'
"$BM" send ui-preview -k Escape
expect ui-preview 'idle · controller'

"$BM" send ui-preview work --enter
expect ui-preview '☑ Run tests'
screen="$("$BM" screenshot ui-preview)"
for line in 'Final work.' 'Result ✓ Passed' 'Compiling library' 'Subagent · Reviewer · idle'; do
  grep -Fq "$line" <<<"$screen" || fail "Missing '$line' in the preview session. $screen"
done
grep -Eq 'draft|obsolete output' <<<"$screen" && fail "The agent replaced this text. $screen"
"$BM" resize ui-preview 80 24
"$BM" send ui-preview -k C-o
expect ui-preview 'Detailed transcript'
expect ui-preview 'Reviewer · Reply'
expect ui-preview 'Tests verified.'
expect ui-preview 'make test · exit 0 · 80×24'
"$BM" send ui-preview -k Escape
expect ui-preview 'idle · controller'
"$BM" send ui-preview background --enter
expect ui-preview '1 in background'
"$BM" send ui-preview /activity --enter
expect ui-preview 'Terminal · make check · /activity cancel 2'
"$BM" send ui-preview '/activity cancel 2' --enter
expect ui-preview 'SIGTERM'
expect ui-preview 'idle · controller'

echo "test_interface_tools: PASS"
