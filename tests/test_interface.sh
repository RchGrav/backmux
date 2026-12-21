#!/usr/bin/env bash
# Integration test for `backmux interface` (primary-screen UI shell).
set -euo pipefail
. "$(dirname "$0")/as_test_user.sh"

ROOT="$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)"
BM="${BACKMUX_TEST_BIN:-$ROOT/backmux-test}"

if [ ! -x "$BM" ]; then
  echo "test_interface: $BM not found; run 'make backmux-test' first" >&2
  exit 1
fi
BM="$(CDPATH= cd -- "$(dirname -- "$BM")" && pwd)/$(basename -- "$BM")"

TMP="$(mktemp -d "${TMPDIR:-/tmp}/backmux-interface-test.XXXXXX")"
WORK="$TMP/work"
mkdir -p "$WORK/.git" "$WORK/sub"
printf 'hello-from-alpha\n' >"$WORK/alpha-notes.txt"
printf 'beta-content\n' >"$WORK/sub/beta-spec.md"
printf 'ref: refs/heads/main\n' >"$WORK/.git/HEAD"
export HOME="$TMP"
export XDG_STATE_HOME="$TMP/.local/state"
export XDG_CONFIG_HOME="$TMP/.config"
printf '{"version":"test","agents":[]}\n' >"$TMP/registry.json"
export BACKMUX_ACP_REGISTRY_FILE="$TMP/registry.json"
export BACKMUX_TEST_HELP_READER=person
# !CMD must run the user's $SHELL, not bash.
export SHELL=/bin/sh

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
# Read the whole page first: grep -q quits early, and with pipefail a late write's SIGPIPE fails the check.
help_page="$("$BM" interface --help)"
grep -q 'Open the Backmux interface' <<<"$help_page" || fail "interface --help missing summary"

# 2. Non-TTY invocation fails cleanly with an error message.
if "$BM" interface </dev/null >/dev/null 2>"$TMP/notty.err"; then
  fail "interface succeeded without a terminal"
fi
grep -q 'requires a terminal' "$TMP/notty.err" || fail "missing terminal error: $(cat "$TMP/notty.err")"

# 3. Drive `backmux interface` inside a detached Backmux PTY. The first start
# runs first-run setup; Esc skips it and saves wizard skipped.
(cd "$WORK" && "$BM" detach --name ui-test --size 80 40 -e "PATH=/usr/bin:/bin" -- "$BM" interface >/dev/null) || fail "detach ui-test failed"
"$BM" wait ui-test --match 'idle · no agent' --timeout 5000 >/dev/null || fail "welcome/status never appeared"
"$BM" wait ui-test --match 'No agent harnesses found' --timeout 5000 >/dev/null \
  || fail "first start did not open first-run setup: $("$BM" screenshot ui-test)"
"$BM" send ui-test -k Escape || fail "send Esc to first-run setup failed"
"$BM" wait ui-test --match 'Setup skipped' --timeout 5000 >/dev/null || fail "Esc did not skip setup"
[ "$("$BM" config get wizard)" = skipped ] || fail "Esc did not save wizard skipped"

screen="$("$BM" screenshot ui-test)"
grep -q 'Backmux' <<<"$screen" || fail "welcome missing Backmux title: $screen"
grep -q '/help for interface help' <<<"$screen" || fail "welcome missing tips: $screen"
grep -q '────────' <<<"$screen" || fail "missing horizontal rules: $screen"
grep -q 'idle · no agent' <<<"$screen" || fail "missing status line: $screen"

# 4. /help prints key table and available commands above the rules (the pane
# is 40 rows, so the whole table stays on the screen).
"$BM" send ui-test '/help' --enter || fail "send /help failed"
"$BM" wait ui-test --match 'Leave the interface' --timeout 5000 >/dev/null || fail "/help output missing"
screen="$("$BM" screenshot ui-test)"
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
screen="$("$BM" screenshot ui-test)"
grep -q 'bang-ok' <<<"$screen" || fail "!echo stdout missing in screenshot: $screen"
grep -q 'bang-err' <<<"$screen" || fail "!exit stderr missing in screenshot: $screen"
grep -q 'exit status 7' <<<"$screen" || fail "exit status 7 missing in screenshot: $screen"

