#!/usr/bin/env bash
# End-to-end usability tests for `backmux interface` at 80x24 and 120x40:
#   1. Multi-line wrapping input box (dynamic growth up to min(10, H/3),
#      visual Up/Down, bracketed paste, clean horizontal rules).
#   2. Downward-flowing transcript with zero blank chasms, no silent message
#      caps, visible hidden-line count on folded tool output, watcher replay
#      tail preservation (2b), clean narrowing & widening resize (2c), and
#      plain-PTY real terminal scrollback via DECSTBM top margin 1 (2d; Backmux
#      pane scrollback for primary-screen spatial TUIs is a known gap pending
#      review of the separate `record-pushline` branch).
#   3. Live working status line right above input (activity + elapsed time +
#      Esc to interrupt) and visible tool calls on start and finish.
#   4. Slash menus / popups never trap focus or leak Esc into turns/permissions.
#   5. Permission box never blocks input focus: input keeps typing/editing,
#      status shows "waiting for you (N)", plain digits / Enter / Esc NEVER
#      answer, no mouse capture, and Alt+1..Alt+9 chooses an option.
set -euo pipefail
. "$(dirname "$0")/as_test_user.sh"

if [ "${BACKMUX_CONSOLE_TRANSPORT:-}" = fifo ]; then
  echo "test_interface_usability: SKIP (ACP broker requires Unix sockets; BACKMUX_CONSOLE_TRANSPORT=fifo)"
  exit 0
fi

ROOT="$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)"
BM="${BACKMUX_TEST_BIN:-$ROOT/backmux-test}"
if [ ! -x "$BM" ]; then
  echo "test_interface_usability: $BM not found; run 'make backmux-test' first" >&2
  exit 1
fi
BM="$(CDPATH= cd -- "$(dirname -- "$BM")" && pwd)/$(basename -- "$BM")"
FAKE="$ROOT/tests/fake_acp_agent.py"
CAPTURE_DIR="${BACKMUX_USABILITY_CAPTURE_DIR:-}"

TMP="$(mktemp -d "${TMPDIR:-/tmp}/backmux-usability-test.XXXXXX")"
export HOME="$TMP"
export XDG_STATE_HOME="$TMP/.local/state"
export XDG_CONFIG_HOME="$TMP/.config"
printf '{"version":"test","agents":[]}\n' >"$TMP/registry.json"
export BACKMUX_ACP_REGISTRY_FILE="$TMP/registry.json"
unset BACKMUX_ID BACKMUX_NAME BACKMUX_TEST_HELP_READER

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
  echo "test_interface_usability: FAIL: $*" >&2
  exit 1
}

expect() {
  "$BM" wait "$1" --match "$2" --timeout "${3:-10000}" >/dev/null \
    || fail "$1 never showed '$2':"$'\n'"$("$BM" screenshot "$1")"
}

SNAP_FILE="$TMP/last_snap.txt"

snap() {
  local pane="$1" name="$2"
  "$BM" screenshot "$pane" >"$SNAP_FILE"
  if [ -n "$CAPTURE_DIR" ]; then
    mkdir -p "$CAPTURE_DIR"
    cp "$SNAP_FILE" "$CAPTURE_DIR/${name}.txt"
  fi
}

end_brokers() {
  local id
  for id in $("$BM" list 2>/dev/null | awk '$3 == "Service" { print $1 }'); do
    "$BM" end "$id" >/dev/null 2>&1 || true
  done
}

"$BM" config set wizard skipped >/dev/null || fail "config set wizard failed"
"$BM" config set chat-name tester >/dev/null || fail "config set chat-name failed"

