#!/usr/bin/env bash
# Integration test for the diff panel of `backmux interface`. The prompt
# "edit" makes the fake agent (tests/fake_acp_agent.py) send two edit tool
# calls with ACP diff content: src/app.py changed twice and notes.md
# created. Ctrl-G opens the panel at 120x30 (list beside the diff) and at
# 80x24 (list above the diff); Esc closes it. No real agent starts.
set -euo pipefail
. "$(dirname "$0")/as_test_user.sh"

if [ "${BACKMUX_CONSOLE_TRANSPORT:-}" = fifo ]; then
  echo "test_interface_diff: SKIP (ACP broker requires Unix sockets; BACKMUX_CONSOLE_TRANSPORT=fifo)"
  exit 0
fi

ROOT="$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)"
BM="${BACKMUX_TEST_BIN:-$ROOT/backmux-test}"

if [ ! -x "$BM" ]; then
  echo "test_interface_diff: $BM not found; run 'make backmux-test' first" >&2
  exit 1
fi
BM="$(CDPATH= cd -- "$(dirname -- "$BM")" && pwd)/$(basename -- "$BM")"
FAKE="$ROOT/tests/fake_acp_agent.py"

TMP="$(mktemp -d "${TMPDIR:-/tmp}/backmux-diff-test.XXXXXX")"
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
  echo "test_interface_diff: FAIL: $*" >&2
  exit 1
}

# expect PANE TEXT: waits for TEXT on PANE's screen.
expect() {
  "$BM" wait "$1" --match "$2" --timeout 8000 >/dev/null || fail "$1 never showed '$2': $("$BM" screenshot "$1")"
}

# has SCREEN REGEX WHAT: fails unless SCREEN has a line that matches REGEX.
has() {
  grep -Eq -- "$2" <<<"$1" || fail "$3 missing: $1"
}

"$BM" config set wizard skipped >/dev/null || fail "config set wizard failed"

# 1. /diff before any change prints the message.
"$BM" detach --name ui-wide --size 120 36 -- "$BM" interface >/dev/null || fail "detach ui-wide failed"
expect ui-wide 'idle · no agent'
"$BM" send ui-wide '/diff' --enter || fail "send /diff failed"
expect ui-wide 'No changes in this session yet.'

# 2. The edit turn; the transcript shows each diff's counts.
"$BM" send ui-wide "/agent fake -- python3 $FAKE" --enter || fail "send /agent failed"
expect ui-wide 'idle · controller'
"$BM" send ui-wide 'edit' --enter || fail "send edit failed"
expect ui-wide 'Edited two files.'
screen="$("$BM" screenshot ui-wide)"
has "$screen" '⎿ \+1 −1 src/app.py' "first edit's counts"
has "$screen" '⎿ \+2 −1 src/app.py' "second edit's counts"
has "$screen" '⎿ \+3 −0 notes.md' "new file's counts"

# 3. Ctrl-G at 120x30: the list beside the diff, with the net counts.
"$BM" send ui-wide -k C-g || fail "send C-g failed"
expect ui-wide 'Diff · 2 files · +6 −2'
screen="$("$BM" screenshot ui-wide)"
has "$screen" '^ +▸ src/app.py +\+3 −2 │ @@ -1,13 \+1,14 @@' "selected file beside the hunk header"
has "$screen" '^ +notes.md +\+3 −0 │' "second file"
has "$screen" '│  4    −     name = "world"' "removed line with its old number"
has "$screen" '│     4 \+     name = "Backmux"' "added line with its new number"
has "$screen" '│  9 10   def helper' "context line with both numbers"

"$BM" send ui-wide b
expect ui-wide 'Before · 2 files'
expect ui-wide 'name = "world"'
"$BM" send ui-wide a
expect ui-wide 'After · 2 files'
expect ui-wide 'name = "Backmux"'
"$BM" send ui-wide d -k Tab
expect ui-wide 'Diff · 2 files'

# 4. Down selects notes.md, a new file.
"$BM" send ui-wide -k Down || fail "send Down failed"
expect ui-wide '▸ notes.md'
screen="$("$BM" screenshot ui-wide)"
has "$screen" '│ @@ -0,0 \+1,3 @@' "new file's hunk header"
has "$screen" '│   1 \+ # Notes' "new file's first line"

# 5. Esc closes the panel; the input rules and the status line are intact.
"$BM" send ui-wide -k Escape || fail "send Esc failed"
"$BM" wait ui-wide --idle 300 --timeout 5000 >/dev/null || true
screen="$("$BM" screenshot ui-wide)"
grep -q 'Diff · ' <<<"$screen" && fail "panel still shown after Esc: $screen"
[ "$(grep -c '^────' <<<"$screen")" -eq 2 ] || fail "expected two input rules: $screen"
has "$screen" '^> *$' "empty input line"
has "$screen" '^idle · controller .*fake · direct · opus' "status line"

