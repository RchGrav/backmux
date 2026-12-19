# tests/test_viewer.sh - the log viewer (src/viewer), run on a file by
# tests/viewer_demo.c inside a backmux terminal and driven with keys.
# Sourced by test_backmux.sh, which registers these with run_test. Why a
# file of its own: the 500-line rule (AGENTS.md) - new tests go in files by
# area. The viewer is not yet part of backmux; these hold it working until
# the pane viewer uses it.

VIEWER_DEMO="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)/viewer-demo"

# A log of 30 lines: every fifth is an error line, the rest are requests.
viewer_log() {
  local i
  for i in $(seq 1 30); do
    if [ $((i % 5)) -eq 0 ]; then echo "ERR $i database connection pool exhausted retrying"
    else echo "ok $i request served from cache for user u$i"; fi
  done >"$1"
}

# view TERM FILE [flag...]: the viewer on FILE in a terminal of 80 by 14.
view() {
  local term="$1" file="$2"
  shift 2
  [ -x "$VIEWER_DEMO" ] || { echo "viewer-demo is not built (make viewer-demo)" >&2; return 1; }
  "$BACKMUX_TEST_BIN" -dt --size 80 14 --name "$term" -- "$VIEWER_DEMO" "$@" "$file" </dev/null >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait "$term" --match 'backmux logs: demo' --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" screenshot "$term" >&2; return 1; }
}

# saw TERM TEXT WHY: TEXT (taken literally) is on screen within 5 s, or WHY
# and the screen.
saw() {
  "$BACKMUX_TEST_BIN" wait "$1" --match "$2" --timeout 5000 >/dev/null || { echo "$3" >&2; "$BACKMUX_TEST_BIN" screenshot "$1" >&2; return 1; }
}

# Type to filter, Backspace relaxes it, Space excludes lines like the
# selected one, Ctrl-R resets, Esc leaves.
test_viewer_filters_and_excludes() {
  viewer_log "$TEST_ROOT/v.log" || return 1
  view vf "$TEST_ROOT/v.log" || return 1
  saw vf 'VIEWING EXITED' "the header does not say the process has ended" || return 1
  saw vf 'ok 1 request served' "the first page is not shown" || return 1
  # the header reaches the last column and keeps its last character
  [ "$("$BACKMUX_TEST_BIN" screenshot vf | head -1 | awk '{print length($0)}')" = 80 ] || { echo "the header lost a column" >&2; "$BACKMUX_TEST_BIN" screenshot vf | head -1 >&2; return 1; }
  "$BACKMUX_TEST_BIN" send vf "pool" || return 1
  saw vf 'filter: pool' "no filter row" || return 1
  wait_gone vf 'ok 1 request' || { echo "a line that does not match is still shown" >&2; "$BACKMUX_TEST_BIN" screenshot vf >&2; return 1; }
  out_has 'ERR 30 database' "$BACKMUX_TEST_BIN" screenshot vf || { echo "the matching lines are not all shown" >&2; "$BACKMUX_TEST_BIN" screenshot vf >&2; return 1; }
  "$BACKMUX_TEST_BIN" send vf -k Backspace -k Backspace -k Backspace -k Backspace || return 1
  saw vf 'ok 1 request served' "relaxing the filter did not bring the lines back" || return 1
  # the selection is on the first line, a request: Space excludes its kind
  "$BACKMUX_TEST_BIN" send vf -k Space || return 1
  saw vf 'ERR 30 database' "excluding requests did not leave the errors" || return 1
  if "$BACKMUX_TEST_BIN" screenshot vf | grep -q 'request served'; then echo "lines like the excluded one are still shown" >&2; "$BACKMUX_TEST_BIN" screenshot vf >&2; return 1; fi
  "$BACKMUX_TEST_BIN" send vf -k C-r || return 1
  saw vf 'ok 1 request served' "Ctrl-R did not reset the filters" || return 1
  "$BACKMUX_TEST_BIN" send vf -k Escape || return 1
  "$BACKMUX_TEST_BIN" wait vf --exit --timeout 5000 >/dev/null || { echo "Esc did not leave the viewer" >&2; return 1; }
  "$BACKMUX_TEST_BIN" delete vf >/dev/null 2>&1 || true
}