# Core suite executed at both 80x24 and 120x40.
run_size_checks() {
  local cols="$1" rows="$2"
  local tag="${cols}x${rows}"
  local pane="ui-${tag}"
  local answers="$TMP/answers-${tag}.jsonl"
  rm -f "$answers"

  "$BM" detach --name "$pane" --size "$cols" "$rows" -- "$BM" interface >/dev/null \
    || fail "detach $pane failed"
  expect "$pane" 'idle · no agent'
  snap "$pane" "${tag}_0_pinned_start"
  python3 - "$rows" "$tag" "$SNAP_FILE" <<'PY'
import pathlib, sys
rows, tag, path = int(sys.argv[1]), sys.argv[2], sys.argv[3]
screen = pathlib.Path(path).read_text()
lines = screen.splitlines()
assert len(lines) == rows, f"{tag} start: expected {rows} rows, got {len(lines)}"
assert lines[0].startswith(" " * (2 if len(lines[-2]) >= 90 else 1) + "Backmux "), f"{tag} start: welcome not at row 0:\n{screen}"
assert lines[-1].startswith("idle · no agent"), f"{tag} start: status not pinned at bottom row:\n{screen}"
assert lines[-2].startswith("────") and lines[-4].startswith("────"), f"{tag} start: rules not pinned at bottom:\n{screen}"
PY

  # --- Item 1: Multi-line wrapping input box + visual Up/Down + paste ---
  local long_input="START_WRAP $(printf 'word%.0s ' $(seq 1 32))END_WRAP_VISIBLE"
  "$BM" send "$pane" --text "$long_input" || fail "send long input ($tag) failed"
  "$BM" wait "$pane" --idle 300 --timeout 3000 >/dev/null || true
  snap "$pane" "${tag}_1_wrap"
  python3 - "$cols" "$rows" "$tag" "$SNAP_FILE" <<'PY'
import pathlib, sys
cols, rows, tag, path = int(sys.argv[1]), int(sys.argv[2]), sys.argv[3], sys.argv[4]
screen = pathlib.Path(path).read_text()
lines = screen.splitlines()
assert len(lines) == rows, f"{tag}: expected {rows} rows, got {len(lines)}"
rules = [i for i, l in enumerate(lines) if l.startswith("────")]
assert len(rules) == 2, f"{tag}: expected 2 rules, got {len(rules)}\n{screen}"
input_rows = rules[1] - rules[0] - 1
assert input_rows >= 2, f"{tag}: input did not wrap onto multiple rows ({input_rows})\n{screen}"
max_allowed = min(10, rows // 3)
assert input_rows <= max_allowed, f"{tag}: input grew past cap {max_allowed}: {input_rows}"
input_text = "\n".join(lines[rules[0] + 1 : rules[1]])
assert "START_WRAP" in input_text and "END_WRAP_VISIBLE" in input_text, \
    f"{tag}: wrapped input clipped text:\n{input_text}"
PY

  # Visual Up moves up one wrapped visual row (not history) so typing inserts there.
  "$BM" send "$pane" -k Up --text 'UPPER_MARK ' || fail "send Up in wrapped input ($tag) failed"
  "$BM" wait "$pane" --idle 250 --timeout 2000 >/dev/null || true
  screen="$("$BM" screenshot "$pane")"
  grep -q 'UPPER_MARK' <<<"$screen" || fail "($tag) visual Up edit missing: $screen"
  grep -q 'END_WRAP_VISIBLE' <<<"$screen" || fail "($tag) visual Up jumped to history instead of visual line: $screen"

  # Ctrl-C clears the entire draft. Ctrl-U only deletes back to the line start.
  "$BM" send "$pane" -k C-c || fail "send C-c ($tag) failed"
  "$BM" wait "$pane" --idle 200 --timeout 2000 >/dev/null || true
  "$BM" send "$pane" --paste $'PASTE_ONE\nPASTE_TWO_'"$(printf 'p%.0s' $(seq 1 $((cols + 10))))"$'_END' \
    || fail "send paste ($tag) failed"
  "$BM" wait "$pane" --idle 300 --timeout 3000 >/dev/null || true
  snap "$pane" "${tag}_1b_paste"
  grep -q 'PASTE_ONE' "$SNAP_FILE" || fail "($tag) paste line 1 missing: $(cat "$SNAP_FILE")"
  grep -q '_END' "$SNAP_FILE" || fail "($tag) wrapped paste tail missing: $(cat "$SNAP_FILE")"
  "$BM" send "$pane" -k C-c || fail "send C-c after paste ($tag) failed"
  "$BM" wait "$pane" --idle 200 --timeout 2000 >/dev/null || true

  # Attach fake ACP agent (U6: quiet startup with no raw broker IDs).
  "$BM" send "$pane" "/agent --policy ask fake -- python3 $FAKE --answers $answers" --enter \
    || fail "send /agent ($tag) failed"
  expect "$pane" 'idle · controller'
  "$BM" wait "$pane" --idle 200 --timeout 2000 >/dev/null || true
  snap "$pane" "${tag}_u6_quiet_start"
  grep -q 'Agent via fake · Connected · direct' "$SNAP_FILE" || fail "($tag) U6 missing connection status:\n$(cat "$SNAP_FILE")"
  grep -q 'Starting fake as agent' "$SNAP_FILE" && fail "($tag) U6 noisy Starting line:\n$(cat "$SNAP_FILE")"
  grep -q 'Attached to fake (agent' "$SNAP_FILE" && fail "($tag) U6 noisy Attached line:\n$(cat "$SNAP_FILE")"

  # --- Item 2: No blank chasms / upward fill after tall popup closes ---
  "$BM" send "$pane" '/wizard' --enter || fail "send /wizard ($tag) failed"
  expect "$pane" 'Set up Backmux'
  "$BM" send "$pane" -k Escape || fail "send Esc wizard ($tag) failed"
  expect "$pane" 'Setup closed'
  "$BM" send "$pane" 'hello after wizard' --enter || fail "send hello ($tag) failed"
  expect "$pane" 'Fake reply to hello after wizard.'
  "$BM" wait "$pane" --match 'idle · controller' --timeout 5000 >/dev/null
  "$BM" wait "$pane" --idle 300 --timeout 3000 >/dev/null || true
  snap "$pane" "${tag}_2_downward"
  python3 - "$tag" "$SNAP_FILE" <<'PY'
import pathlib, sys
tag, path = sys.argv[1], sys.argv[2]
screen = pathlib.Path(path).read_text()
lines = screen.splitlines()
idx_setup = next((i for i, l in enumerate(lines) if "Setup closed" in l), None)
idx_hello = next((i for i, l in enumerate(lines) if "> hello after wizard" in l), None)
assert idx_setup is not None and idx_hello is not None, f"{tag}: missing transcript lines\n{screen}"
gap = idx_hello - idx_setup - 1
assert gap <= 2, f"{tag}: blank chasm ({gap} rows) between Setup closed and > hello after wizard\n{screen}"
PY

  # --- Item 3 & U2: Live working status line + tool calls update in place in live area, printed ONCE on finish ---
  "$BM" send "$pane" 'work' --enter || fail "send work ($tag) failed"
  expect "$pane" 'Reading src/foo.c' 6000
  snap "$pane" "${tag}_3a_working_read"
  grep -q 'Esc to interrupt' "$SNAP_FILE" || fail "($tag) working status missing Esc to interrupt: $(cat "$SNAP_FILE")"
  grep -Eq '[0-9]+s · Esc to interrupt' "$SNAP_FILE" || fail "($tag) working status missing elapsed seconds: $(cat "$SNAP_FILE")"
  grep -q 'Read src/foo.c' "$SNAP_FILE" || fail "($tag) running tool call not visible in live area: $(cat "$SNAP_FILE")"

  expect "$pane" 'Running: make test' 6000
  snap "$pane" "${tag}_3b_working_run"
  grep -Eq '[0-9]+s · Esc to interrupt' "$SNAP_FILE" || fail "($tag) elapsed seconds missing during make test: $(cat "$SNAP_FILE")"
  grep -Eq '… \+[0-9]+ lines \(Ctrl-O\)' "$SNAP_FILE" || fail "($tag) folded tool output missing visible hidden-line count: $(cat "$SNAP_FILE")"
  grep -q 'Work turn complete.' "$SNAP_FILE" || expect "$pane" 'Work turn complete.' 8000
  expect "$pane" 'idle · controller' 5000
  snap "$pane" "${tag}_3c_work_done"
  grep -q 'Esc to interrupt' "$SNAP_FILE" && fail "($tag) working status line lingered while idle: $(cat "$SNAP_FILE")"
  [ "$(grep -c 'Read src/foo.c' "$SNAP_FILE")" -eq 1 ] || fail "($tag) U2 tool call printed more than once:\n$(cat "$SNAP_FILE")"
  [ "$(grep -c 'Run make test' "$SNAP_FILE")" -eq 1 ] || fail "($tag) U2 run tool printed more than once:\n$(cat "$SNAP_FILE")"

  # --- Item 4 & 5: Menu Esc closes menu without leaking; Permission box NEVER
  #     blocks input focus, answered ONLY by Alt+1..Alt+9 (no mouse capture) ---
  "$BM" send "$pane" 'delayed-perm' --enter || fail "send delayed-perm ($tag) failed"
  "$BM" wait "$pane" --idle 100 --timeout 1000 >/dev/null || true
  "$BM" send "$pane" --text '/li' || fail "send /li ($tag) failed"
  expect "$pane" 'Backmux commands' 4000
  # Wait for delayed permission request to arrive while / menu is still open.
  sleep 1.1
  "$BM" send "$pane" -k Escape || fail "send Esc to close / menu ($tag) failed"
  "$BM" wait "$pane" --idle 300 --timeout 3000 >/dev/null || true
  # Esc closed the / menu ONLY — it did NOT reject the permission request!
  [ ! -s "$answers" ] || fail "($tag) Esc closing / menu leaked and answered permission: $(cat "$answers")"
  expect "$pane" 'Permission request' 5000
  snap "$pane" "${tag}_5a_perm_nonblocking"
  grep -q 'waiting for you (1) · controller' "$SNAP_FILE" || fail "($tag) status missing count:\n$(cat "$SNAP_FILE")"
  grep -q 'Alt+1 to Alt+9 to choose' "$SNAP_FILE" || fail "($tag) hint missing Alt+1..9:\n$(cat "$SNAP_FILE")"
  grep -q 'Esc to reject' "$SNAP_FILE" && fail "($tag) hint still advertises Esc:\n$(cat "$SNAP_FILE")"
  grep -q 'click' "$SNAP_FILE" && fail "($tag) hint still advertises click:\n$(cat "$SNAP_FILE")"
  grep -q '^> /li' "$SNAP_FILE" || fail "($tag) input text '/li' not visible while permission open:\n$(cat "$SNAP_FILE")"
  # Verify no mouse capture is enabled.
  "$BM" screenshot "$pane" --json | grep -Eq '"mouse":[[:space:]]*"none"' \
    || fail "($tag) mouse capture was enabled: $("$BM" screenshot "$pane" --json)"

  # Typing plain digits and pressing Esc go to input / do NOT answer permission!
  "$BM" send "$pane" --text ' 2' -k Escape || fail "send ' 2' + Esc ($tag) failed"
  "$BM" wait "$pane" --idle 250 --timeout 2000 >/dev/null || true
  [ ! -s "$answers" ] || fail "($tag) plain digit or Esc answered permission: $(cat "$answers")"
  "$BM" screenshot "$pane" | grep -q '^> /li 2' || fail "($tag) typing during permission did not reach input"

  # Alt+2 chooses option 2 (Reject) while keeping input text intact (U2: no separate Permission line)!
  "$BM" send "$pane" --text $'\0332' || fail "send Alt+2 ($tag) failed"
  expect "$pane" 'idle · controller' 5000
  grep -q '"optionId": "reject-once"' "$answers" || fail "($tag) Alt+2 did not reject"
  snap "$pane" "${tag}_5b_after_alt2"
  grep -q '^> /li 2' "$SNAP_FILE" || fail "($tag) input text not preserved after Alt+2:\n$(cat "$SNAP_FILE")"
  grep -q 'Permission for Remove the build folder' "$SNAP_FILE" && fail "($tag) U2 redundant permission line:\n$(cat "$SNAP_FILE")"
  "$BM" send "$pane" -k C-u || fail "send C-u ($tag) failed"

  # Also verify Alt+1 chooses option 1 (Allow once) and U4 leaves zero blank band above input.
  rm -f "$answers"
  "$BM" send "$pane" 'tools' --enter || fail "send tools for Alt+1 ($tag) failed"
  expect "$pane" 'Permission request' 6000
  "$BM" send "$pane" --text $'\0331' || fail "send Alt+1 ($tag) failed"
  expect "$pane" 'idle · controller' 5000
  grep -q '"optionId": "allow-once"' "$answers" || fail "($tag) Alt+1 did not select allow-once"

  # --- U1: Ctrl-O full detailed transcript (earlier tool output + reasoning + scrolling + return) ---
  "$BM" send "$pane" -k C-o || fail "send C-o ($tag) failed"
  expect "$pane" 'Detailed transcript' 4000
  snap "$pane" "${tag}_u1_ctrl_o_tail"
  grep -q 'Removed.' "$SNAP_FILE" || fail "($tag) U1 missing latest tool output:\n$(cat "$SNAP_FILE")"
  "$BM" send "$pane" -k Home || fail "send Home in Ctrl-O ($tag) failed"
  "$BM" wait "$pane" --idle 250 --timeout 2000 >/dev/null || true
  snap "$pane" "${tag}_u1_ctrl_o_head"
  grep -q 'Weighing the question before answering it' "$SNAP_FILE" \
    || fail "($tag) U1 missing earlier reasoning after Home:\n$(cat "$SNAP_FILE")"
  "$BM" send "$pane" -k PageDown || fail "send PgDn in Ctrl-O ($tag) failed"
  "$BM" wait "$pane" --idle 200 --timeout 2000 >/dev/null || true
  "$BM" send "$pane" -k Escape || fail "send Esc to close Ctrl-O ($tag) failed"
  "$BM" wait "$pane" --idle 250 --timeout 2000 >/dev/null || true
  "$BM" screenshot "$pane" | grep -q 'Detailed transcript' && fail "($tag) U1 Ctrl-O stayed open after Esc"

  # --- Item 2 & 2b: Long agent message (never capped) + watcher replay tail ---
  "$BM" send "$pane" 'long' --enter || fail "send long ($tag) failed"
  expect "$pane" 'That is everything.' 12000
  expect "$pane" 'idle · controller' 6000
  snap "$pane" "${tag}_2b_ctrl_long"

  local watch="watch-${tag}"
  "$BM" detach --name "$watch" --size "$cols" "$rows" -- "$BM" interface >/dev/null \
    || fail "detach $watch failed"
  expect "$watch" 'idle · no agent'
  local broker_id
  broker_id="$("$BM" list 2>/dev/null | awk '$3 == "Service" && /Running/ { print $1; exit }')"
  [ -n "$broker_id" ] || fail "fake broker missing for $watch"
  "$BM" send "$watch" "/agent $broker_id" --enter || fail "send /agent to $watch failed"
  expect "$watch" 'idle · read-only' 10000
  "$BM" wait "$watch" --idle 400 --timeout 4000 >/dev/null || true
  snap "$watch" "${tag}_2b_watch_long"
  grep -q 'That is everything.' "$SNAP_FILE" \
    || fail "($tag) watcher replay dropped tail 'That is everything.':\n$(cat "$SNAP_FILE")"
  "$BM" send "$watch" '/exit' --enter || true
  "$BM" wait "$watch" --exit --timeout 4000 >/dev/null || true

  # --- U4 + U5: Permission shrink AND Esc interrupt on full screen leave ZERO blank band + print "Interrupted." ---
  rm -f "$answers"
  "$BM" send "$pane" 'tools' --enter || fail "send tools after long ($tag) failed"
  expect "$pane" 'Permission request' 6000
  "$BM" send "$pane" --text $'\0331' || fail "send Alt+1 after long ($tag) failed"
  expect "$pane" 'idle · controller' 5000
  "$BM" wait "$pane" --idle 250 --timeout 2000 >/dev/null || true
  snap "$pane" "${tag}_u4_after_perm"
  python3 - "$tag" "$SNAP_FILE" <<'PY'
import pathlib, sys
tag, path = sys.argv[1], sys.argv[2]
lines = pathlib.Path(path).read_text().splitlines()
top_rule = next(i for i, l in enumerate(lines) if l.startswith("────"))
blanks = 0
for i in range(top_rule - 1, -1, -1):
    if lines[i].strip() == "":
        blanks += 1
    else:
        break
assert blanks <= 2, f"{tag} U4: {blanks} blank rows above input after permission close:\n" + "\n".join(lines)
PY

  "$BM" send "$pane" 'slow interrupt check' --enter || fail "send slow ($tag) failed"
  expect "$pane" 'Esc to interrupt' 4000
  "$BM" send "$pane" -k Escape || fail "send Esc interrupt ($tag) failed"
  expect "$pane" 'Interrupted.' 5000
  expect "$pane" 'idle · controller' 5000
  "$BM" wait "$pane" --idle 250 --timeout 2000 >/dev/null || true
  snap "$pane" "${tag}_u5_interrupted"
  grep -q 'The turn ended: cancelled.' "$SNAP_FILE" && fail "($tag) U5 still printed 'The turn ended: cancelled.'"
  python3 - "$tag" "$SNAP_FILE" <<'PY'
import pathlib, sys
tag, path = sys.argv[1], sys.argv[2]
lines = pathlib.Path(path).read_text().splitlines()
top_rule = next(i for i, l in enumerate(lines) if l.startswith("────"))
blanks = 0
for i in range(top_rule - 1, -1, -1):
    if lines[i].strip() == "":
        blanks += 1
    else:
        break
assert blanks <= 2, f"{tag} U4: {blanks} blank rows above input after Esc:\n" + "\n".join(lines)
PY

  "$BM" send "$pane" '/exit' --enter || true
  "$BM" wait "$pane" --exit --timeout 4000 >/dev/null || true
  end_brokers
}

run_size_checks 80 24
run_size_checks 120 40

# --- Item 2c: Terminal resize narrowing (100x30 -> 70x20) & widening (70x20 -> 140x36) ---
"$BM" detach --name rsz --size 100 30 -- "$BM" interface >/dev/null || fail "detach rsz failed"
expect rsz 'idle · no agent'
"$BM" send rsz "/agent fake -- python3 $FAKE" --enter || fail "send /agent rsz failed"
expect rsz 'idle · controller'
"$BM" send rsz 'long' --enter || fail "send long rsz failed"
expect rsz 'That is everything.' 12000
expect rsz 'idle · controller' 6000

"$BM" resize rsz 70 20 >/dev/null || fail "resize 70x20 failed"
"$BM" wait rsz --idle 400 --timeout 4000 >/dev/null || true
snap rsz "2c_narrow_70x20"
python3 - "$SNAP_FILE" <<'PY'
import pathlib, sys
screen = pathlib.Path(sys.argv[1]).read_text()
lines = screen.splitlines()
assert len(lines) == 20, f"2c narrow: expected 20 rows, got {len(lines)}"
assert lines[-1].startswith("idle · controller"), f"2c narrow: status not on bottom row:\n{screen}"
assert "That is everything." in screen, f"2c narrow: missing final line:\n{screen}"
assert "must scrol\n" not in screen, f"2c narrow: clipped line instead of wrapped:\n{screen}"
for i in range(len(lines) - 2):
    if "Detail line 0" in lines[i] and lines[i + 1] == "" and "Detail line 0" in lines[i + 2]:
        raise AssertionError(f"2c narrow: stray blank line at row {i + 1}:\n{screen}")
PY

"$BM" resize rsz 140 36 >/dev/null || fail "resize 140x36 failed"
"$BM" wait rsz --idle 400 --timeout 4000 >/dev/null || true
snap rsz "2c_wide_140x36"
python3 - "$SNAP_FILE" <<'PY'
import pathlib, sys
screen = pathlib.Path(sys.argv[1]).read_text()
lines = screen.splitlines()
assert len(lines) == 36, f"2c wide: expected 36 rows, got {len(lines)}"
assert lines[-1].startswith("idle · controller"), f"2c wide: status stuck above bottom:\n{screen}"
assert lines[-2].startswith("────") and lines[-4].startswith("────"), f"2c wide: input rules misplaced:\n{screen}"
assert "That is everything." in screen, f"2c wide: missing final line:\n{screen}"
assert "must scrol\n" not in screen, f"2c wide: stale 70-col clipped text after widen:\n{screen}"
assert "  • Detail line 045: the answer keeps going so the transcript must scroll." in screen, \
    f"2c wide: lines not reflowed to 140 cols:\n{screen}"
PY

"$BM" send rsz '/exit' --enter || true
"$BM" wait rsz --exit --timeout 4000 >/dev/null || true
end_brokers

# --- Item 2d: Plain-PTY real terminal scrollback via DECSTBM top margin = 1 ---
# Note: Backmux pane scrollback for primary-screen spatial TUIs is a known gap
# pending Rich's review of the separate `record-pushline` branch (recorder
# changes are intentionally excluded from `interface-usability`).
python3 - "$BM" "$FAKE" "$TMP" <<'PY'
import fcntl, os, pty, re, select, signal, struct, subprocess, sys, termios, time

bm, fake, tmp = sys.argv[1], sys.argv[2], sys.argv[3]
master, slave = pty.openpty()
fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", 24, 80, 0, 0))
def preexec():
    os.setsid()
    fcntl.ioctl(slave, termios.TIOCSCTTY, 0)
proc = subprocess.Popen(
    [bm, "interface"], stdin=slave, stdout=slave, stderr=slave, preexec_fn=preexec, close_fds=True
)
os.close(slave)

buf = bytearray()
def drain(secs):
    end = time.monotonic() + secs
    while time.monotonic() < end:
        r, _, _ = select.select([master], [], [], max(0.01, end - time.monotonic()))
        if r:
            try:
                data = os.read(master, 65536)
                if not data:
                    break
                buf.extend(data)
            except OSError:
                break

try:
    drain(0.6)
    os.write(master, f"/agent --policy ask fake -- python3 {fake}\r".encode())
    drain(1.5)
    os.write(master, b"pty-first-prompt\r")
    drain(0.8)
    os.write(master, b"tools\r")
    drain(1.0)
    os.write(master, b"\x1b1")  # Alt+1 allows permission
    drain(0.8)
    os.write(master, b"/li")
    drain(0.3)
    os.write(master, b"\x1b")  # Esc closes menu
    drain(0.2)
    os.write(master, b"\x15")  # Ctrl-U clears input
    drain(0.3)
    os.write(master, b"long\r")
    drain(1.8)
    fcntl.ioctl(master, termios.TIOCSWINSZ, struct.pack("HHHH", 20, 60, 0, 0))
    drain(0.5)
    fcntl.ioctl(master, termios.TIOCSWINSZ, struct.pack("HHHH", 30, 100, 0, 0))
    drain(0.5)
    os.write(master, b"/exit\r")
    drain(0.8)
finally:
    os.close(master)
    proc.wait(timeout=5)

raw = buf.decode("utf-8", errors="replace")
# Must never enter alternate screen and must use DECSTBM top margin 1 + CSI 2J/3J on resize (U3).
assert "\x1b[?1049h" not in raw and "\x1b[?47h" not in raw, "plain PTY entered alternate screen"
assert re.search(r"\x1b\[1;\d+r", raw), "plain PTY did not emit DECSTBM top-margin=1 scroll region"
assert "\x1b[2J\x1b[3J\x1b[H" in raw, "U3: resize did not clear screen + scrollback (CSI 2J 3J H)"
# After the last CSI 2J 3J H clear (100x30 resize), each transcript line must appear ONCE!
after_last_clear = raw.rsplit("\x1b[2J\x1b[3J\x1b[H", 1)[1]
plain = re.sub(r"\x1b\[[0-9;?]*[ -/]*[@-~]", "", after_last_clear)
for needle in ("> pty-first-prompt", "Fake reply to pty-first-prompt.", "Detail line 001", "Detail line 045", "That is everything."):
    cnt = plain.count(needle)
    assert cnt == 1, f"U3: expected 1 occurrence of {needle!r} after resize clear, got {cnt}"
positions = [(n, plain.find(n)) for n in ("> pty-first-prompt", "Detail line 001", "Detail line 045", "That is everything.")]
for i in range(len(positions) - 1):
    assert positions[i][1] < positions[i + 1][1], f"plain PTY output out of order: {positions}"
PY

echo "test_interface_usability: PASS"