# 4b2. !CMD runs with $SHELL (SHELL=/bin/sh above): $0 names the shell.
"$BM" send ui-test '!echo "shell=$0"' --enter || fail "send !echo \$0 failed"
"$BM" wait ui-test --match 'shell=/bin/sh' --timeout 5000 >/dev/null || fail "!CMD did not run \$SHELL: $("$BM" screenshot ui-test)"

# 4c. /list runs the Backmux CLI command and shows the running ui-test process.
"$BM" send ui-test '/list' --enter || fail "send /list failed"
"$BM" wait ui-test --match 'ui-test' --timeout 5000 >/dev/null || fail "/list output missing ui-test"
screen="$("$BM" screenshot ui-test)"
grep -q 'ui-test' <<<"$screen" || fail "/list missing ui-test in screenshot: $screen"

# 4d. `/` opens the filtered command menu; Tab completes `/list` and closes the menu.
"$BM" send ui-test --text '/li' || fail "send /li failed"
"$BM" wait ui-test --match 'Backmux commands (' --timeout 5000 >/dev/null || fail "/ menu did not open"
screen="$("$BM" screenshot ui-test)"
grep -q 'List processes' <<<"$screen" || fail "/ menu missing List processes: $screen"
"$BM" send ui-test -k Tab || fail "send Tab in / menu failed"
"$BM" wait ui-test --idle 250 --timeout 2000 >/dev/null || true
screen="$("$BM" screenshot ui-test)"
grep -q '> /list' <<<"$screen" || fail "Tab did not complete /list: $screen"
if grep -q 'Backmux commands (' <<<"$screen"; then
  fail "/ menu stayed open after Tab: $screen"
fi
"$BM" send ui-test -k Enter || fail "send Enter after Tab completion failed"
"$BM" wait ui-test --idle 300 --timeout 2000 >/dev/null || true

# 4d2. The menu lists /wizard.
"$BM" send ui-test --text '/wi' || fail "send /wi failed"
"$BM" wait ui-test --match '/wizard' --timeout 2000 >/dev/null || fail "/ menu does not list /wizard: $("$BM" screenshot ui-test)"
"$BM" send ui-test -k C-u || fail "send C-u failed"
"$BM" wait ui-test --idle 250 --timeout 2000 >/dev/null || true

# 4e. `@` opens file completion (skipping .git); Tab inserts the relative path.
"$BM" send ui-test --text '!cat @alpha' || fail "send !cat @alpha failed"
"$BM" wait ui-test --match 'alpha-notes.txt' --timeout 5000 >/dev/null || fail "@ completion popup did not open"
screen="$("$BM" screenshot ui-test)"
grep -q 'Files (' <<<"$screen" || fail "@ completion header missing: $screen"
if grep -q '\.git' <<<"$screen"; then
  fail "@ completion leaked .git entry: $screen"
fi
"$BM" send ui-test -k Tab || fail "send Tab in @ completion failed"
"$BM" wait ui-test --idle 250 --timeout 2000 >/dev/null || true
screen="$("$BM" screenshot ui-test)"
grep -q '> !cat alpha-notes.txt' <<<"$screen" || fail "Tab did not insert relative path: $screen"
"$BM" send ui-test -k Enter || fail "send Enter after @ completion failed"
"$BM" wait ui-test --match 'hello-from-alpha' --timeout 5000 >/dev/null || fail "!cat alpha-notes.txt output missing"

# 5. Plain text with no agent attached prints a notice instead of sending anywhere.
"$BM" send ui-test 'hello from test' --enter || fail "send plain text failed"
"$BM" wait ui-test --match 'No agent is attached' --timeout 5000 >/dev/null || fail "no-agent notice missing"
screen="$("$BM" screenshot ui-test)"
grep -q '> hello from test' <<<"$screen" || fail "user message echo missing: $screen"
grep -q 'No agent is attached' <<<"$screen" || fail "no-agent notice missing in screenshot: $screen"

# 6. Multi-line input with Ctrl-J and clear with Esc Esc.
"$BM" send ui-test --text 'line1' -k C-j --text 'line2' || fail "send multiline failed"
"$BM" wait ui-test --match 'line2' --timeout 5000 >/dev/null || fail "multiline input did not render"
"$BM" send ui-test -k Escape || fail "send first Esc failed"
sleep 0.1
"$BM" send ui-test -k Escape || fail "send second Esc failed"
"$BM" wait ui-test --idle 250 --timeout 2000 >/dev/null || true
screen="$("$BM" screenshot ui-test)"
if grep -q 'line2' <<<"$screen"; then
  fail "Esc Esc did not clear multiline input: $screen"
