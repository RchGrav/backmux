#!/usr/bin/env bash
# Integration tests for `backmux interface` keyboard shortcuts & editing UX
# at both 80x24 and 120x40: readline editing (Ctrl-K/U/W/Y/Alt-Y/Alt-B/F/D/
# Ctrl-_/Ctrl-P/N), \+Enter, Ctrl-S stash/restore, ? shortcut panel, Ctrl-L
# redraw, per-folder history persistence (0600) + Ctrl-R reverse search,
# queued prompt Up pull-back & Esc send-next, and Ctrl-Z suspend + fg resume.
set -euo pipefail
. "$(dirname "$0")/as_test_user.sh"

if [ "${BACKMUX_CONSOLE_TRANSPORT:-}" = fifo ]; then
  echo "test_interface_keys: SKIP (ACP broker requires Unix sockets; BACKMUX_CONSOLE_TRANSPORT=fifo)"
  exit 0
fi

ROOT="$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)"
BM="${BACKMUX_TEST_BIN:-$ROOT/backmux-test}"
[ -x "$BM" ] || { echo "test_interface_keys: $BM not found" >&2; exit 1; }
BM="$(CDPATH= cd -- "$(dirname -- "$BM")" && pwd)/$(basename -- "$BM")"
FAKE="$ROOT/tests/fake_acp_agent.py"

TMP="$(mktemp -d "${TMPDIR:-/tmp}/backmux-if-keys.XXXXXX")"
mkdir -p "$TMP/bin"
printf '{"version":"test","agents":[]}\n' >"$TMP/registry.json"
cat >"$TMP/bin/agy" <<'EOF'
#!/usr/bin/env python3
import os, sys
if len(sys.argv) < 2 or sys.argv[1] != "acp":
    sys.exit(2)
sys.argv = [sys.argv[0]] + sys.argv[2:]
EOF
cat "$FAKE" >>"$TMP/bin/agy"
chmod +x "$TMP/bin/agy"

export HOME="$TMP"
export XDG_STATE_HOME="$TMP/.local/state"
export XDG_CONFIG_HOME="$TMP/.config"
export BACKMUX_ACP_REGISTRY_FILE="$TMP/registry.json"
export PATH="$TMP/bin:$PATH"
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
  echo "test_interface_keys: FAIL: $*" >&2
  exit 1
}

expect() {
  "$BM" wait "$1" --match "$2" --timeout 8000 >/dev/null ||
    fail "$1 never showed '$2': $("$BM" screenshot "$1")"
}

file_mode() {
  python3 -c 'import os,sys; print(oct(os.stat(sys.argv[1]).st_mode & 0o777))' "$1"
}

"$BM" config set wizard done >/dev/null
"$BM" config set chat-name tester >/dev/null
"$BM" config set default-agent antigravity-acp >/dev/null
"$BM" config set default-policy default >/dev/null

