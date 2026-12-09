#!/usr/bin/env bash
# Integration test for `backmux interface` (primary-screen UI shell).
set -euo pipefail

ROOT="$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)"
BM="${BACKMUX_TEST_BIN:-$ROOT/backmux-test}"

if [ ! -x "$BM" ]; then
  echo "test_interface: $BM not found; run 'make backmux-test' first" >&2
  exit 1
fi

TMP="$(mktemp -d "${TMPDIR:-/tmp}/backmux-interface-test.XXXXXX")"
export HOME="$TMP"
export XDG_STATE_HOME="$TMP/.local/state"
export XDG_CONFIG_HOME="$TMP/.config"
export BACKMUX_TEST_HELP_READER=person

cleanup() {
  "$BM" purge all >/dev/null 2>&1 || true
  rm -rf "$TMP"
}
trap cleanup EXIT

fail() {
  echo "test_interface: FAIL: $*" >&2
  exit 1
}

# 1. Help page renders cleanly.
"$BM" interface --help | grep -q 'Open the Backmux interface' || fail "interface --help missing summary"

# 2. Non-TTY invocation fails cleanly with an error message.
if "$BM" interface </dev/null >/dev/null 2>"$TMP/notty.err"; then
  fail "interface succeeded without a terminal"
fi
grep -q 'requires a terminal' "$TMP/notty.err" || fail "missing terminal error: $(cat "$TMP/notty.err")"

# 3. Drive `backmux interface` inside a detached Backmux PTY.
"$BM" detach --name ui-test -- "$BM" interface >/dev/null || fail "detach ui-test failed"
"$BM" wait ui-test --match 'idle · no agent' --timeout 5000 >/dev/null || fail "welcome/status never appeared"

screen="$("$BM" peek ui-test)"
grep -q 'Backmux' <<<"$screen" || fail "welcome missing Backmux title: $screen"
grep -q '/ for commands' <<<"$screen" || fail "welcome missing tips: $screen"
grep -q '────────' <<<"$screen" || fail "missing horizontal rules: $screen"
grep -q 'idle · no agent' <<<"$screen" || fail "missing status line: $screen"

# 4. /help prints key table and available commands above the rules.
"$BM" send ui-test '/help' --enter || fail "send /help failed"
"$BM" wait ui-test --match 'Leave the interface' --timeout 5000 >/dev/null || fail "/help output missing"
screen="$("$BM" peek ui-test)"
grep -q 'Ctrl-J / Shift-Enter' <<<"$screen" || fail "/help missing Ctrl-J row: $screen"
grep -q 'Esc Esc' <<<"$screen" || fail "/help missing Esc Esc row: $screen"
grep -q '/help' <<<"$screen" || fail "/help missing /help row: $screen"
grep -q '/exit' <<<"$screen" || fail "/help missing /exit row: $screen"
grep -q '!<command>' <<<"$screen" || fail "/help missing !<command> row: $screen"

# 4b. !CMD runs a shell command and prints output (exit 0) and nonzero exit status.
"$BM" send ui-test '!echo bang-ok' --enter || fail "send !echo failed"
"$BM" wait ui-test --match 'bang-ok' --timeout 5000 >/dev/null || fail "!echo output missing"
"$BM" send ui-test '!echo bang-err >&2; exit 7' --enter || fail "send !exit 7 failed"
"$BM" wait ui-test --match 'exit status 7' --timeout 5000 >/dev/null || fail "nonzero exit status missing"
screen="$("$BM" peek ui-test)"
grep -q 'bang-ok' <<<"$screen" || fail "!echo stdout missing in peek: $screen"
grep -q 'bang-err' <<<"$screen" || fail "!exit stderr missing in peek: $screen"
grep -q 'exit status 7' <<<"$screen" || fail "exit status 7 missing in peek: $screen"

# 5. Plain text with no agent attached prints a notice instead of sending anywhere.
"$BM" send ui-test 'hello from test' --enter || fail "send plain text failed"
"$BM" wait ui-test --match 'No agent is attached' --timeout 5000 >/dev/null || fail "no-agent notice missing"
screen="$("$BM" peek ui-test)"
grep -q '> hello from test' <<<"$screen" || fail "user message echo missing: $screen"
grep -q 'No agent is attached' <<<"$screen" || fail "no-agent notice missing in peek: $screen"

# 6. Multi-line input with Ctrl-J and clear with Esc Esc.
"$BM" send ui-test --text 'line1' -k C-j --text 'line2' || fail "send multiline failed"
"$BM" wait ui-test --match 'line2' --timeout 5000 >/dev/null || fail "multiline input did not render"
"$BM" send ui-test -k Escape || fail "send first Esc failed"
sleep 0.1
"$BM" send ui-test -k Escape || fail "send second Esc failed"
"$BM" wait ui-test --idle 250 --timeout 2000 >/dev/null || true
screen="$("$BM" peek ui-test)"
if grep -q 'line2' <<<"$screen"; then
  fail "Esc Esc did not clear multiline input: $screen"
fi

# 7. Up arrow recalls previous input from history, then Esc Esc clears it.
"$BM" send ui-test -k Up || fail "send Up failed"
"$BM" wait ui-test --idle 250 --timeout 2000 >/dev/null || true
screen="$("$BM" peek ui-test)"
grep -q 'hello from test' <<<"$screen" || fail "Up arrow did not recall history: $screen"
"$BM" send ui-test -k Escape || fail "send first Esc after Up failed"
sleep 0.1
"$BM" send ui-test -k Escape || fail "send second Esc after Up failed"
"$BM" wait ui-test --idle 250 --timeout 2000 >/dev/null || true

# 8. /exit cleanly restores terminal and exits 0.
"$BM" send ui-test '/exit' --enter || fail "send /exit failed"
"$BM" wait ui-test --exit --timeout 5000 >/dev/null || fail "ui-test did not exit on /exit"
"$BM" info ui-test | grep -q 'exited (exit 0)' || fail "ui-test did not exit 0"

# 9. Ctrl-D on empty input cleanly exits 0.
"$BM" detach --name ui-eof -- "$BM" interface >/dev/null || fail "detach ui-eof failed"
"$BM" wait ui-eof --match 'idle · no agent' --timeout 5000 >/dev/null || fail "ui-eof did not start"
"$BM" send ui-eof -k C-d || fail "send C-d failed"
"$BM" wait ui-eof --exit --timeout 5000 >/dev/null || fail "ui-eof did not exit on C-d"
"$BM" info ui-eof | grep -q 'exited (exit 0)' || fail "ui-eof did not exit 0"

echo "test_interface: PASS"