fi

# 7. Up arrow recalls previous input from history, then Esc Esc clears it.
"$BM" send ui-test -k Up || fail "send Up failed"
"$BM" wait ui-test --idle 250 --timeout 2000 >/dev/null || true
screen="$("$BM" screenshot ui-test)"
grep -q 'hello from test' <<<"$screen" || fail "Up arrow did not recall history: $screen"
"$BM" send ui-test -k Escape || fail "send first Esc after Up failed"
sleep 0.1
"$BM" send ui-test -k Escape || fail "send second Esc after Up failed"
"$BM" wait ui-test --idle 250 --timeout 2000 >/dev/null || true

# 7b. /attach takes the terminal: the attached pane's text shows, Ctrl-Space ]
# detaches, and the interface draws its rules and status line again.
"$BM" detach --name ui-cat -- cat >/dev/null || fail "detach ui-cat failed"
"$BM" send ui-test '/attach ui-cat' --enter || fail "send /attach failed"
"$BM" wait ui-test --idle 400 --timeout 5000 >/dev/null || true
"$BM" send ui-test 'through-the-attach' --enter || fail "send text through attach failed"
"$BM" wait ui-cat --match 'through-the-attach' --timeout 5000 >/dev/null || fail "text did not reach the attached cat"
"$BM" send ui-test -k C-Space --text ']' || fail "send detach keys failed"
"$BM" wait ui-test --match 'idle · no agent' --timeout 5000 >/dev/null || fail "interface did not return after detach: $("$BM" screenshot ui-test)"
"$BM" wait ui-test --idle 300 --timeout 2000 >/dev/null || true
screen="$("$BM" screenshot ui-test)"
[ "$(grep -c '────────' <<<"$screen")" -ge 2 ] || fail "rules missing after /attach: $screen"
grep -q 'idle · no agent' <<<"$screen" || fail "status line missing after /attach: $screen"
grep -q '> /attach ui-cat' <<<"$screen" || fail "/attach echo missing: $screen"
"$BM" info ui-test | grep -q 'running' || fail "interface ended during /attach"

# 7c. Ctrl-C during /tail ends the tail, not the interface.
"$BM" send ui-test '/tail ui-cat' --enter || fail "send /tail failed"
"$BM" wait ui-test --idle 400 --timeout 5000 >/dev/null || true
"$BM" send ui-test -k C-c || fail "send C-c to /tail failed"
"$BM" wait ui-test --match 'idle · no agent' --timeout 5000 >/dev/null || fail "interface did not return after /tail: $("$BM" screenshot ui-test)"
"$BM" info ui-test | grep -q 'running' || fail "Ctrl-C ended the interface"
"$BM" end ui-cat >/dev/null 2>&1 || true

# 8. /exit cleanly restores terminal and exits 0.
"$BM" send ui-test '/exit' --enter || fail "send /exit failed"
"$BM" wait ui-test --exit --timeout 5000 >/dev/null || fail "ui-test did not exit on /exit"
"$BM" info ui-test | grep -q 'exited (exit 0)' || fail "ui-test did not exit 0"

# 9. Ctrl-D on empty input shows exit hint on first press and exits 0 on double press within 800ms.
"$BM" detach --name ui-eof -- "$BM" interface >/dev/null || fail "detach ui-eof failed"
"$BM" wait ui-eof --match 'idle · no agent' --timeout 5000 >/dev/null || fail "ui-eof did not start"
"$BM" send ui-eof -k C-d || fail "send first C-d failed"
"$BM" wait ui-eof --match 'Press Ctrl-D again to exit' --timeout 2000 >/dev/null || fail "first C-d did not show hint"
# Send two Ctrl-D presses in one command so the 800ms window is never exceeded by a wait round trip.
"$BM" send ui-eof -k C-d -k C-d || fail "send double C-d failed"
"$BM" wait ui-eof --exit --timeout 5000 >/dev/null || fail "ui-eof did not exit on double C-d"
"$BM" info ui-eof | grep -q 'exited (exit 0)' || fail "ui-eof did not exit 0"