run_matrix() {
  local cols="$1" rows="$2" tag="k${1}x${2}"
  local wdir="$TMP/work_${tag}"
  local other="$TMP/other_${tag}"
  mkdir -p "$wdir" "$other"

  # 1. Launch interface in wdir and verify readline editing, \+Enter, Ctrl-S,
  #    ? shortcut panel, Ctrl-L redraw, and queued-prompt Up pull-back.
  (cd "$wdir" && "$BM" detach --name "${tag}-1" --size "$cols" "$rows" -- "$BM" interface >/dev/null)
  expect "${tag}-1" 'idle · controller'

  # 1a. ? on empty input toggles shortcuts panel; ? and Esc close it; ? on non-empty types '?'.
  "$BM" send "${tag}-1" --text "?"
  expect "${tag}-1" 'Keyboard shortcuts'
  expect "${tag}-1" 'Ctrl-K'
  expect "${tag}-1" 'Ctrl-R'
  "$BM" send "${tag}-1" --text "?"
  "$BM" wait "${tag}-1" --idle 200 --timeout 2000 >/dev/null
  if "$BM" screenshot "${tag}-1" | grep -q 'Keyboard shortcuts'; then
    fail "($tag) second ? did not close shortcuts panel"
  fi
  "$BM" send "${tag}-1" --text "?"
  expect "${tag}-1" 'Keyboard shortcuts'
  "$BM" send "${tag}-1" -k Esc
  "$BM" wait "${tag}-1" --idle 200 --timeout 2000 >/dev/null
  if "$BM" screenshot "${tag}-1" | grep -q 'Keyboard shortcuts'; then
    fail "($tag) Esc did not close shortcuts panel"
  fi
  "$BM" send "${tag}-1" --text "why?"
  expect "${tag}-1" '> why?'
  "$BM" send "${tag}-1" -k C-c

  # 1b. Readline line editing: Ctrl-K, Ctrl-U (current line only), Ctrl-W,
  #     Ctrl-Y, Alt-Y, Alt-B, Alt-F, Alt-D, Ctrl-_ (0x1f) undo.
  "$BM" send "${tag}-1" --text "one two three"
  expect "${tag}-1" '> one two three'
  "$BM" send "${tag}-1" -k C-w
  "$BM" wait "${tag}-1" --idle 200 --timeout 2000 >/dev/null
  "$BM" screenshot "${tag}-1" | grep -q '> one two$' || fail "($tag) Ctrl-W failed: $("$BM" screenshot "${tag}-1")"
  "$BM" send "${tag}-1" --text $'\x1bb'
  "$BM" send "${tag}-1" --text $'\x1bd'
  "$BM" wait "${tag}-1" --idle 200 --timeout 2000 >/dev/null
  "$BM" screenshot "${tag}-1" | grep -q '> one$' || fail "($tag) Alt-B/Alt-D failed: $("$BM" screenshot "${tag}-1")"
  # Ctrl-Y yanks "two", Alt-Y cycles to "three".
  "$BM" send "${tag}-1" -k C-y
  "$BM" wait "${tag}-1" --idle 200 --timeout 2000 >/dev/null
  "$BM" screenshot "${tag}-1" | grep -q '> one two$' || fail "($tag) Ctrl-Y failed: $("$BM" screenshot "${tag}-1")"
  "$BM" send "${tag}-1" --text $'\x1by'
  "$BM" wait "${tag}-1" --idle 200 --timeout 2000 >/dev/null
  "$BM" screenshot "${tag}-1" | grep -q '> one three$' || fail "($tag) Alt-Y failed: $("$BM" screenshot "${tag}-1")"
  # Ctrl-_ (0x1f) undoes Alt-Y back to "one two ".
  "$BM" send "${tag}-1" --text $'\x1f'
  "$BM" wait "${tag}-1" --idle 200 --timeout 2000 >/dev/null
  "$BM" screenshot "${tag}-1" | grep -q '> one two$' || fail "($tag) Ctrl-_ undo failed: $("$BM" screenshot "${tag}-1")"
  # Ctrl-A then Alt-F then Ctrl-K kills " two ".
  "$BM" send "${tag}-1" -k C-a --text $'\x1bf' -k C-k
  "$BM" wait "${tag}-1" --idle 200 --timeout 2000 >/dev/null
  "$BM" screenshot "${tag}-1" | grep -q '> one$' || fail "($tag) Ctrl-A/Alt-F/Ctrl-K failed: $("$BM" screenshot "${tag}-1")"
  "$BM" send "${tag}-1" -k C-c

  # 1c. Backslash + Enter inserts newline; Ctrl-U kills only current line.
  "$BM" send "${tag}-1" --text 'first\' -k Enter --text 'second'
  expect "${tag}-1" '> first'
  expect "${tag}-1" '  second'
  "$BM" send "${tag}-1" -k C-u
  "$BM" wait "${tag}-1" --idle 200 --timeout 2000 >/dev/null
  "$BM" screenshot "${tag}-1" | grep -q '> first' || fail "($tag) Ctrl-U cleared line 0 instead of current line"
  if "$BM" screenshot "${tag}-1" | grep -q '  second'; then
    fail "($tag) Ctrl-U did not kill line 1"
  fi
  "$BM" send "${tag}-1" -k C-c

  # 1d. Ctrl-S stashes non-empty input and restores on empty input.
  "$BM" send "${tag}-1" --text "stashed prompt" -k C-s
  expect "${tag}-1" 'Prompt stashed'
  if "$BM" screenshot "${tag}-1" | grep -q '> stashed prompt'; then
    fail "($tag) Ctrl-S did not clear input"
  fi
  "$BM" send "${tag}-1" -k C-s
  expect "${tag}-1" '> stashed prompt'

  # 1e. Ctrl-L cleanly redraws without losing input.
  "$BM" send "${tag}-1" -k C-l
  expect "${tag}-1" '> stashed prompt'
  "$BM" send "${tag}-1" -k C-c

  # 1f. Submit prompts from two windows in the same folder.
  "$BM" send "${tag}-1" "alpha history ${tag}" --enter
  expect "${tag}-1" "Fake reply to alpha history ${tag}."
  # A second window starts with alpha in its snapshot. Its prompt must survive
  # the first window's later submissions without appending alpha twice.
  (cd "$wdir" && "$BM" detach --name "${tag}-peer" --size "$cols" "$rows" -- "$BM" interface >/dev/null)
  expect "${tag}-peer" 'idle · controller'
  "$BM" send "${tag}-peer" "slow request" --enter
  expect "${tag}-peer" 'running · controller'
  # Ctrl-Enter sends additional input while a turn is active.
  "$BM" send "${tag}-peer" --text "peer history ${tag}" --text $'\x1b[13;5u'
  expect "${tag}-peer" "Fake reply to peer history ${tag}."
  "$BM" send "${tag}-peer" '/exit' --enter
  "$BM" wait "${tag}-peer" --exit --timeout 5000 >/dev/null || fail "($tag) peer did not exit"
  "$BM" send "${tag}-1" "beta history ${tag}" --enter
  expect "${tag}-1" "Fake reply to beta history ${tag}."

  # 1g. Queued prompt UX: send while slow turn runs, Up pulls back to edit,
  #     re-queue, Esc interrupts and sends queued prompt next.
  "$BM" send "${tag}-1" "slow question" --enter
  expect "${tag}-1" 'running · controller'
  "$BM" send "${tag}-1" "queued draft" --enter
  expect "${tag}-1" 'queued draft (queued'
  "$BM" send "${tag}-1" -k Up
  expect "${tag}-1" '> queued draft'
  "$BM" send "${tag}-1" --text " edited" --enter
  expect "${tag}-1" 'queued draft edited (queued'
  "$BM" send "${tag}-1" -k Esc
  expect "${tag}-1" 'Interrupted.'
  expect "${tag}-1" "Fake reply to queued draft edited."
  expect "${tag}-1" 'idle · controller'

  "$BM" send "${tag}-1" '/exit' --enter
  "$BM" wait "${tag}-1" --exit --timeout 5000 >/dev/null || fail "($tag) /exit did not exit"

  # 2. Verify history file mode 0600 under <store>/history/.
  local hist_file
  hist_file="$(grep -Fl "alpha history $tag" "$XDG_STATE_HOME/backmux/history/"*.jsonl)" ||
    fail "($tag) missing history file for this folder"
  [ -n "$hist_file" ] || fail "($tag) no persisted history file found"
  [ "$(file_mode "$hist_file")" = "0o600" ] || fail "($tag) history file mode is not 0600"

  python3 - "$hist_file" "$tag" <<'PYH' || fail "($tag) missing or repeated prompts"
import json
import pathlib
import sys

tag = sys.argv[2]
entries = [json.loads(line) for line in pathlib.Path(sys.argv[1]).read_text().splitlines() if tag in line]
assert entries == [f"{name} history {tag}" for name in ("alpha", "peer", "beta")], entries
PYH

  # 3. Reopen the folder. Up/Ctrl-P walks persisted history, Ctrl-R searches.
  (cd "$wdir" && "$BM" detach --name "${tag}-2" --size "$cols" "$rows" -- "$BM" interface >/dev/null)
  expect "${tag}-2" 'idle · controller'
  "$BM" send "${tag}-2" -k C-p
  expect "${tag}-2" '> /exit'
  "$BM" send "${tag}-2" -k C-p
  expect "${tag}-2" '> queued draft edited'
  "$BM" send "${tag}-2" -k C-n -k C-n
  "$BM" send "${tag}-2" --text "keepme"
  expect "${tag}-2" '> keepme'
  "$BM" send "${tag}-2" -k C-r --text "alpha"
  expect "${tag}-2" "(reverse-i-search)'alpha': alpha history ${tag}"
  # Esc cancels Ctrl-R and restores "keepme".
  "$BM" send "${tag}-2" -k Esc
  expect "${tag}-2" '> keepme'
  # Ctrl-R + Tab accepts match into input for editing.
  "$BM" send "${tag}-2" -k C-r --text "beta" -k Tab
  expect "${tag}-2" "> beta history ${tag}"
  "$BM" send "${tag}-2" -k C-c -k C-r --text "peer" -k Tab
  expect "${tag}-2" "> peer history ${tag}"

  # A read error must neither overwrite the old prompts nor block the new turn.
  printf 'damaged record\n' >>"$hist_file"
  cp "$hist_file" "$TMP/before-$tag"
  "$BM" send "${tag}-2" -k C-c "submission after damage" --enter
  expect "${tag}-2" "Could not save prompt history"
  expect "${tag}-2" "Fake reply to submission after damage."
  cmp -s "$TMP/before-$tag" "$hist_file" || fail "($tag) damaged history was overwritten"
  "$BM" send "${tag}-2" '/exit' --enter
  "$BM" wait "${tag}-2" --exit --timeout 5000 >/dev/null || fail "($tag) second launch /exit failed"

  # 4. Different folder must NOT see wdir's history.
  (cd "$other" && "$BM" detach --name "${tag}-other" --size "$cols" "$rows" -- "$BM" interface >/dev/null)
  expect "${tag}-other" 'idle · controller'
  "$BM" send "${tag}-other" -k Up
  "$BM" wait "${tag}-other" --idle 200 --timeout 2000 >/dev/null
  if "$BM" screenshot "${tag}-other" | grep -q "alpha history ${tag}"; then
    fail "($tag) history leaked across folders"
  fi
  "$BM" send "${tag}-other" '/exit' --enter
  "$BM" wait "${tag}-other" --exit --timeout 5000 >/dev/null || fail "($tag) other folder /exit failed"

  # 5. Ctrl-Z suspend and fg resume inside an interactive job-control shell.
  (cd "$wdir" && "$BM" detach --name "${tag}-z" --size "$cols" "$rows" -- bash --norc --noprofile -i >/dev/null)
  "$BM" wait "${tag}-z" --idle 200 --timeout 4000 >/dev/null
  "$BM" send "${tag}-z" "$BM interface" --enter
  expect "${tag}-z" 'idle · controller'
  "$BM" send "${tag}-z" --text "before-z"
  expect "${tag}-z" '> before-z'
  "$BM" send "${tag}-z" -k C-z
  expect "${tag}-z" 'Stopped'
  "$BM" send "${tag}-z" 'fg' --enter
  expect "${tag}-z" '> before-z'
  "$BM" send "${tag}-z" --text "-after"
  expect "${tag}-z" '> before-z-after'
  "$BM" send "${tag}-z" -k C-c '/exit' --enter
  "$BM" wait "${tag}-z" --idle 300 --timeout 4000 >/dev/null
  "$BM" send "${tag}-z" 'exit' --enter
  "$BM" wait "${tag}-z" --exit --timeout 5000 >/dev/null || fail "($tag) shell after fg did not exit"
}

