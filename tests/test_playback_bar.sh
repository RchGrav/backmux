# tests/test_playback_bar.sh - the playback bar's progress bar. Sourced by
# test_backmux.sh, which registers these with run_test; its helpers
# (start_term, and wait_ms from test_record.sh) are used here, and
# played_cursor here is used by test_record.sh. Why a file of its own: the
# 500-line rule (AGENTS.md) - new tests go in files by area.

# TERM attached to PROCESS plays its recording, paused, and its bar is
# clicked at columns 1, 2, 3 ... from its start. Where a click lands depends
# on the recording's length, which grows (an idle marker every 5 s), so each
# is judged by the time the bar shows (frames, 60 a second). A cursor that
# blinks is shown in the first half of each second. blink: idle-screen's
# blinking cursor at (4,6), shown and not. hide: idle-lines' cursor at (0,9)
# (a line of text keeps no cursor shape, so it blinks), shown before 1.5 s
# and hidden after. Both cases of KIND must be seen.
played_cursor() {
  local term="$1" kind="$3" col row x f want seen=" " n=0
  start_term "$term" "$2" 96 22 || return 1
  "$BACKMUX_TEST_BIN" send "$term" -k C-Space -k ',' || return 1
  "$BACKMUX_TEST_BIN" wait "$term" --match PAUSED --timeout 5000 >/dev/null || return 1
  read -r col row < <(screen_pos "$term" PAUSED) || return 1
  col=$((col + 22)) # the progress bar starts 22 columns after PAUSED, on its row
  wait_mouse "$term" || return 1
  for x in 1 2 3 4 5 6 8 10 13 16 21 26 34 38 41; do
    "$BACKMUX_TEST_BIN" send "$term" --mouse "press,$((col + x)),$row" --mouse "release,$((col + x)),$row" || return 1
    "$BACKMUX_TEST_BIN" wait "$term" --idle 200 --timeout 5000 >/dev/null || return 1
    f=$("$BACKMUX_TEST_BIN" screenshot "$term" | awk '/PAUSED/ {sub(/.*PAUSED */, ""); split($1, t, ":"); print ((t[1] * 60 + t[2]) * 60 + t[3]) * 60 + t[4]; exit}')
    case "$kind:$(( f % 60 < 30 )):$(( f < 84 ? 1 : f > 120 ? 2 : 0 ))" in
      blink:1:*) want='"row": 4, "col": 6, "visible": true' ;;
      blink:0:*) want='"row": 4, "col": 6, "visible": false' ;;
      hide:1:1) want='"row": 0, "col": 9, "visible": true' ;;
      hide:1:2) want='"visible": false' ;;
      *) continue ;; # around the hide, or the blink's other half
    esac
    out_has "\"cursor\": {.*$want}" "$BACKMUX_TEST_BIN" screenshot "$term" --json || { echo "$term at frame $f: not $want" >&2; "$BACKMUX_TEST_BIN" screenshot "$term" --json >&2; return 1; }
    case "$seen" in *" $want "*) ;; *) seen="$seen$want " n=$((n + 1)) ;; esac
    [ "$n" -lt 2 ] || return 0
  done
  echo "$term: the clicks did not land in both cases (seen:$seen)" >&2
  return 1
}

# Pane playback of a pane that goes on printing: the recording grows while
# it plays back, but the progress bar keeps the end it opened with, so the
# bar does not move while playback is paused. It used to measure against
# the whole recording so far and jump back each time it read the recording
# again (every 500 ms).
test_playback_bar_keeps_its_end() {
  local before after
  "$BACKMUX_TEST_BIN" detach --size 90 20 --name pg -- /bin/sh >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send pg 'while :; do date +%N; sleep 0.1; done' -k Enter || return 1
  wait_ms pg 4000
  start_term pgterm pg 90 20 || return 1
  "$BACKMUX_TEST_BIN" send pgterm -k C-Space -k ',' && "$BACKMUX_TEST_BIN" wait pgterm --match 'PAUSED' --timeout 5000 >/dev/null || return 1
  before=$("$BACKMUX_TEST_BIN" screenshot pgterm | tail -1)
  wait_ms pgterm 2500
  after=$("$BACKMUX_TEST_BIN" screenshot pgterm | tail -1)
  [ "$before" = "$after" ] || { printf 'the paused playback bar moved:\n%s\n%s\n' "$before" "$after" >&2; return 1; }
  "$BACKMUX_TEST_BIN" end pgterm pg >/dev/null 2>&1 || true
}

# Both players use the same controls. Resolve the pointer positions from
# the screen so a click targets the actual label in each layout.
check_playback_tools() {
  local term=$1 b=$BACKMUX_TEST_BIN x y left
  "$b" wait "$term" --match 'Jog' --timeout 5000 >/dev/null || return 1
  wait_mouse "$term" || return 1
  read -r x y < <(screen_pos "$term" Jog) || return 1
  "$b" send "$term" -k End --mouse "click,$x,$y" || return 1
  "$b" wait "$term" --match 'Drag ↔' --timeout 5000 >/dev/null || return 1
  read -r left y < <(screen_pos "$term" '↔  Jog') || return 1
  "$b" send "$term" --mouse "press,$left,$y" --mouse "drag,8,$y" --mouse "release,8,$y" || return 1
  "$b" wait "$term" --regex '^ {1,10}↔  Jog' --timeout 5000 >/dev/null || return 1
  read -r x y < <(screen_pos "$term" 'Pause') || return 1
  x=$((x+2))
  y=$((y-1))
  "$b" send "$term" --mouse "press,$((x-1)),$y" || return 1
  "$b" wait "$term" --match '◀ .001×' --timeout 5000 >/dev/null || return 1
  "$b" send "$term" --mouse "drag,$x,$y" || return 1
  "$b" wait "$term" --match PAUSED --timeout 5000 >/dev/null || return 1
  "$b" send "$term" -k Home --mouse "drag,$((x+1)),$y" --mouse "release,$((x+1)),$y" || return 1
  "$b" wait "$term" --match '▶ .001×' --timeout 5000 >/dev/null || return 1
  "$b" send "$term" -k End -k Escape || return 1
  wait_gone "$term" 'Drag ↔' || return 1
  read -r x y < <(screen_pos "$term" Search) || return 1
  "$b" send "$term" --mouse "click,$x,$y" 'tick 4' || return 1
  "$b" wait "$term" --match 'Find tick 4' --timeout 5000 >/dev/null || return 1
  "$b" send "$term" -k Enter || return 1
  "$b" wait "$term" --match PAUSED --timeout 5000 >/dev/null || return 1
  out_has '^tick 4' "$b" screenshot "$term" || return 1
  if [ "$term" = manager-play ]; then
    "$b" resize "$term" 23 12 || return 1
    "$b" send "$term" j || return 1
    "$b" wait "$term" --match 'Pause' --timeout 5000 >/dev/null || return 1
    out_has 'PAUSED' "$b" screenshot "$term" || return 1
    "$b" send "$term" j || return 1
  fi
}