# 10. The offer does not return after a skip; /wizard runs the wizard. It
# lists a harness program found on PATH (a fake claude) as installed, and the
# no-agents answer, a chat name, and the defaults are saved with config set.
mkdir -p "$TMP/fakebin"
printf '#!/bin/sh\nexit 0\n' >"$TMP/fakebin/claude"
chmod +x "$TMP/fakebin/claude"
"$BM" detach --name ui-wz -e "PATH=$TMP/fakebin:/usr/bin:/bin" -e USER=wzuser -- "$BM" interface >/dev/null \
  || fail "detach ui-wz failed"
"$BM" wait ui-wz --match 'idle · no agent' --timeout 5000 >/dev/null || fail "ui-wz did not start"
"$BM" wait ui-wz --idle 300 --timeout 2000 >/dev/null || true
if "$BM" screenshot ui-wz | grep -q 'First run'; then
  fail "the offer returned after a skip: $("$BM" screenshot ui-wz)"
fi
"$BM" send ui-wz '/wizard' --enter || fail "send /wizard failed"
"$BM" wait ui-wz --match 'Set up Backmux · Step 1 of 6' --timeout 5000 >/dev/null || fail "/wizard did not open: $("$BM" screenshot ui-wz)"
screen="$("$BM" screenshot ui-wz)"
grep -q 'Installed        Claude Code' <<<"$screen" || fail "fake claude not listed as installed: $screen"
grep -q 'Not found        ' <<<"$screen" || fail "missing harnesses not listed: $screen"
"$BM" send ui-wz -k Enter || fail "send Enter on step 1 failed"
"$BM" wait ui-wz --match 'Step 2 of 6' --timeout 3000 >/dev/null || fail "step 2 missing"
"$BM" send ui-wz -k Down -k Enter || fail "choose no agents failed"
"$BM" wait ui-wz --match 'Chat name        wzuser' --timeout 3000 >/dev/null || fail "chat name did not default to \$USER: $("$BM" screenshot ui-wz)"
"$BM" send ui-wz -k BSpace -k BSpace -k BSpace -k BSpace -k BSpace -k BSpace --text 'wiz-name' -k Enter \
  || fail "type chat name failed"
"$BM" wait ui-wz --match 'Step 4 of 5' --timeout 3000 >/dev/null || fail "step 4 missing: $("$BM" screenshot ui-wz)"
"$BM" send ui-wz -k Enter || fail "choose Later failed"
"$BM" wait ui-wz --match 'Step 5 of 5' --timeout 3000 >/dev/null || fail "step 5 missing"
"$BM" send ui-wz -k Enter || fail "choose the shell failed"
"$BM" wait ui-wz --match 'Summary' --timeout 3000 >/dev/null || fail "summary missing"
screen="$("$BM" screenshot ui-wz)"
grep -q 'Agent features   off (no agents)' <<<"$screen" || fail "summary missing agent features: $screen"
grep -q 'Chat name        wiz-name' <<<"$screen" || fail "summary missing chat name: $screen"
grep -q 'Start with       the shell (panes)' <<<"$screen" || fail "summary missing start with: $screen"
"$BM" send ui-wz -k Escape || fail "send Esc on the summary failed"
"$BM" wait ui-wz --match 'Step 5 of 5' --timeout 3000 >/dev/null || fail "Esc on the summary did not go back"
"$BM" send ui-wz -k Enter || fail "send Enter on step 5 failed"
"$BM" wait ui-wz --match 'Summary' --timeout 3000 >/dev/null || fail "summary missing after back"
"$BM" send ui-wz -k Enter || fail "send Enter to save failed"
"$BM" wait ui-wz --match 'Setup saved' --timeout 5000 >/dev/null || fail "save failed: $("$BM" screenshot ui-wz)"
[ "$("$BM" config get agent-features)" = off ] || fail "agent-features not off"
[ "$("$BM" config get chat-name)" = wiz-name ] || fail "chat-name not saved"
[ "$("$BM" config get start)" = shell ] || fail "start not saved"
[ "$("$BM" config get wizard)" = done ] || fail "wizard not done"
"$BM" wait ui-wz --match 'idle · no agents' --timeout 3000 >/dev/null || fail "status line does not say no agents"
"$BM" send ui-wz --text '/mc' || fail "send /mc failed"
"$BM" wait ui-wz --idle 250 --timeout 2000 >/dev/null || true
if "$BM" screenshot ui-wz | grep -q '/mcp'; then
  fail "the menu lists /mcp with agent features off: $("$BM" screenshot ui-wz)"
