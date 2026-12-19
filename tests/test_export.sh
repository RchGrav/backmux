# tests/test_export.sh - exporting from the Record Manager: x opens clip
# selection on the player's bar (the Clip Selection window shows its keys; a
# press drags the nearer end), then the file type, then the filename, which
# shows the extension until the user enters a name. Sourced by test_backmux.sh, which registers these with run_test;
# its helpers (start_term, wait_ms, wait_gone, out_has) are used here. Why a
# file of its own: the 500-line rule (AGENTS.md).

# The column and row of text $2 on terminal $1's screen.
text_at() {
  "$BACKMUX_TEST_BIN" screenshot "$1" --json | python3 -c '
import json, sys
for row, line in enumerate(json.load(sys.stdin)["lines"]):
    col = line.find(sys.argv[1])
    if col >= 0:
        print(col, row)
        sys.exit(0)
sys.exit(1)' "$2"
}

# x on a recording's row opens its latest run with all of it chosen. A
# press on the bar moves the end nearer to it: a click three quarters along
# moves the end there, and a drag from an eighth to a quarter moves the
# start. The file type step names the part, Esc steps back to it, and the
# export holds that part only. Esc on the bar cancels, back to the list.
test_export_part_of_a_run() {
  local tc ec row x0 x1 outdir
  outdir=$(actor_dir) || return 1
  # All twenty short lines remain visible. Start with a separate screen
  # that is cleared before the clip, so its removal can be measured even
  # when the clip needs an initial checkpoint of the visible lines.
  "$BACKMUX_TEST_BIN" detach --name exp -- sh -c '
    printf "\033]0;outside-before\007"
    printf "Log from the prior command\n  input: notes.txt\n  output: copy.txt\n  bytes transferred: 38816\n"
    sleep 0.1
    printf "\033[2J\033[H\033]0;selected\007"
    for i in $(seq 1 20); do echo "exp line $i"; sleep 0.1; done
    exec cat
  ' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait exp --match 'exp line 20' --timeout 10000 >/dev/null || return 1
  wait_ms exp 3500 # include a pause before checking playback
  start_term expterm exp 100 24 || return 1
  "$BACKMUX_TEST_BIN" send expterm -k C-Space -k r || return 1
  "$BACKMUX_TEST_BIN" wait expterm --match '1 recorded run' --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" screenshot expterm >&2; return 1; }
  "$BACKMUX_TEST_BIN" send expterm x && "$BACKMUX_TEST_BIN" wait expterm --match 'Clip Selection' --timeout 5000 >/dev/null || { echo "x did not open clip selection" >&2; "$BACKMUX_TEST_BIN" screenshot expterm >&2; return 1; }
  ! out_has 'Trim' "$BACKMUX_TEST_BIN" screenshot expterm || { echo "the bar still says Trim" >&2; return 1; }
  read -r tc row < <(text_at expterm '00:00:00:00') || return 1
  x0=$((tc + 12)) x1=99 # the bar: after the timecode, to the last column
  "$BACKMUX_TEST_BIN" send expterm --mouse "click,$((x0 + (x1 - x0) * 3 / 4)),$row" || return 1
  wait_gone expterm 'Clip Selection' || { echo "a press did not hide the Clip Selection window" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send expterm --mouse "press,$((x0 + (x1 - x0) / 8)),$row" --mouse "drag,$((x0 + (x1 - x0) / 4)),$row" --mouse "release,$((x0 + (x1 - x0) / 4)),$row" || return 1
  "$BACKMUX_TEST_BIN" send expterm -k Enter || return 1
  "$BACKMUX_TEST_BIN" wait expterm --regex 'HTML and MP4 use run 1, 00:00:0[0-9]:[0-9]{2} to 00:00:0[0-9]:[0-9]{2}\.' --timeout 5000 >/dev/null || { echo "the file type step does not name the part" >&2; "$BACKMUX_TEST_BIN" screenshot expterm >&2; return 1; }
  ! out_has 'use run 1, 00:00:00:00 to' "$BACKMUX_TEST_BIN" screenshot expterm || { echo "the drag near the start did not move the start" >&2; "$BACKMUX_TEST_BIN" screenshot expterm >&2; return 1; }
  "$BACKMUX_TEST_BIN" send expterm -k Escape && wait_gone expterm 'Choose a file type' || { echo "Esc did not go back to the clip" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send expterm -k Enter -k Enter || return 1
  # The suffix follows the name. Reject a missing basename.
  "$BACKMUX_TEST_BIN" wait expterm --match '.html' --timeout 5000 >/dev/null || { echo "the filename did not show the extension" >&2; "$BACKMUX_TEST_BIN" screenshot expterm >&2; return 1; }
  "$BACKMUX_TEST_BIN" send expterm -k Enter || return 1
  "$BACKMUX_TEST_BIN" wait expterm --match 'Enter a filename.' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send expterm --text part || return 1
  "$BACKMUX_TEST_BIN" wait expterm --match 'part.html ' --timeout 5000 >/dev/null || { echo "the filename was not edited in place" >&2; "$BACKMUX_TEST_BIN" screenshot expterm >&2; return 1; }
  "$BACKMUX_TEST_BIN" send expterm -k C-u --text "$outdir/part.html" -k Enter || return 1
  "$BACKMUX_TEST_BIN" wait expterm --match 'Export complete' --timeout 10000 >/dev/null || { "$BACKMUX_TEST_BIN" screenshot expterm >&2; return 1; }
  # opened from the list: Enter goes back to it
  "$BACKMUX_TEST_BIN" send expterm -k Enter && wait_gone expterm 'Export complete' || return 1
  out_has 'Export saved' "$BACKMUX_TEST_BIN" screenshot expterm || { echo "the list is not back after the export" >&2; "$BACKMUX_TEST_BIN" screenshot expterm >&2; return 1; }
  "$BACKMUX_TEST_BIN" manager export exp html "$outdir/whole.html" 1 || return 1
  [ "$(wc -c <"$outdir/part.html")" -lt "$(wc -c <"$outdir/whole.html")" ] || { echo "the part is not smaller than the whole run" >&2; return 1; }
  # Esc on the bar cancels the export
  "$BACKMUX_TEST_BIN" send expterm x && "$BACKMUX_TEST_BIN" wait expterm --match 'Clip Selection' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send expterm -k Escape && wait_gone expterm 'Clip Selection' || { echo "Esc did not cancel the export" >&2; return 1; }
  out_has 'Record Manager' "$BACKMUX_TEST_BIN" screenshot expterm || return 1
  "$BACKMUX_TEST_BIN" end expterm exp >/dev/null 2>&1 || true
}

# The clip from the keyboard alone: a key hides the Clip Selection window
# and ? shows it again; Space switches the end that moves; Up moves it back
# one block and Down forward.
test_export_clip_keys() {
  "$BACKMUX_TEST_BIN" detach --name expk -- sh -c 'for i in $(seq 1 20); do echo "expk line $i"; sleep 0.1; done; exec cat' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait expk --match 'expk line 20' --timeout 10000 >/dev/null || return 1
  wait_ms expk 3500 # include a pause before checking playback
  start_term expkterm expk 100 24 || return 1
  "$BACKMUX_TEST_BIN" send expkterm -k C-Space -k r || return 1
  "$BACKMUX_TEST_BIN" wait expkterm --match '1 recorded run' --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" screenshot expkterm >&2; return 1; }
  "$BACKMUX_TEST_BIN" send expkterm x && "$BACKMUX_TEST_BIN" wait expkterm --match 'Block Adjustment' --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" screenshot expkterm >&2; return 1; }
  "$BACKMUX_TEST_BIN" send expkterm -k Space && wait_gone expkterm 'Clip Selection' || { echo "a key did not hide the Clip Selection window" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send expkterm '?' && "$BACKMUX_TEST_BIN" wait expkterm --match 'Clip Selection' --timeout 5000 >/dev/null || { echo "? did not show the Clip Selection window" >&2; return 1; }
  # Space chose the end: Up moves it back a block, the start stays
  "$BACKMUX_TEST_BIN" send expkterm -k Up -k Enter || return 1
  "$BACKMUX_TEST_BIN" wait expkterm --match 'HTML and MP4 use run 1, 00:00:00:00 to ' --timeout 5000 >/dev/null || { echo "Up did not move the end" >&2; "$BACKMUX_TEST_BIN" screenshot expkterm >&2; return 1; }
  "$BACKMUX_TEST_BIN" send expkterm -k Escape && wait_gone expkterm 'Choose a file type' || return 1
  # Space again: the start, which Down moves forward a block
  "$BACKMUX_TEST_BIN" send expkterm -k Space -k Down -k Enter || return 1
  "$BACKMUX_TEST_BIN" wait expkterm --regex 'HTML and MP4 use run 1, 00:00:0[0-9]:[0-9]{2} to ' --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" screenshot expkterm >&2; return 1; }
  ! out_has 'use run 1, 00:00:00:00 to' "$BACKMUX_TEST_BIN" screenshot expkterm || { echo "Down did not move the start" >&2; "$BACKMUX_TEST_BIN" screenshot expkterm >&2; return 1; }
  "$BACKMUX_TEST_BIN" send expkterm -k Escape && wait_gone expkterm 'Choose a file type' || return 1
  "$BACKMUX_TEST_BIN" send expkterm -k Escape && "$BACKMUX_TEST_BIN" wait expkterm --match 'Record Manager' --timeout 5000 >/dev/null || { echo "Esc did not cancel the export" >&2; "$BACKMUX_TEST_BIN" screenshot expkterm >&2; return 1; }
  "$BACKMUX_TEST_BIN" end expkterm expk >/dev/null 2>&1 || true
}
