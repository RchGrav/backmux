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
  "$BM" wait "$1" --match "$2" --timeout 8000 >/dev/null || fail "$1 never showed '$2': $("$BM" screenshot "$1")"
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
expect ui-a 'fake · direct · opus · thinking: high'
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
screen="$("$BM" screenshot ui-a)"
grep -q '> What is two plus two?' <<<"$screen" || fail "prompt echo missing: $screen"
grep -q 'Reasoning · Weighing the question' <<<"$screen" || fail "folded reasoning missing: $screen"
grep -q 'idle · controller' <<<"$screen" || fail "status left missing: $screen"

# 4. The agent's command is in the menu by plain name, and choosing it sends /review.
"$BM" send ui-a --text '/re' || fail "send /re failed"
expect ui-a '/review'
"$BM" screenshot ui-a | grep -q 'Review the changes' || fail "command description missing: $("$BM" screenshot ui-a)"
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
broker_id="$("$BM" list 2>/dev/null | awk '$3 == "Service" && /Running/ { print $1; exit }')"
[ -n "$broker_id" ] || fail "fake broker missing for ui-b"
"$BM" send ui-b "/agent $broker_id" --enter || fail "send /agent to ui-b failed"
expect ui-b 'read-only pane'
expect ui-b 'idle · read-only'
screen="$("$BM" screenshot ui-b)"
asked="$(grep -n '> What is two plus two?' <<<"$screen" | head -1 | cut -d: -f1)"
replied="$(grep -n 'Fake reply to What is two plus two?.' <<<"$screen" | head -1 | cut -d: -f1)"
[ -n "$asked" ] && [ -n "$replied" ] && [ "$asked" -lt "$replied" ] ||
  fail "replay lacks the prompt above the reply: $screen"
# The controller's slow turn shows as running in the watching pane.
"$BM" send ui-a 'slow question' --enter || fail "send slow prompt failed"
expect ui-b 'running · read-only'
expect ui-b '> slow question'
expect ui-b 'Fake reply to slow question.'
expect ui-b 'idle · read-only'
"$BM" send ui-b 'from the watcher' --enter || fail "send text to ui-b failed"
expect ui-b 'nothing was sent. Press Ctrl-T to take control'
"$BM" send ui-b -k C-t || fail "send C-t failed"
expect ui-b 'This pane controls the session'
expect ui-b 'idle · controller'
expect ui-a "Control moved to tester's interface"
expect ui-a 'idle · read-only'

# The native API client keeps its broker attachment across slash commands.
# Cancellation releases the client for the next turn.
api_id=$("$BM" acp --serve --name example -- python3 "$ROOT/tests/fake_acp_v2.py")
"$BM" detach --name ui-api --size 80 24 -- "$BM" interface >/dev/null
expect ui-api 'idle · no agent'
"$BM" send ui-api '/provider list' --enter
expect ui-api 'List models with /models --provider'
"$BM" send ui-api '/bmux remote.list' --enter
expect ui-api 'No saved machines.'
"$BM" remote add slow -- sh -c 'exec sleep 60'
"$BM" send ui-api "/bmux remote.check '{\"machine\":\"slow\"}'" --enter
expect ui-api 'Running /bmux · Esc Cancel'
"$BM" send ui-api -k Esc
expect ui-api 'remote.check · cancelled'
"$BM" remote add slow -- false
"$BM" send ui-api '/bmux remote.list' --enter
expect ui-api 'slow · blue · no cached system information'
expect ui-api 'Link · disabled · false'
"$BM" send ui-api "/bmux remote.check '{\"machine\":\"slow\"}'" --enter
expect ui-api 'probe_failed'
"$BM" remote rm slow
"$BM" send ui-api "/bmux bmux.help '{\"method\":\"bmux.sessions.changes\"}'" --enter
expect ui-api 'Required · broker · string'
expect ui-api 'Optional · diff · boolean'
expect ui-api '/bmux bmux.sessions.changes'
"$BM" send ui-api "/bmux bmux.usage.list '{\"limti\":1}'" --enter
expect ui-api 'accepts only these fields (limit, offset)'
"$BM" send ui-api "/bmux bmux.sessions.attach '{\"broker\":\"$api_id\"}'" --enter
expect ui-api '"session": "test-v2-1"'
"$BM" send ui-api "/bmux bmux.sessions.prompt '{\"broker\":\"$api_id\",\"text\":\"pause\"}'" --enter
expect ui-api 'Running /bmux · Esc Cancel'
"$BM" send ui-api -k Esc
expect ui-api '"status": "cancelled"'
"$BM" send ui-api "/bmux bmux.sessions.prompt '{\"broker\":\"$api_id\",\"text\":\"work\"}'" --enter
expect ui-api '**Final** work.'
"$BM" send ui-api "/bmux agent.events '{\"broker\":\"$api_id\",\"limit\":1}'" --enter
expect ui-api 'Cursor 1:1'
expect ui-api 'Next page · /bmux next'
"$BM" send ui-api '/bmux next' --enter
expect ui-api 'Cursor 1:2'
"$BM" send ui-api "/bmux history.read '{\"session\":\"backmux:$api_id:1\",\"limit\":1}'" --enter
expect ui-api '0 · user'
"$BM" send ui-api '/bmux next' --enter
expect ui-api '1 · user'
"$BM" send ui-api '/bmux next' --enter
expect ui-api '2 · assistant'
"$BM" send ui-api '/bmux bmux.usage.summary' --enter
expect ui-api '"known_usd"'
"$BM" send ui-api '/bmux next' --enter
expect ui-api 'No next page.'

# Continue the same process log when another process takes its name.
"$BM" run --name pages -- printf 'alpha\nbeta\n' >/dev/null
"$BM" send ui-api "/bmux logs.search '{\"target\":\"pages\",\"limit\":1}'" --enter
expect ui-api 'line-0 · alpha'
"$BM" rename pages original-pages
"$BM" run --name pages -- printf 'alpha\nother\n' >/dev/null
"$BM" send ui-api '/bmux next' --enter
expect ui-api 'line-6 · beta'
"$BM" send ui-api "/bmux script.run '{\"source\":\"project.current()[\\\"name\\\"]\"}'" --enter
expect ui-api '"project.current"'
"$BM" send ui-api "/bmux bmux.help '{\"method\":\"logs.read\"}'" --enter
expect ui-api 'Required · target · string or object'

"$BM" send ui-api '/history work' --enter
expect ui-api 'Project history'
expect ui-api 'Enter Read'
"$BM" send ui-api -k Enter
expect ui-api 'history.search'
expect ui-api 'offset'
"$BM" send ui-api '/quit' --enter
"$BM" wait ui-api --exit --timeout 5000 >/dev/null
"$BM" end "$api_id"

# 7. With agent features off, /agent gives a notice instead of starting.
"$BM" config set agent-features off >/dev/null || fail "config set agent-features failed"
"$BM" detach --name ui-c --size 80 24 -- "$BM" interface >/dev/null || fail "detach ui-c failed"
expect ui-c 'idle · no agents'
"$BM" send ui-c '/agent claude' --enter || fail "send /agent to ui-c failed"
expect ui-c '/agent is an agent command, and agent features are off'

echo "test_interface_session: PASS"