fi
"$BM" send ui-wz -k C-u || fail "send C-u failed"
# A hidden command typed whole runs as typed: the notice, never /wizard, whose
# description mentions agents.
"$BM" send ui-wz --text '/agent' || fail "send /agent failed"
"$BM" wait ui-wz --idle 250 --timeout 2000 >/dev/null || true
"$BM" send ui-wz -k Enter || fail "send Enter after /agent failed"
"$BM" wait ui-wz --match '/agent is an agent command, and agent features are off' --timeout 3000 >/dev/null \
  || fail "/agent then Enter did not give the agents-off notice: $("$BM" screenshot ui-wz)"
if "$BM" screenshot ui-wz | grep -q 'Set up Backmux · Step 1'; then
  fail "/agent then Enter opened the wizard: $("$BM" screenshot ui-wz)"
fi
"$BM" send ui-wz 'hello agents' --enter || fail "send plain text failed"
"$BM" wait ui-wz --match 'Agent features are off' --timeout 3000 >/dev/null || fail "agents-off notice missing"
"$BM" send ui-wz '/exit' --enter || fail "send /exit to ui-wz failed"
"$BM" wait ui-wz --exit --timeout 5000 >/dev/null || fail "ui-wz did not exit"

# 11. start config key and bare backmux with start=interface on a TTY.
if "$BM" config set start bogus >/dev/null 2>&1; then
  fail "config set start bogus should fail"
fi
"$BM" config set start interface >/dev/null || fail "config set start interface failed"
[ "$("$BM" config get start)" = interface ] || fail "config get start != interface"
"$BM" config set start shell >/dev/null || fail "config set start shell failed"
[ "$("$BM" config get start)" = shell ] || fail "config get start != shell"
"$BM" config set start interface >/dev/null || fail "config set start interface (2) failed"
"$BM" detach --name ui-bare --size 100 30 -- env -u BACKMUX_ID "$BM" >/dev/null || fail "detach ui-bare failed"
"$BM" wait ui-bare --match 'idle ·' --timeout 5000 >/dev/null || fail "bare backmux did not open interface: $("$BM" screenshot ui-bare)"
screen="$("$BM" screenshot ui-bare)"
grep -q '─' <<<"$screen" || fail "bare backmux interface missing rules: $screen"
grep -q 'Backmux ' <<<"$screen" || fail "bare backmux interface missing welcome line: $screen"
"$BM" end ui-bare >/dev/null || fail "end ui-bare failed"

# 12. Ctrl-Space / opens a new backmux interface pane from plain attach and
#     from a Backmux terminal, inheriting the active pane's working directory
#     and following prefix Enter placement (A, D, B, C), and Ctrl-Space ? fits 80x24.
"$BM" config set start shell >/dev/null || fail "config set start shell failed"
"$BM" config set wizard skipped >/dev/null || fail "config set wizard skipped failed"
"$BM" detach --name ui-src -- /bin/sh -c "cd \"$WORK\" && echo SRC_READY && exec sleep 60" >/dev/null \
  || fail "detach ui-src failed"
"$BM" wait ui-src --match 'SRC_READY' --timeout 5000 >/dev/null || fail "ui-src did not start"
"$BM" detach --name ui-attach --size 120 30 -- env -u BACKMUX_ID "$BM" attach ui-src >/dev/null \
  || fail "detach ui-attach failed"
"$BM" wait ui-attach --match 'SRC_READY' --timeout 5000 >/dev/null || fail "ui-attach did not attach"
"$BM" send ui-attach -k C-Space -k '/' || fail "send Ctrl-Space / to plain attach failed"
"$BM" wait ui-attach --match 'Launch Agent' --timeout 5000 >/dev/null \
  || fail "Ctrl-Space / from plain attach did not open launcher: $("$BM" screenshot ui-attach)"
"$BM" send ui-attach -k i || fail "send i fallback from launcher failed"
"$BM" wait ui-attach --match 'idle ·' --timeout 5000 >/dev/null \
  || fail "launcher i fallback did not open interface: $("$BM" screenshot ui-attach)"
