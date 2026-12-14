#!/usr/bin/env bash
# Integration test for an agent session in `backmux interface`: /agent starts
# an ACP broker for a fake agent (tests/fake_acp_agent.py) and attaches to it
# as controller; a prompt shows the reply, the folded reasoning, and the
# status line's model and thinking level; the agent's command is in the menu;
# a second interface replays the prompts, shows the other pane's turn as
# running, and takes control with Ctrl-T. No real agent starts.
set -euo pipefail
. "$(dirname "$0")/as_test_user.sh"

if [ "${BACKMUX_CONSOLE_TRANSPORT:-}" = fifo ]; then
  echo "test_interface_session: SKIP (ACP broker requires Unix sockets; BACKMUX_CONSOLE_TRANSPORT=fifo)"
  exit 0
fi

ROOT="$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)"
BM="${BACKMUX_TEST_BIN:-$ROOT/backmux-test}"

if [ ! -x "$BM" ]; then
  echo "test_interface_session: $BM not found; run 'make backmux-test' first" >&2
  exit 1
fi
BM="$(CDPATH= cd -- "$(dirname -- "$BM")" && pwd)/$(basename -- "$BM")"
FAKE="$ROOT/tests/fake_acp_agent.py"

TMP="$(mktemp -d "${TMPDIR:-/tmp}/backmux-session-test.XXXXXX")"
export HOME="$TMP"
export XDG_STATE_HOME="$TMP/.local/state"
export XDG_CONFIG_HOME="$TMP/.config"
printf '{"version":"test","agents":[]}\n' >"$TMP/registry.json"
export BACKMUX_ACP_REGISTRY_FILE="$TMP/registry.json"
unset BACKMUX_ID BACKMUX_NAME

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
  echo "test_interface_session: FAIL: $*" >&2
  exit 1
}

# expect PANE TEXT: waits for TEXT on PANE's screen.
expect() {
  "$BM" wait "$1" --match "$2" --timeout 8000 >/dev/null || fail "$1 never showed '$2': $("$BM" peek "$1")"
}

"$BM" config set wizard skipped >/dev/null || fail "config set wizard failed"
"$BM" config set chat-name tester >/dev/null || fail "config set chat-name failed"

# 1. backmux acp --serve needs a harness or a command.
if "$BM" acp --serve 2>"$TMP/serve.err"; then fail "acp --serve ran with no harness"; fi
grep -q 'acp --serve' "$TMP/serve.err" || fail "acp --serve usage missing: $(cat "$TMP/serve.err")"

# 2. /agent starts the fake agent's broker and attaches as controller.
# Replace only a disposable install. The interface and broker must keep
# running their own image even if the pathname now runs a different program.
ui="$TMP/backmux"
cp "$BM" "$ui"
"$BM" detach --name ui-a --size 80 24 -- "$ui" interface >/dev/null || fail "detach ui-a failed"
expect ui-a 'idle · no agent'
if [ "$(uname -s)" = Linux ]; then
  cp /bin/false "$TMP/new"
  mv "$TMP/new" "$ui"
  "$BM" send ui-a '/list' --enter
  expect ui-a 'BACKMUX ID'
fi
"$BM" send ui-a "/agent fake -- python3 $FAKE" --enter || fail "send /agent failed"
expect ui-a 'idle · controller'
expect ui-a 'fake · opus · thinking: high'
"$BM" list | grep -q 'Service.*Running' || fail "the broker is not a running server record: $("$BM" list)"

# 3. A prompt: the reply, the folded reasoning, and the status line.
if [ "$(uname -s)" = Linux ]; then
  cp "$BM" "$TMP/new"
  mv "$TMP/new" "$ui"
  "$BM" send ui-a '/rename after-install' --enter
  expect ui-a 'Renamed session to after-install.'
fi
"$BM" send ui-a 'What is two plus two?' --enter || fail "send prompt failed"
expect ui-a 'Fake reply to What is two plus two?.'
screen="$("$BM" peek ui-a)"
grep -q '> What is two plus two?' <<<"$screen" || fail "prompt echo missing: $screen"
grep -q 'Thinking… Weighing the question' <<<"$screen" || fail "folded reasoning missing: $screen"
grep -q 'idle · controller' <<<"$screen" || fail "status left missing: $screen"

# 4. The agent's command is in the menu by plain name, and choosing it sends /review.
"$BM" send ui-a --text '/re' || fail "send /re failed"
expect ui-a '/review'
"$BM" peek ui-a | grep -q 'Review the changes' || fail "command description missing: $("$BM" peek ui-a)"
"$BM" send ui-a -k C-u || fail "send C-u failed"
"$BM" send ui-a '/review src' --enter || fail "send /review failed"
expect ui-a 'Fake reply to /review src.'

# 5. Ctrl-O opens the detailed transcript with full reasoning, Esc closes it; Shift-Tab sets the next mode.
"$BM" send ui-a -k C-o || fail "send C-o failed"
expect ui-a 'Detailed transcript'
expect ui-a 'Weighing the question before answering it'
"$BM" send ui-a -k Escape || fail "send Esc failed"
"$BM" send ui-a -k S-Tab || fail "send S-Tab failed"
expect ui-a 'Mode: Plan'

# 6. A second interface watches; its input sends nothing; Ctrl-T takes control.
"$BM" detach --name ui-b --size 80 24 -- "$ui" interface >/dev/null || fail "detach ui-b failed"
expect ui-b 'idle · no agent'
if [ "$(uname -s)" = Linux ]; then
  cp "$BM" "$TMP/new"
  mv "$TMP/new" "$ui"
fi
"$BM" send ui-b '/agent' --enter || fail "send /agent to ui-b failed"
expect ui-b 'This pane is watching'
expect ui-b 'idle · watching'
screen="$("$BM" peek ui-b)"
asked="$(grep -n '> What is two plus two?' <<<"$screen" | head -1 | cut -d: -f1)"
replied="$(grep -n 'Fake reply to What is two plus two?.' <<<"$screen" | head -1 | cut -d: -f1)"
[ -n "$asked" ] && [ -n "$replied" ] && [ "$asked" -lt "$replied" ] ||
  fail "replay lacks the prompt above the reply: $screen"
# The controller's slow turn shows as running in the watching pane.
"$BM" send ui-a 'slow question' --enter || fail "send slow prompt failed"
expect ui-b 'running · watching'
expect ui-b '> slow question'
expect ui-b 'Fake reply to slow question.'
expect ui-b 'idle · watching'
"$BM" send ui-b 'from the watcher' --enter || fail "send text to ui-b failed"
expect ui-b 'the message was not sent. Ctrl-T to take control'
"$BM" send ui-b -k C-t || fail "send C-t failed"
expect ui-b 'This pane controls the session'
expect ui-b 'idle · controller'
expect ui-a "Control moved to tester's interface"
expect ui-a 'idle · watching'

# 7. With agent features off, /agent gives a notice instead of starting.
"$BM" config set agent-features off >/dev/null || fail "config set agent-features failed"
"$BM" detach --name ui-c --size 80 24 -- "$BM" interface >/dev/null || fail "detach ui-c failed"
expect ui-c 'idle · no agents'
"$BM" send ui-c '/agent claude' --enter || fail "send /agent to ui-c failed"
expect ui-c '/agent is an agent command, and agent features are off'

echo "test_interface_session: PASS"