# Route the pane shortcuts through the compositor to the interface.
"$BM" detach --name host --size 120 32 -- "$BM" shell --name myshell /bin/sh
expect host 'myshell'
"$BM" send host -k C-Space /
expect host 'Launch Agent'
"$BM" send host -k i
expect host 'idle · controller'
"$BM" send host '/agent' -k Enter
expect host 'Esc Close'
"$BM" send host -k Esc
"$BM" send host '!seq 7000 7060' -k Enter
expect host '7059'
"$BM" send host --text 'draft' -k S-PageUp
expect host 'Scrollback'
"$BM" send host -k Home
expect host '7001'
"$BM" send host -k End
expect host '7059'
"$BM" send host --mouse scroll-up,80,24
expect host 'Scrollback'
"$BM" send host --text 'X'
expect host 'draftX'
expect host '7059'
"$BM" send host -k C-Space -k PageUp
expect host 'Scrollback'
"$BM" send host -k End -k C-u '/help keys' -k Enter
expect host 'PgUp / PgDn'
"$BM" send host -k End
expect host 'Ctrl-D'
# A broker can see the terminal only while the user shares it.
"$BM" send host '/view on' -k Enter
expect host 'can see all panes'
mcp_cmd() {
  rm -f "$TMP/response"
  "$BM" send host "mcp-call $TMP/response $1" -k Enter
  for _ in $(seq 1 80); do
    [ -s "$TMP/response" ] && return 0
    sleep 0.1
  done
  fail "mcp-call timed out waiting for $TMP/response: $("$BM" screenshot host)"
}
request='{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"backmux_view","arguments":{"mouse":"drag,59,20,46,20"}}}'
mcp_cmd "$request"
"$BM" screenshot --mux --text >"$TMP/frame"
python3 - "$TMP/response" "$TMP/frame" <<'PY'
import base64, json, sys
reply = json.load(open(sys.argv[1]))
assert "result" in reply, reply.get("error")
image = reply["result"]["content"][0]
assert image["mimeType"] == "image/png"
assert base64.b64decode(image["data"], validate=True).startswith(b"\x89PNG\r\n\x1a\n")
row = open(sys.argv[2]).read().splitlines()[20]
assert row[46] == "┃", row
PY
"$BM" send host -k C-Space V
expect host 'Terminal access off'
mcp_cmd "$request"
grep -q '/view on' "$TMP/response" || fail "revoked session still has access: $(cat "$TMP/response")"
"$BM" send host '/view off' -k Enter
expect host '> /view off'
delegate='{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"backmux_delegate","arguments":{"agent":"reviewer","message":"check-one","harness":"agy"}}}'
mcp_cmd "$delegate"
grep -q 'Opened an interface pane' "$TMP/response" || fail "delegate: $(cat "$TMP/response")"
expect host 'check-one'
expect host 'Fake reply to [msg'
"$BM" send host '/exit' -k Enter
"$BM" wait host --idle 250 --timeout 3000 >/dev/null
"$BM" list | grep -Eq 'Running +reviewer$' || fail "closing a delegated pane stopped its broker"

run_matrix 80 24
run_matrix 120 40

echo "test_interface_keys: PASS (80x24 and 120x40)"