# 6. At 80x24 a watching pane replays the session; the list is above the diff.
"$BM" detach --name ui-narrow --size 80 24 -- "$BM" interface >/dev/null || fail "detach ui-narrow failed"
expect ui-narrow 'idle · no agent'
"$BM" send ui-narrow '/changes' --enter
expect ui-narrow '▸ fake'
"$BM" send ui-narrow -k Enter
expect ui-narrow 'Diff · 2 files'
expect ui-narrow 'idle · no agent'
"$BM" send ui-narrow -k Backspace
expect ui-narrow '▸ fake'
"$BM" send ui-narrow -k Escape
"$BM" wait ui-narrow --idle 200 --timeout 3000 >/dev/null
broker_id="$("$BM" list 2>/dev/null | awk '$3 == "Service" && /Running/ { print $1; exit }')"
[ -n "$broker_id" ] || fail "fake broker missing for ui-narrow"
"$BM" send ui-narrow "/agent $broker_id" --enter || fail "send /agent to ui-narrow failed"
expect ui-narrow 'idle · read-only'
expect ui-narrow 'Edited two files.'
"$BM" send ui-narrow -k C-g || fail "send C-g to ui-narrow failed"
expect ui-narrow 'Diff · 2 files · +6 −2'
screen="$("$BM" screenshot ui-narrow)"
has "$screen" '^ +▸ src/app.py +\+3 −2$' "selected file on its own row"
has "$screen" '^ +notes.md +\+3 −0$' "second file on its own row"
has "$screen" '^ +@@ -1,13 \+1,14 @@' "hunk header below the list"
has "$screen" '^ +4    −     name = "world"' "removed line"
"$BM" send ui-narrow -k Down || fail "send Down to ui-narrow failed"
expect ui-narrow '▸ notes.md'
"$BM" send ui-narrow -k C-g || fail "send C-g to close failed"
"$BM" wait ui-narrow --idle 300 --timeout 5000 >/dev/null || true
screen="$("$BM" screenshot ui-narrow)"
grep -q 'Diff · ' <<<"$screen" && fail "panel still shown after Ctrl-G: $screen"
[ "$(grep -c '^────' <<<"$screen")" -eq 2 ] || fail "expected two input rules: $screen"
has "$screen" '^idle · read-only' "status line"

# 7. Preview protocol patches and metadata survive a clear and reopening.
mkdir "$TMP/preview"
cd "$TMP/preview"
"$BM" acp --serve --name preview -- python3 "$ROOT/tests/fake_acp_v2.py" >/dev/null
"$BM" detach --name ui-preview --size 92 24 -- "$BM" interface -r preview >/dev/null
expect ui-preview 'idle · controller'
"$BM" send ui-preview changes --enter
expect ui-preview 'changes.'
"$BM" send ui-preview -k C-g
expect ui-preview 'Diff · 4 files · Known lines +2 −1'
expect ui-preview '@@ -11,2 +11,3 @@'
"$BM" send ui-preview -k Down
expect ui-preview 'Moved from old.svg · No text patch'
"$BM" send ui-preview -k Escape
"$BM" send ui-preview /resume --enter
expect ui-preview 'Resume session'
"$BM" send ui-preview -k Tab
expect ui-preview '> changes'
screen="$("$BM" screenshot ui-preview)"
has "$screen" '^ +Final changes\.$' "the revised reply in the preview"
grep -q 'draftchanges' <<<"$screen" && fail "preview shows the draft: $screen"
"$BM" send ui-preview -k Escape
"$BM" send ui-preview /clear --enter
expect ui-preview 'Started a new session'
"$BM" send ui-preview /changes --enter
expect ui-preview 'earlier'
"$BM" send ui-preview -k Enter
expect ui-preview 'No file changes reported'
"$BM" send ui-preview -k Down -k Enter
expect ui-preview 'Diff · 4 files'
expect ui-preview 'new_value = 1'

# Resize a wrapped single-file review while scrolled to its end.
mkdir "$TMP/long"
cd "$TMP/long"
"$BM" acp --serve --name long-review -- python3 "$ROOT/tests/fake_acp_v2.py" >/dev/null
"$BM" detach --name review --size 44 16 -- "$BM" interface -r long-review >/dev/null
expect review 'idle · controller'
"$BM" send review 'long review' --enter
expect review 'long review.'
"$BM" send review -k C-g
expect review 'row-000'
"$BM" send review -k End
expect review 'row-099'
"$BM" resize review 90 30
expect review '100%)'
"$BM" send review -k Up
expect review '100 of 101'
"$BM" send review --mouse scroll-up,20,12
expect review '97 of 101'
echo "test_interface_diff: PASS"