# The help shows the keys of the mode the viewer is in, and any key puts it
# away. Timestamps and line numbers come from the index: with none, the
# viewer shows neither, and says nothing false.
test_viewer_help_and_index() {
  viewer_log "$TEST_ROOT/v.log" || return 1
  view vh "$TEST_ROOT/v.log" || return 1
  "$BACKMUX_TEST_BIN" send vh -k C-h || return 1
  saw vh 'Exclude lines like the selected line' "the browse help is not shown" || return 1
  "$BACKMUX_TEST_BIN" send vh -k Down || return 1
  wait_gone vh 'Exclude lines like' || { echo "a key did not put the help away" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send vh -k C-l -k C-t || return 1
  "$BACKMUX_TEST_BIN" wait vh --idle 300 --timeout 3000 >/dev/null 2>&1 || true
  if "$BACKMUX_TEST_BIN" screenshot vh | grep -q '^\['; then echo "a prefix is shown with no index to take it from" >&2; "$BACKMUX_TEST_BIN" screenshot vh >&2; return 1; fi
  "$BACKMUX_TEST_BIN" kill vh >/dev/null 2>&1 || true
  # with an index: line numbers, then the time, then the same in UTC
  view vi "$TEST_ROOT/v.log" --index || return 1
  "$BACKMUX_TEST_BIN" send vi -k C-l || return 1
  saw vi '[      1] ok 1 request' "Ctrl-L did not number the lines" || return 1
  "$BACKMUX_TEST_BIN" send vi -k C-t -k C-u || return 1
  saw vi '[22:13:20Z] ok 1 request' "Ctrl-T and Ctrl-U did not show the time in UTC" || return 1
  "$BACKMUX_TEST_BIN" send vi -k C-y || return 1
  saw vi 'ERR | ERR 5 database' "Ctrl-Y did not show the source column" || return 1
  "$BACKMUX_TEST_BIN" kill vi >/dev/null 2>&1 || true
  # timing that was never recorded is labeled, not passed off as recorded
  view vm "$TEST_ROOT/v.log" --made-up-index || return 1
  saw vm 'timing reconstructed' "made-up timing is not labeled" || return 1
  "$BACKMUX_TEST_BIN" kill vm >/dev/null 2>&1 || true
  "$BACKMUX_TEST_BIN" delete vh vi vm >/dev/null 2>&1 || true
}

# Following: new lines appear at the tail; Up leaves the tail and End
# returns to it; when the process ends the header says how.
test_viewer_follows_a_growing_log() {
  viewer_log "$TEST_ROOT/f.log" || return 1
  rm -f "$TEST_ROOT/f.log.exited"
  view vt "$TEST_ROOT/f.log" --follow || return 1
  saw vt 'FOLLOWING ACTIVE' "the header does not say it is following" || return 1
  saw vt 'ERR 30 database' "the tail is not shown" || return 1
  echo "ok 31 a line written while following" >>"$TEST_ROOT/f.log"
  saw vt 'ok 31 a line written while following' "a new line did not appear at the tail" || return 1
  "$BACKMUX_TEST_BIN" send vt -k Up -k Up || return 1
  saw vt 'VIEWING ACTIVE' "Up did not leave the tail" || return 1
  "$BACKMUX_TEST_BIN" send vt -k End || return 1
  saw vt 'FOLLOWING ACTIVE' "End did not return to the tail" || return 1
  echo 3 >"$TEST_ROOT/f.log.exited"
  saw vt 'VIEWING EXITED (3)' "the header does not say the process ended with 3" || return 1
  "$BACKMUX_TEST_BIN" kill vt >/dev/null 2>&1 || true
  "$BACKMUX_TEST_BIN" delete vt >/dev/null 2>&1 || true
}

# Space pauses. A direction key resumes at real time. Repeating that key
# increases speed, and the other key reduces speed. Slash toggles the clock.
test_viewer_playback_transport() {
  viewer_log "$TEST_ROOT/p.log" || return 1
  view vp "$TEST_ROOT/p.log" --index --replay || return 1
  saw vp 'REPLAY' "the header does not say it is replaying" || return 1
  "$BACKMUX_TEST_BIN" send vp -k Space || return 1
  saw vp 'REPLAY PAUSED' "Space did not stop" || return 1
  local col row
  wait_mouse vp || return 1
  read -r col row < <(screen_pos vp '●') || return 1
  "$BACKMUX_TEST_BIN" send vp --mouse "press,$col,$row" --mouse "drag,43,$((row - 1))" || return 1
  saw vp '00:00:13:50' "Dragging the playhead did not seek" || return 1
  "$BACKMUX_TEST_BIN" send vp --mouse "release,43,$((row - 1))" || return 1
  saw vp 'REPLAY PAUSED' "Dragging did not leave playback paused" || return 1
  "$BACKMUX_TEST_BIN" send vp -k C-h || return 1
  saw vp 'Forward, faster each press; slower when going back' "the playback help is not the playback keys" || return 1
  "$BACKMUX_TEST_BIN" send vp -k Down || return 1
  # A direction key resumes at real time.
  "$BACKMUX_TEST_BIN" send vp . || return 1
  wait_gone vp 'REPLAY PAUSED' || { echo "Period did not resume playback" >&2; "$BACKMUX_TEST_BIN" screenshot vp >&2; return 1; }
  "$BACKMUX_TEST_BIN" send vp . || return 1
  saw vp '▶ 1.57×' "a second . did not speed up to 1.57" || return 1
  # the transport row: a timecode that rolls while playback moves, counting
  # frames 00 to 59
  local a b
  a=$("$BACKMUX_TEST_BIN" screenshot vp | grep -oE '[0-9]{2}:[0-9]{2}:[0-9]{2}:[0-5][0-9] ' | head -1)
  "$BACKMUX_TEST_BIN" wait vp --match 'NOT-ON-SCREEN' --timeout 400 >/dev/null 2>&1 || true
  b=$("$BACKMUX_TEST_BIN" screenshot vp | grep -oE '[0-9]{2}:[0-9]{2}:[0-9]{2}:[0-5][0-9] ' | head -1)
  [ -n "$a" ] && [ "$a" != "$b" ] || { echo "the timecode did not roll: '$a' then '$b'" >&2; "$BACKMUX_TEST_BIN" screenshot vp >&2; return 1; }
  # / puts the timecode over the page in large digits, and takes it away
  "$BACKMUX_TEST_BIN" send vp / || return 1
  saw vp '██████' "/ did not show the large timecode" || return 1
  "$BACKMUX_TEST_BIN" send vp / || return 1
  wait_gone vp '██████' || { echo "/ did not take the large timecode away" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send vp , || return 1
  saw vp '▶ .999×' "the other key did not slow down, still going forward" || return 1
  # Space stops; then , twice: backward at real time, then faster
  "$BACKMUX_TEST_BIN" send vp -k Space || return 1
  saw vp 'REPLAY PAUSED' "Space did not stop the second time" || return 1
  # stopped, the timecode stands still
  a=$("$BACKMUX_TEST_BIN" screenshot vp | grep -oE '[0-9]{2}:[0-9]{2}:[0-9]{2}:[0-5][0-9] ' | head -1)
  "$BACKMUX_TEST_BIN" wait vp --match 'NOT-ON-SCREEN' --timeout 400 >/dev/null 2>&1 || true
  b=$("$BACKMUX_TEST_BIN" screenshot vp | grep -oE '[0-9]{2}:[0-9]{2}:[0-9]{2}:[0-5][0-9] ' | head -1)
  [ -n "$a" ] && [ "$a" = "$b" ] || { echo "the timecode moved while stopped: '$a' then '$b'" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send vp , || return 1
  saw vp '◀ 1.00×' "from a stop , did not start backward at real time" || return 1
  "$BACKMUX_TEST_BIN" send vp , || return 1
  saw vp '◀ 1.57×' "a second , did not speed up backward" || return 1
  "$BACKMUX_TEST_BIN" send vp -k End || return 1
  saw vp 'ERR 30 database' "End did not go to the end of the recording" || return 1
  saw vp '00:00:29:00 ━' "at the end the timecode is not the length of the recording" || return 1
  saw vp '00:00:29:00 ' "at the end the timecode is not the length of the recording" || return 1
  "$BACKMUX_TEST_BIN" send vp -k Escape || return 1
  saw vp 'VIEWING EXITED' "Esc did not go back to browsing" || return 1
  "$BACKMUX_TEST_BIN" kill vp >/dev/null 2>&1 || true
  "$BACKMUX_TEST_BIN" delete vp >/dev/null 2>&1 || true
}