screen="$("$BM" screenshot ui-attach)"
grep -q '1D' <<<"$screen" || fail "Ctrl-Space / pane did not land in quad 1D: $screen"
grep -q 'Backmux ' <<<"$screen" || fail "Ctrl-Space / interface missing welcome line: $screen"
# The interface prints the resolved folder (/private/var on macOS) and may wrap it.
work_real="$(cd "$WORK" && pwd -P)"
flat="${screen//$'\n'/}"; flat="${flat//│/}"; flat="${flat//┃/}"; flat="${flat// /}"
[[ "$flat" == *"$work_real"* ]] || fail "Ctrl-Space / interface did not inherit cwd $work_real: $screen"
# The new interface pane has focus: /help renders and /exit closes it.
"$BM" send ui-attach '/help' --enter || fail "send /help to new interface pane failed"
"$BM" wait ui-attach --match 'Leave the interface' --timeout 5000 >/dev/null \
  || fail "new interface pane did not receive /help: $("$BM" screenshot ui-attach)"
"$BM" send ui-attach '/exit' --enter || fail "send /exit to new interface pane failed"
"$BM" wait ui-attach --idle 300 --timeout 3000 >/dev/null || true
if "$BM" screenshot ui-attach | grep -q '1D'; then
  fail "interface pane remained after /exit: $("$BM" screenshot ui-attach)"
fi
"$BM" end ui-attach ui-src >/dev/null 2>&1 || true

# In a Backmux terminal at 80x24: Ctrl-Space ? shows both / and the bottom line
# without clipping, and two Ctrl-Space / presses place panes at 1D then 1B.
"$BM" detach --name ui-mux --size 80 24 -- env -u BACKMUX_ID "$BM" shell -- /bin/sh -c "cd \"$WORK\" && echo MUX_READY && exec sleep 60" >/dev/null \
  || fail "detach ui-mux failed"
"$BM" wait ui-mux --match 'MUX_READY' --timeout 5000 >/dev/null || fail "ui-mux did not start"
"$BM" send ui-mux -k C-Space -k '?' || fail "send Ctrl-Space ? failed"
"$BM" wait ui-mux --match 'Keys after Ctrl-Space' --timeout 5000 >/dev/null || fail "help overlay did not open"
help_screen="$("$BM" screenshot ui-mux)"
grep -Eq '/ +Open the Native Agent Launcher' <<<"$help_screen" || fail "80x24 help overlay missing launcher key: $help_screen"
grep -q 'Apply tmux layout' <<<"$help_screen" || fail "80x24 help overlay clipped bottom line: $help_screen"
"$BM" send ui-mux -k Escape || fail "dismiss help failed"
# Hide chat so the right panes are unobstructed.
"$BM" send ui-mux -k C-Space -k c || fail "focus chat failed"
"$BM" send ui-mux -k Escape || fail "hide chat failed"
"$BM" send ui-mux -k C-Space -k '/' || fail "send first Ctrl-Space / in mux failed"
"$BM" wait ui-mux --match 'Launch Agent' --timeout 5000 >/dev/null || fail "first Ctrl-Space / did not open launcher"
"$BM" send ui-mux -k i || fail "send first i fallback failed"
"$BM" wait ui-mux --match '1D' --timeout 5000 >/dev/null || fail "first Ctrl-Space / did not open 1D: $("$BM" screenshot ui-mux)"
"$BM" wait ui-mux --match 'idle ·' --timeout 5000 >/dev/null || fail "first Ctrl-Space / missing interface status: $("$BM" screenshot ui-mux)"
"$BM" send ui-mux -k C-Space -k '/' || fail "send second Ctrl-Space / in mux failed"
"$BM" wait ui-mux --match 'Launch Agent' --timeout 5000 >/dev/null || fail "second Ctrl-Space / did not open launcher"
"$BM" send ui-mux -k i || fail "send second i fallback failed"
"$BM" wait ui-mux --match '1B' --timeout 5000 >/dev/null || fail "second Ctrl-Space / did not open 1B: $("$BM" screenshot ui-mux)"
"$BM" end ui-mux >/dev/null 2>&1 || true

# Under BACKMUX_CONSOLE_TRANSPORT=fifo, ACP broker commands refuse to start or attach.
if BACKMUX_CONSOLE_TRANSPORT=fifo "$BM" acp --serve -- /bin/true 2>"$TMP/fifo-acp.err"; then
  fail "acp --serve succeeded under BACKMUX_CONSOLE_TRANSPORT=fifo"
fi
grep -qF 'sockets are unavailable, so no ACP broker can start' "$TMP/fifo-acp.err" \
  || fail "unexpected acp --serve FIFO error: $(cat "$TMP/fifo-acp.err")"

echo "test_interface: PASS"
