# tests/test_export.sh - exporting from the Record Manager: x chooses the
# part of the run on the player's bar (Trim: a press drags the nearer end), then the file
# type, then the filename, which starts as the suggestion and is a text
# field. Sourced by test_backmux.sh, which registers these with run_test;
# its helpers (start_term, wait_ms, wait_gone, out_has) are used here. Why a
# file of its own: the 500-line rule (AGENTS.md).

# The column and row of text $2 on terminal $1's screen.
text_at() {
  "$BACKMUX_TEST_BIN" peek "$1" --json | python3 -c '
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
  local tc ec row x0 x1
  "$BACKMUX_TEST_BIN" detach --name exp -- sh -c 'for i in $(seq 1 20); do echo "exp line $i"; sleep 0.1; done; exec cat' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait exp --match 'exp line 20' --timeout 10000 >/dev/null || return 1
  wait_ms exp 3500 # a second is written two seconds after it ends
  start_term expterm exp 100 24 || return 1
  "$BACKMUX_TEST_BIN" send expterm -k C-Space -k r || return 1
  "$BACKMUX_TEST_BIN" wait expterm --match '1 recorded run' --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" peek expterm >&2; return 1; }
  "$BACKMUX_TEST_BIN" send expterm x && "$BACKMUX_TEST_BIN" wait expterm --match 'Trim' --timeout 5000 >/dev/null || { echo "x did not open the part to export" >&2; "$BACKMUX_TEST_BIN" peek expterm >&2; return 1; }
  read -r tc row < <(text_at expterm 'Trim') && read -r ec _ < <(text_at expterm 'Enter') || return 1
  x0=$((tc + 5)) x1=$((ec - 2)) # the bar's first and last columns
  "$BACKMUX_TEST_BIN" send expterm --mouse "click,$((x0 + (x1 - x0) * 3 / 4)),$row" || return 1
  "$BACKMUX_TEST_BIN" send expterm --mouse "press,$((x0 + (x1 - x0) / 8)),$row" --mouse "drag,$((x0 + (x1 - x0) / 4)),$row" --mouse "release,$((x0 + (x1 - x0) / 4)),$row" || return 1
  "$BACKMUX_TEST_BIN" send expterm -k Enter || return 1
  "$BACKMUX_TEST_BIN" wait expterm --regex 'HTML and MP4 use run 1, 00:00:0[0-9]:[0-9]{2} to 00:00:0[0-9]:[0-9]{2}\.' --timeout 5000 >/dev/null || { echo "the file type step does not name the part" >&2; "$BACKMUX_TEST_BIN" peek expterm >&2; return 1; }
  ! out_has 'use run 1, 00:00:00:00 to' "$BACKMUX_TEST_BIN" peek expterm || { echo "the drag near the start did not move the start" >&2; "$BACKMUX_TEST_BIN" peek expterm >&2; return 1; }
  "$BACKMUX_TEST_BIN" send expterm -k Escape && "$BACKMUX_TEST_BIN" wait expterm --match 'Trim' --timeout 5000 >/dev/null || { echo "Esc did not go back to the part" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send expterm -k Enter -k Enter || return 1
  # the filename starts as the suggestion, and is edited in place
  "$BACKMUX_TEST_BIN" wait expterm --match 'recording.html' --timeout 5000 >/dev/null || { echo "the filename did not start as the suggestion" >&2; "$BACKMUX_TEST_BIN" peek expterm >&2; return 1; }
  "$BACKMUX_TEST_BIN" send expterm -k Home --text part- -k End -k BSpace --text l || return 1
  "$BACKMUX_TEST_BIN" wait expterm --match 'part-recording.html ' --timeout 5000 >/dev/null || { echo "the filename was not edited in place" >&2; "$BACKMUX_TEST_BIN" peek expterm >&2; return 1; }
  "$BACKMUX_TEST_BIN" send expterm -k C-u --text "$TEST_ROOT/part.html" -k Enter || return 1
  "$BACKMUX_TEST_BIN" wait expterm --match 'Export complete' --timeout 10000 >/dev/null || { "$BACKMUX_TEST_BIN" peek expterm >&2; return 1; }
  # opened from the list: Enter goes back to it
  "$BACKMUX_TEST_BIN" send expterm -k Enter && wait_gone expterm 'Export complete' || return 1
  out_has 'Export saved' "$BACKMUX_TEST_BIN" peek expterm || { echo "the list is not back after the export" >&2; "$BACKMUX_TEST_BIN" peek expterm >&2; return 1; }
  "$BACKMUX_TEST_BIN" manager export exp html "$TEST_ROOT/whole.html" 1 || return 1
  [ "$(wc -c <"$TEST_ROOT/part.html")" -lt "$(wc -c <"$TEST_ROOT/whole.html")" ] || { echo "the part is not smaller than the whole run" >&2; return 1; }
  # Esc on the bar cancels the export
  "$BACKMUX_TEST_BIN" send expterm x && "$BACKMUX_TEST_BIN" wait expterm --match 'Trim' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send expterm -k Escape && wait_gone expterm 'Trim' || { echo "Esc did not cancel the export" >&2; return 1; }
  out_has 'Record Manager' "$BACKMUX_TEST_BIN" peek expterm || return 1
  "$BACKMUX_TEST_BIN" end expterm exp >/dev/null 2>&1 || true
}

# A screen program that keeps drawing never pauses long enough for an idle
# marker; the run's end still keeps up with it, so runs and export cover
# the whole time the player shows (the screen itself is in NAME.th5).
test_run_end_follows_a_busy_screen() {
  "$BACKMUX_TEST_BIN" detach --size 80 24 --name busy -- sh -c '
    printf "\033[2J"; i=0
    while [ $i -lt 120 ]; do printf "\033[H%s" $i; i=$((i+1)); sleep 0.05; done; exec cat' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait busy --regex '^1[01][0-9]' --timeout 20000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" manager runs busy --json >"$TEST_ROOT/busy.runs" || return 1
  "$BACKMUX_TEST_BIN" end busy >/dev/null 2>&1
  python3 - "$TEST_ROOT/busy.runs" <<'PYTEST' || return 1
import json, sys
runs = json.load(open(sys.argv[1]))
assert len(runs) == 1 and runs[0]["end_ns"] - runs[0]["start_ns"] >= 3_000_000_000, runs
PYTEST
}
