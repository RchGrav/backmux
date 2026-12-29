# tests/test_record.sh - the screen recording the broker writes for every
# terminal (src/console/record.c): <id>.runs beside the log, in libth's
# format. Sourced by test_backmux.sh, which registers these with run_test.
# Why a file of its own: the 500-line rule (AGENTS.md) - new tests go in
# files by area.
#
# The recordings are read back with crates/libth/examples/th6_text.rs
# (make builds it for the suite), which prints the screen an archive holds at
# a moment, or the first moment the screen shows a text.

if [ -z "${TH6_TEXT:-}" ]; then
  _th6_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
  _th6_pref="${BACKMUX_CARGO_PROFILE:-${CARGO_PROFILE:-}}"
  for _th6_cand in \
    ${_th6_pref:+"$_th6_root/target/$_th6_pref/examples/th6_text"} \
    "$_th6_root/target/dev-fast/examples/th6_text" \
    "$_th6_root/target/release/examples/th6_text" \
    "$_th6_root/target/release-size/release/examples/th6_text"; do
    if [ -x "$_th6_cand" ]; then
      if [ -z "${TH6_TEXT:-}" ] || [ "$_th6_cand" -nt "$TH6_TEXT" ]; then
        TH6_TEXT="$_th6_cand"
      fi
      [ -z "$_th6_pref" ] || break
    fi
  done
  TH6_TEXT="${TH6_TEXT:-$_th6_root/target/release/examples/th6_text}"
  unset _th6_root _th6_pref _th6_cand
fi

# recording_of NAME: the path of NAME's recording.
recording_of() {
  local file
  file=$("$BACKMUX_TEST_BIN" info --json "$1" | python3 -c '
import json, pathlib, sys
print(pathlib.Path(json.load(sys.stdin)["log_path"]).with_suffix(".runs"))') || return 1
  [ -f "$file" ] && printf '%s\n' "$file"
}

# wait_ms TERM MS: let MS pass, watching TERM (the suite does not sleep blind).
wait_ms() { "$BACKMUX_TEST_BIN" wait "$1" --match 'NO-SUCH-TEXT-ON-SCREEN' --timeout "$2" >/dev/null 2>&1 || true; }

# A terminal is recorded from its start, with nothing asked for: the
# recording holds each moment as it was, and its end is the live screen.
test_terminal_is_recorded() {
  [ -x "$TH6_TEXT" ] || { echo "th6_text is not built (make test builds it)" >&2; return 1; }
  "$BACKMUX_TEST_BIN" detach --size 60 10 --name rec -- /bin/sh >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send rec "printf 'first-line\\n\\nblank-tail\\n'" -k Enter || return 1
  "$BACKMUX_TEST_BIN" wait rec --regex '^first-line$' --timeout 5000 >/dev/null || return 1
  wait_ms rec 2300
  "$BACKMUX_TEST_BIN" send rec 'echo second-line' -k Enter || return 1
  "$BACKMUX_TEST_BIN" wait rec --regex '^second-line$' --timeout 5000 >/dev/null || return 1
  wait_ms rec 3500 # include a pause before checking playback
  local f
  f=$(recording_of rec)
  [ -s "$f" ] || { echo "no recording beside the log" >&2; find "$HOME/.local/state/backmux" >&2; return 1; }
  # the end of the recording is the screen as it is: the shell's lines, laid
  # out at its size
  "$TH6_TEXT" "$f" --size 60x10 >"$TEST_ROOT/rec.end" || return 1
  "$BACKMUX_TEST_BIN" screenshot rec >"$TEST_ROOT/rec.live" || return 1
  grep -qx 'second-line' "$TEST_ROOT/rec.end" || { echo "the recording does not end on the live screen" >&2; cat "$TEST_ROOT/rec.end" >&2; return 1; }
  python3 - "$TEST_ROOT/rec.end" <<'PY' || return 1
import pathlib, sys
lines = pathlib.Path(sys.argv[1]).read_text().splitlines()
start = lines.index("first-line")
assert lines[start:start + 3] == ["first-line", "", "blank-tail"]
PY
  [ "$(grep -v '^#' "$TEST_ROOT/rec.end" | sed -e :a -e '/^\n*$/{$d;N;ba' -e '}')" = "$(sed -e :a -e '/^\n*$/{$d;N;ba' -e '}' "$TEST_ROOT/rec.live")" ] ||
    { echo "the recording's last screen differs from screenshot" >&2; cat "$TEST_ROOT/rec.end" "$TEST_ROOT/rec.live" >&2; return 1; }
  # each moment as it was: the second line appears over two seconds after
  # the first, and just before it the screen has the first line only
  local a b
  a=$("$TH6_TEXT" "$f" --size 60x10 --when first-line) || { echo "first-line is never on the recorded screen" >&2; return 1; }
  b=$("$TH6_TEXT" "$f" --size 60x10 --when second-line) || { echo "second-line is never on the recorded screen" >&2; return 1; }
  awk -v a="$a" -v b="$b" 'BEGIN { exit !(b - a >= 2.0) }' || { echo "second-line at $b s is not 2 s after first-line at $a s" >&2; return 1; }
  "$TH6_TEXT" "$f" "$(awk -v b="$b" 'BEGIN { print b - 0.3 }')" --size 60x10 >"$TEST_ROOT/rec.mid" || return 1
  grep -qx 'first-line' "$TEST_ROOT/rec.mid" || { echo "the moment before lacks the first line" >&2; cat "$TEST_ROOT/rec.mid" >&2; return 1; }
  ! grep -q 'second-line' "$TEST_ROOT/rec.mid" || { echo "the second line is on the screen before it was typed" >&2; return 1; }
  "$BACKMUX_TEST_BIN" end rec >/dev/null 2>&1 || true
}

# A full-screen program and a resize are in the recording: the alternate
# screen as screens at its size while it was up, the shell around it as
# lines, which have no size of their own.
test_recording_resize_and_full_screen() {
  [ -x "$TH6_TEXT" ] || { echo "th6_text is not built (make test builds it)" >&2; return 1; }
  "$BACKMUX_TEST_BIN" detach --size 60 10 --name rec2 -- /bin/sh >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send rec2 "printf '\\033[?1049h\\033[HFULL-SCREEN-%s' HERE; sleep 1; printf '\\033[?1049l'; echo back-again" -k Enter || return 1
  "$BACKMUX_TEST_BIN" wait rec2 --regex '^back-again$' --timeout 8000 >/dev/null || { "$BACKMUX_TEST_BIN" screenshot rec2 >&2; return 1; }
  "$BACKMUX_TEST_BIN" resize rec2 72 12 >/dev/null 2>&1 || return 1
  "$BACKMUX_TEST_BIN" send rec2 'echo after-resize' -k Enter || return 1
  "$BACKMUX_TEST_BIN" wait rec2 --regex '^after-resize$' --timeout 5000 >/dev/null || return 1
  local f
  f=$(recording_of rec2)
  # ending the terminal closes the recording: all of it is readable at once
  "$BACKMUX_TEST_BIN" end rec2 >/dev/null 2>&1 || return 1
  "$BACKMUX_TEST_BIN" wait rec2 --exit --timeout 8000 >/dev/null 2>&1 || true
  # Leaving the alternate buffer restores the primary screen.
  "$TH6_TEXT" "$f" --size 72x12 >"$TEST_ROOT/rec2.end" || return 1
  head -1 "$TEST_ROOT/rec2.end" | grep -q '^# 72x12 buffer 0 ' || { echo "the recording does not end on the shell's primary screen" >&2; head -1 "$TEST_ROOT/rec2.end" >&2; return 1; }
  grep -qx 'back-again' "$TEST_ROOT/rec2.end" && grep -qx 'after-resize' "$TEST_ROOT/rec2.end" || { echo "the lines around the full-screen program are not in the recording" >&2; cat "$TEST_ROOT/rec2.end" >&2; return 1; }
  local t
  t=$("$TH6_TEXT" "$f" --when FULL-SCREEN-HERE) || { echo "the full-screen moment is not in the recording" >&2; return 1; }
  [[ "$("$TH6_TEXT" "$f" "$t")" == '# 60x10 buffer 1 '* ]] || { echo "the full-screen moment is not 60x10 on the alternate screen" >&2; "$TH6_TEXT" "$f" "$t" | head -1 >&2; return 1; }

  "$BACKMUX_TEST_BIN" detach --name synchronized -- /bin/sh -c '
    printf "\033[?1049h\033[HFRAME-BEFORE"
    sleep 0.2
    printf "\033[?2026h\033[HFRAME-HIDDEN"
    sleep 0.2
    printf "\033[HFRAME-AFTER \033[?2026l"
    sleep 0.2
    printf "\033[?1049lreturned to the main screen\n"
  ' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait synchronized --timeout 5000 >/dev/null || return 1
  f=$(recording_of synchronized)
  "$TH6_TEXT" "$f" --when FRAME-BEFORE >/dev/null || return 1
  "$TH6_TEXT" "$f" --when FRAME-AFTER >/dev/null || return 1
  if "$TH6_TEXT" "$f" --when FRAME-HIDDEN >/dev/null; then
    echo "playback displayed a partially synchronized update" >&2
    return 1
  fi

  "$BACKMUX_TEST_BIN" detach --size 60 10 --name syncgrid -- /bin/sh -c '
    printf "\033[Hkeep\033[3;1Hleft-OLD-right"
    printf "\033[?2026h\033[3;6HNEW\033[9;1Hbottom\033[?2026l"
    printf "\033[?2026h\033[3;6HNEW\033[?2026l\033[?2026h\033[5;5H\033[?2026l"
  ' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait syncgrid --timeout 5000 >/dev/null || return 1
  f=$(recording_of syncgrid)
  "$TH6_TEXT" "$f" >"$TEST_ROOT/syncgrid.frame" || return 1
  [[ $(sed -n '2p' "$TEST_ROOT/syncgrid.frame") == keep ]] || return 1
  [[ $(sed -n '4p' "$TEST_ROOT/syncgrid.frame") == left-NEW-right ]] || return 1
  [[ $(sed -n '10p' "$TEST_ROOT/syncgrid.frame") == bottom ]] || return 1

  "$BACKMUX_TEST_BIN" detach --size 60 10 --name primary -- /bin/sh -c '
    echo earlier-line; sleep 0.2
    printf "\033[H\033[2JPRIMARY-FRAME"; sleep 0.2
    printf "\033csubsequent-line\n"
  ' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait primary --timeout 5000 >/dev/null || return 1
  f=$(recording_of primary)
  t=$("$TH6_TEXT" "$f" --when PRIMARY-FRAME) || return 1
  "$TH6_TEXT" "$f" "$t" >"$TEST_ROOT/primary.frame" || return 1
  head -1 "$TEST_ROOT/primary.frame" | grep -q '^# 60x10 buffer 0 ' || return 1
  grep -qx PRIMARY-FRAME "$TEST_ROOT/primary.frame" || return 1
  if grep -qx earlier-line "$TEST_ROOT/primary.frame"; then return 1; fi
  "$TH6_TEXT" "$f" | grep -qx subsequent-line
}

# shellcheck source=tests/test_record_exports.sh
. "$(dirname "${BASH_SOURCE[0]}")/test_record_exports.sh"

# Open the manager before the service starts. No input should be needed to
# show the new row. The click uses the Ended tab in the 84 by 20 grid.
manager_watch_service() {
  local bm="$BACKMUX_TEST_BIN"
  "$bm" detach --name watching --size 84 20 -- "$BACKMUX_TEST_REAL_BIN" manager >/dev/null || return 1
  "$bm" wait watching --match 'watching' --timeout 5000 >/dev/null || return 1
  "$bm" -dw --name keeper -- /bin/sleep 240 >/dev/null || return 1
  "$bm" wait watching --match 'keeper' --timeout 5000 >/dev/null || return 1
  "$bm" send watching --mouse click,18,6 || return 1
  "$bm" wait watching --match 'No ended processes' --timeout 5000 >/dev/null || return 1
  "$bm" resize watching 22 9 >/dev/null || return 1
  "$bm" wait watching --match 'Resize to 24x10' --timeout 5000 >/dev/null || return 1
  "$bm" resize watching 24 10 >/dev/null || return 1
  "$bm" wait watching --match 'Ended 0' --timeout 5000 >/dev/null || return 1
  "$bm" send watching /absent -k Enter || return 1
  "$bm" wait watching --match 'Esc Clear filter' --timeout 5000 >/dev/null || return 1
  "$bm" send watching q || return 1
  "$bm" wait watching --exit --timeout 5000 >/dev/null
}

test_manager_service_and_home() {
  local a="$TEST_ROOT/home-a" b="$TEST_ROOT/home-b"
  mkdir -p "$a" "$b" || return 1
  manager_watch_service || { "$BACKMUX_TEST_BIN" screenshot watching >&2; return 1; }
  "$BACKMUX_TEST_BIN" purge all >/dev/null || return 1
  out_has 'true' "$BACKMUX_TEST_BIN" inspect --format '{{.State.Running}}' keeper || return 1
  "$BACKMUX_TEST_BIN" manager unprotect keeper session || return 1
  "$BACKMUX_TEST_BIN" purge all >/dev/null || return 1
  if "$BACKMUX_TEST_BIN" inspect keeper >/dev/null 2>&1; then return 1; fi
  if "$BACKMUX_TEST_BIN" manager show keeper >/dev/null 2>&1; then echo "purge all left a new log that was not kept" >&2; return 1; fi

  "$BACKMUX_TEST_BIN" detach --name homesource -e "HOME=$b" -- sh -c 'echo source; exec cat' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" detach --name homeuser -e "HOME=$a" -- sh -c 'printf "HOME=%s\n" "$HOME"' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait homeuser --exit --timeout 5000 >/dev/null || return 1
  out_has "HOME=$a" "$BACKMUX_TEST_BIN" logs homeuser || return 1
  "$BACKMUX_TEST_BIN" manager save homeuser >/dev/null || return 1
  "$BACKMUX_TEST_BIN" manager unset homeuser home || return 1
  "$BACKMUX_TEST_BIN" manager relaunch homeuser homesource >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait homeuser --exit --timeout 5000 >/dev/null || return 1
  out_has "HOME=$b" "$BACKMUX_TEST_BIN" logs homeuser || return 1
  "$BACKMUX_TEST_BIN" detach --name editrun -- /bin/sh -c 'echo BEFORE; sleep 240' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait editrun --match BEFORE --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" manager set editrun args -- -c 'echo AFTER' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" manager show editrun >/dev/null || return 1
  "$BACKMUX_TEST_BIN" end editrun >/dev/null && "$BACKMUX_TEST_BIN" manager relaunch editrun >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait editrun --exit --timeout 5000 >/dev/null || return 1
  out_has '^AFTER' "$BACKMUX_TEST_BIN" logs editrun || return 1
  "$BACKMUX_TEST_BIN" end homesource >/dev/null || return 1

  if [ "$ROOT_ACTOR_AVAILABLE" -eq 1 ]; then
    as_root "$BACKMUX_TEST_REAL_BIN" -dw --system --name managerroot -- /bin/sleep 240 >/dev/null || return 1
    as_root "$BACKMUX_TEST_REAL_BIN" manager --system save managerroot >/dev/null || return 1
    as_root "$BACKMUX_TEST_REAL_BIN" manager --system set managerroot args=120 >/dev/null || return 1
    out_has '^IDENTITY' as_root "$BACKMUX_TEST_REAL_BIN" manager --system show managerroot || return 1
    as_root "$BACKMUX_TEST_REAL_BIN" end system:managerroot >/dev/null || return 1
  fi
}

# Verify idle storage, blink phases, and explicit cursor hiding in playback.
test_idle_recording_markers_and_cursor() {
  "$BACKMUX_TEST_BIN" detach --size 96 22 --name idle-lines -- /bin/sh -c '
    printf "idle line"; sleep 1.5; printf "\033[?25l"; exec sleep 40
  ' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" detach --size 96 22 --name idle-screen -- /bin/sh -c '
    printf "\033[?1049h\033[Hidle screen\033[5;7H\033[5 q\033[?25h"; exec sleep 40
  ' >/dev/null || return 1
  local logical spatial
  logical=$(recording_of idle-lines)
  spatial=$(recording_of idle-screen)
  "$BACKMUX_TEST_BIN" wait idle-screen --match 'idle screen' --timeout 5000 || return 1
  "$BACKMUX_TEST_BIN" wait idle-lines --match 'idle line' --timeout 5000 || return 1
  wait_ms idle-lines 2000 # let the test program hide the cursor
  python3 - "$TH6_TEXT" "$logical" "$spatial" <<'CHECK' || return 1
import os, pathlib, subprocess, sys, time

reader, *paths = sys.argv[1:]
idle_wait_s = float(os.environ.get("BACKMUX_IDLE_WAIT_S", "10.5"))
def snapshot():
    result = {}
    for path, label in zip(paths, ('idle line', 'idle screen')):
        rows = subprocess.check_output([reader, path], text=True).splitlines()
        assert label in rows[1:], (label, rows)
        archive = pathlib.Path(path)
        for f in archive.parent.glob(archive.stem + '.*'):
            st = f.stat()
            result[f] = (st.st_size, st.st_mtime_ns)
        chunks = list(archive.with_suffix('.pinot').glob('*/*_*'))
        assert archive in result and chunks and not archive.with_suffix('.th6').exists()
        for chunk in chunks:
            st = chunk.stat()
            result[chunk] = (st.st_size, st.st_mtime_ns)
    return result

before = snapshot()
time.sleep(idle_wait_s) # span two former marker intervals and 168 beats (default 10.5 s)
after = snapshot()
assert before == after, (before, after)
CHECK

  played_cursor idle-view idle-screen blink || return 1
  played_cursor idle-line-view idle-lines hide || return 1
  "$BACKMUX_TEST_BIN" end idle-line-view idle-view idle-screen idle-lines >/dev/null || return 1
}

# Playback opens at the newest recorded frame. Verify speed adjustments,
# reversal, seeking on the progress bar, and return to the live pane.
test_playback_of_a_pane() {
  "$BACKMUX_TEST_BIN" detach --size 90 20 --name pb -- /bin/sh >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send pb 'trap "echo UNEXPECTED-RESIZE" WINCH' -k Enter || return 1
  "$BACKMUX_TEST_BIN" send pb 'for i in 1 2 3 4 5 6 7 8; do echo "tick $i"; sleep 0.5; done; echo LOOP"-"OVER' -k Enter || return 1
  "$BACKMUX_TEST_BIN" wait pb --regex '^LOOP-OVER$' --timeout 15000 >/dev/null || { "$BACKMUX_TEST_BIN" screenshot pb >&2; return 1; }
  wait_ms pb 3500 # include a pause before checking playback
  start_term pbterm pb 90 20 || return 1
  "$BACKMUX_TEST_BIN" send pbterm -k C-Space -k ',' && "$BACKMUX_TEST_BIN" wait pbterm --match 'Esc Live' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait pbterm --match 'PAUSED' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait pbterm --match '00:00:00:00' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send pbterm -k End || return 1
  "$BACKMUX_TEST_BIN" wait pbterm --match 'PAUSED' --timeout 5000 >/dev/null || return 1
  out_has '^LOOP-OVER$' "$BACKMUX_TEST_BIN" screenshot pbterm || return 1
  "$BACKMUX_TEST_BIN" send pbterm -k Left || return 1
  "$BACKMUX_TEST_BIN" wait pbterm --regex '◀ 1/128×.*Reverse' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send pbterm -k Left || return 1
  "$BACKMUX_TEST_BIN" wait pbterm --match '◀ 1/64×' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send pbterm -k Right || return 1
  "$BACKMUX_TEST_BIN" wait pbterm --regex '◀ 1/128×.*Reverse' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send pbterm -k Right || return 1
  "$BACKMUX_TEST_BIN" wait pbterm --match 'PAUSED' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send pbterm -k Home -k Down || return 1
  "$BACKMUX_TEST_BIN" wait pbterm --regex 'PAUSED +[0-9:]+ █ ' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send pbterm -k Up || return 1
  "$BACKMUX_TEST_BIN" wait pbterm --match '00:00:00:00' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send pbterm -k End || return 1
  # , and . take the shuttle speeds: 1/4x from a stop, up to 1024x, a stop below 1/4x
  "$BACKMUX_TEST_BIN" send pbterm ',' ',' ',' ',' ',' && "$BACKMUX_TEST_BIN" wait pbterm --match '◀ 4.00×' --timeout 5000 >/dev/null || { echo ", did not step up to 4x" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send pbterm '.' '.' '.' '.' && "$BACKMUX_TEST_BIN" wait pbterm --match '◀ 1/4×' --timeout 5000 >/dev/null || { echo ". did not step down to 1/4x" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send pbterm '.' && "$BACKMUX_TEST_BIN" wait pbterm --match 'PAUSED' --timeout 5000 >/dev/null || { echo "stepping below 1/4x did not stop" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send pbterm ',' ',' ',' ',' || return 1
  # it is going back: what the program printed last leaves the screen
  wait_gone pbterm 'LOOP-OVER' || { echo "playback did not move back" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send pbterm ' ' || return 1
  "$BACKMUX_TEST_BIN" wait pbterm --regex 'PAUSED +[0-9][0-9]:[0-9][0-9]:[0-9][0-9]:[0-9][0-9] ' --timeout 5000 >/dev/null || { echo "Space did not pause on a timecode" >&2; "$BACKMUX_TEST_BIN" screenshot pbterm >&2; return 1; }
  out_has 'tick 1$' "$BACKMUX_TEST_BIN" screenshot pbterm || { echo "the paused screen is not the program's past" >&2; "$BACKMUX_TEST_BIN" screenshot pbterm >&2; return 1; }
  # typed while the past is shown: not for the program
  "$BACKMUX_TEST_BIN" send pbterm 'zzz' || return 1
  "$BACKMUX_TEST_BIN" send pbterm 'h' || return 1
  "$BACKMUX_TEST_BIN" wait pbterm --match 'Return to the live pane' --timeout 5000 >/dev/null || { echo "h did not show playback's keys" >&2; "$BACKMUX_TEST_BIN" screenshot pbterm >&2; return 1; }
  "$BACKMUX_TEST_BIN" send pbterm 'x' -k Escape || return 1
  wait_gone pbterm 'Return to the live pane' || return 1
  # the large timecode goes up and away on /
  "$BACKMUX_TEST_BIN" send pbterm '/' || return 1
  "$BACKMUX_TEST_BIN" wait pbterm --regex '^ +██' --timeout 5000 >/dev/null || { echo "/ did not put the large timecode up" >&2; "$BACKMUX_TEST_BIN" screenshot pbterm >&2; return 1; }
  "$BACKMUX_TEST_BIN" send pbterm '/' || return 1
  wait_ms pbterm 200
  "$BACKMUX_TEST_BIN" screenshot pbterm >"$TEST_ROOT/playback-screen" || return 1
  if sed '$d' "$TEST_ROOT/playback-screen" | sed '$d' | grep -q '██'; then
    echo "the large timecode stayed on screen" >&2
    return 1
  fi
  # The 23-column progress bar follows the pointer off its row: half is 11 cells and a half cell.
  local col row track
  wait_mouse pbterm || return 1
  read -r col row < <(screen_pos pbterm PAUSED) && col=$((col + 22)) || return 1
  "$BACKMUX_TEST_BIN" send pbterm --mouse "press,$col,$row" --mouse "drag,$((col + 11)),$((row - 2))" || return 1
  track=" $(printf '█%.0s' $(seq 1 11))▌"
  "$BACKMUX_TEST_BIN" wait pbterm --match "$track" --timeout 5000 >/dev/null || { echo "the progress bar is not at half" >&2; "$BACKMUX_TEST_BIN" screenshot pbterm >&2; return 1; }
  "$BACKMUX_TEST_BIN" send pbterm --mouse "release,$((col + 11)),$((row - 2))" || return 1
  out_has 'PAUSED' "$BACKMUX_TEST_BIN" screenshot pbterm || return 1

  "$BACKMUX_TEST_BIN" send pbterm -k Right && "$BACKMUX_TEST_BIN" wait pbterm --match '▶ 1/128×' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send pbterm -k Left && "$BACKMUX_TEST_BIN" wait pbterm --match 'PAUSED' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send pbterm -k Left && "$BACKMUX_TEST_BIN" wait pbterm --regex '◀ 1/128×.*Reverse' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send pbterm '.' || return 1
  "$BACKMUX_TEST_BIN" wait pbterm --match 'PAUSED' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send pbterm ' ' || return 1 # Space plays forward at 1x from a stop
  "$BACKMUX_TEST_BIN" wait pbterm --regex '▶ 1[.]00×.*Forward' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send pbterm '.' '.' '.' '.' '.' '.' || return 1
  # caught up with the live end: paused there, still open after a reread (0.5 s), until Esc
  "$BACKMUX_TEST_BIN" wait pbterm --match 'PAUSED' --timeout 5000 >/dev/null && sleep 0.6 && out_has 'PAUSED' "$BACKMUX_TEST_BIN" screenshot pbterm || { echo "playback did not stay paused at the live end" >&2; "$BACKMUX_TEST_BIN" screenshot pbterm >&2; return 1; }
  "$BACKMUX_TEST_BIN" send pbterm -k Escape && wait_gone pbterm 'PAUSED' || { echo "Esc did not leave playback at the live end" >&2; return 1; }
  "$BACKMUX_TEST_BIN" wait pbterm --regex '^LOOP-OVER$' --timeout 5000 >/dev/null || { echo "the live pane is not back" >&2; "$BACKMUX_TEST_BIN" screenshot pbterm >&2; return 1; }
  ! out_has 'zzz' "$BACKMUX_TEST_BIN" screenshot pb || { echo "keys typed during playback reached the program" >&2; "$BACKMUX_TEST_BIN" screenshot pb >&2; return 1; }
  "$BACKMUX_TEST_BIN" send pbterm -k C-Space -k ',' || return 1
  check_playback_tools pbterm || return 1
  "$BACKMUX_TEST_BIN" send pbterm -k Escape && wait_gone pbterm 'PAUSED' || return 1
  "$BACKMUX_TEST_BIN" -dt --name manager-play --size 90 20 -- "$BACKMUX_TEST_REAL_BIN" manager play pb >/dev/null || return 1
  check_playback_tools manager-play || return 1
  "$BACKMUX_TEST_BIN" send manager-play -k Escape || return 1
  "$BACKMUX_TEST_BIN" wait manager-play --exit --timeout 5000 >/dev/null || return 1
  # Rewind can be requested while the reader is still opening.
  "$BACKMUX_TEST_BIN" send pbterm -k C-Space -k ',' '?' && "$BACKMUX_TEST_BIN" wait pbterm --match '◀ 8.00×' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send pbterm -k Escape || return 1
  wait_gone pbterm 'PAUSED' || { echo "Esc did not leave playback" >&2; return 1; }
  if "$BACKMUX_TEST_BIN" logs pb | tr -d '\r' | grep -qx UNEXPECTED-RESIZE; then return 1; fi
  "$BACKMUX_TEST_BIN" end pbterm pb >/dev/null 2>&1 || true
}

test_live_clipboard() {
  "$BACKMUX_TEST_BIN" detach --name copy-pane -- sh -c 'printf "LIVE-COPY-2\n"; exec cat' >/dev/null || return 1
  start_term copy-workspace copy-pane 80 20 || return 1
  "$BACKMUX_TEST_BIN" send copy-workspace -k C-Space -k Enter || return 1
  local col row i
  for i in $(seq 1 20); do out_has '"mouse": "drag"' "$BACKMUX_TEST_BIN" screenshot copy-workspace --json && break; sleep 0.1; done
  "$BACKMUX_TEST_BIN" wait copy-workspace --match 'LIVE-COPY-2' --timeout 5000 >/dev/null || return 1
  read -r col row < <("$BACKMUX_TEST_BIN" screenshot copy-workspace | awk 'match($0,/LIVE-COPY-2/){print RSTART-1, NR-1; exit}') || return 1
  local last=$((col + 10))
  "$BACKMUX_TEST_BIN" send copy-workspace --mouse "press,$col,$row" --mouse "drag,$last,$row" --mouse "release,$last,$row" || return 1
  "$BACKMUX_TEST_BIN" wait copy-workspace --idle 300 --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" logs --plain copy-workspace | python3 -c '
import base64, sys
expected = b"\x1b]52;c;" + base64.b64encode(b"LIVE-COPY-2") + b"\x07"
assert expected in sys.stdin.buffer.read(), "clipboard request missing or incorrect"
' || return 1
  "$BACKMUX_TEST_BIN" end copy-workspace copy-pane >/dev/null 2>&1 || true
}

# Both the live pane and its scrollback now wrap long lines. Check the
# line numbers to distinguish the previous page from the live edge.
test_scrollback_of_a_pane() {
  "$BACKMUX_TEST_BIN" detach --size 80 10 --name sb -- /bin/sh >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send sb 'for i in $(seq 1 40); do echo "old-line-$i of a text long enough to wrap in a narrow pane"; done' -k Enter || return 1
  "$BACKMUX_TEST_BIN" wait sb --regex '^old-line-40 ' --timeout 5000 >/dev/null || return 1
  # Attaching at half the width changes the first visible line. Wait for
  # the end of the output on the new screen before paging up.
  "$BACKMUX_TEST_BIN" -dt --size 40 10 --name sbterm -- "$BACKMUX_TEST_REAL_BIN" attach sb </dev/null >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait sbterm --regex '^old-line-40 ' --timeout 5000 || {
    "$BACKMUX_TEST_BIN" screenshot sbterm --ruler >&2
    return 1
  }
  # A repaint at the old width overwrites the wrapped ends of these lines.
  out_has '^p in a narrow pane' "$BACKMUX_TEST_BIN" screenshot sbterm || return 1
  "$BACKMUX_TEST_BIN" send sbterm -k S-PageUp || return 1
  "$BACKMUX_TEST_BIN" wait sbterm --regex '^old-line-3[0-5] ' --timeout 5000 >/dev/null || { echo "Shift-PgUp did not show the text reflowed" >&2; "$BACKMUX_TEST_BIN" screenshot sbterm >&2; return 1; }
  out_has '^p in a narrow pane' "$BACKMUX_TEST_BIN" screenshot sbterm || return 1
  "$BACKMUX_TEST_BIN" send sbterm '?' || return 1
  "$BACKMUX_TEST_BIN" wait sbterm --match 'Copy selected text' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send sbterm -k Escape || return 1
  "$BACKMUX_TEST_BIN" wait sbterm --regex '^old-line-3[0-9] of a text' --timeout 5000 || return 1
  "$BACKMUX_TEST_BIN" send sbterm --text $'\033[<0;40;5M\033[<32;40;1M\033[<0;40;1m' || return 1
  "$BACKMUX_TEST_BIN" wait sbterm --regex '^old-line-1 of a text' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send sbterm -k End || return 1
  "$BACKMUX_TEST_BIN" wait sbterm --regex '^old-line-40 ' --timeout 5000 || return 1
  "$BACKMUX_TEST_BIN" send sbterm -k S-PageUp || return 1
  "$BACKMUX_TEST_BIN" wait sbterm --regex '^old-line-3[0-5] ' --timeout 5000 >/dev/null || return 1
  local i
  # a page up is three turns of the wheel down; at the end a lone pane is
  # plain attach again, which takes no mouse
  for i in 1 2 3 4 5 6; do "$BACKMUX_TEST_BIN" send sbterm --mouse scroll-down,5,5 >/dev/null 2>&1 || break; done
  "$BACKMUX_TEST_BIN" send sbterm -k S-PageUp || return 1
  "$BACKMUX_TEST_BIN" wait sbterm --regex '^old-line-3[0-5] ' --timeout 5000 >/dev/null || return 1
  # The first six characters of the first visible line are "old-li".
  "$BACKMUX_TEST_BIN" send sbterm -k v -k Right -k Right -k Right -k Right -k Right -k y || return 1
  # the copy goes to the system clipboard; End is the live pane again
  "$BACKMUX_TEST_BIN" wait sbterm --match 'Copied' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" logs --plain sbterm | python3 -c 'import base64, sys; assert b"\x1b]52;c;" + base64.b64encode(b"old-li") + b"\x07" in sys.stdin.buffer.read(), "no clipboard request"' || return 1
  "$BACKMUX_TEST_BIN" send sbterm -k End || return 1
  "$BACKMUX_TEST_BIN" wait sbterm --regex '^old-line-40 ' --timeout 5000 || { echo "End did not go back to the live pane" >&2; return 1; }
  "$BACKMUX_TEST_BIN" end sbterm sb >/dev/null 2>&1 || true
}

test_archive_viewer_searches_both_ends() {
  "$BACKMUX_TEST_BIN" detach --name searched -- /bin/sh -c 'printf "distinct first\n\n"; seq 2500; printf "distinct last\n"; sleep 30' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait searched --regex '^distinct last$' --timeout 10000 >/dev/null || return 1
  wait_ms searched 1200
  "$BACKMUX_TEST_BIN" -dt --size 76 16 --name searchterm -- "$BACKMUX_TEST_REAL_BIN" logs --view -f searched >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait searchterm --match 'Log viewer' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send searchterm distinct || return 1
  "$BACKMUX_TEST_BIN" wait searchterm --match '2 matches' --timeout 12000 >/dev/null || return 1
  out_has '^distinct first$' "$BACKMUX_TEST_BIN" screenshot searchterm || return 1
  out_has '^distinct last$' "$BACKMUX_TEST_BIN" screenshot searchterm || return 1
  "$BACKMUX_TEST_BIN" send searchterm X || return 1
  "$BACKMUX_TEST_BIN" wait searchterm --match 'No matching lines' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send searchterm -k Backspace || return 1
  "$BACKMUX_TEST_BIN" wait searchterm --match '2 matches' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send searchterm -k Space || return 1
  "$BACKMUX_TEST_BIN" wait searchterm --match 'No matching lines' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send searchterm -k Backspace || return 1
  "$BACKMUX_TEST_BIN" wait searchterm --regex '^Filter: distinc *$' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait searchterm --match 'No matching lines' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send searchterm -k C-r distinct -k C-v -k Space first || return 1
  "$BACKMUX_TEST_BIN" wait searchterm --match 'Filter: distinct first' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait searchterm --match '1 match' --timeout 5000 >/dev/null || return 1
  out_has '^distinct first$' "$BACKMUX_TEST_BIN" screenshot searchterm || return 1
  "$BACKMUX_TEST_BIN" send searchterm -k Escape || return 1
  "$BACKMUX_TEST_BIN" end searched >/dev/null 2>&1 || true

  "$BACKMUX_TEST_BIN" server -w --name raw-output -- /bin/sh -c 'echo rawmatch-first; seq 2500; echo rawmatch-last' >/dev/null ||
    return 1
  "$BACKMUX_TEST_BIN" wait raw-output >/dev/null || return 1
  "$BACKMUX_TEST_BIN" -dt --size 76 16 --name raw-viewer -- "$BACKMUX_TEST_REAL_BIN" logs --view -f raw-output >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait raw-viewer --match 'Log viewer' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send raw-viewer rawmatch || return 1
  "$BACKMUX_TEST_BIN" wait raw-viewer --match '2 matches' --timeout 6000 >/dev/null || return 1
  out_has '^rawmatch-first$' "$BACKMUX_TEST_BIN" screenshot raw-viewer || return 1
  out_has '^rawmatch-last$' "$BACKMUX_TEST_BIN" screenshot raw-viewer || return 1
  "$BACKMUX_TEST_BIN" send raw-viewer -k Backspace -k Backspace -k Backspace -k Backspace -k Backspace -k Backspace || return 1
  "$BACKMUX_TEST_BIN" wait raw-viewer --regex '^Filter: ra *$' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait raw-viewer --match '2 matches' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send raw-viewer -k Space || return 1
  "$BACKMUX_TEST_BIN" wait raw-viewer --match 'No matching lines' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send raw-viewer -k Escape
}

test_scroll_focus() {
  local b="$BACKMUX_TEST_BIN"
  "$b" detach --name left --size 100 18 -- sh -c 'read x; seq -f LEFT%03g 60; exec cat' >/dev/null || return 1
  "$b" detach --name right --size 50 16 -- sh -c 'read x; seq -f RIGHT%03g 60; exec cat' >/dev/null || return 1
  start_term term left 100 18 || return 1
  add_pane term RIGHT || return 1
  "$b" send left --enter || return 1
  "$b" send right --enter || return 1
  "$b" wait term --regex 'LEFT060.*RIGHT060' --timeout 5000 || { "$b" screenshot term --ruler; return 1; }
  "$b" send term --mouse click,10,4 --mouse scroll-up,10,4 || return 1
  "$b" wait term --match LEFT043 --timeout 3000 || { "$b" screenshot term --ruler; return 1; }
  "$b" send term --mouse click,75,4 --mouse scroll-up,75,4 || return 1
  "$b" wait term --match RIGHT043 --timeout 3000 || { "$b" screenshot term --ruler; return 1; }
  out_has LEFT060 "$b" screenshot term || return 1
  "$b" send term --mouse click,10,4 -k S-PageUp -k Home || return 1
  "$b" wait term --match LEFT001 --timeout 3000 || { "$b" screenshot term --ruler; return 1; }
  out_has RIGHT060 "$b" screenshot term || return 1
  "$b" end term left right >/dev/null 2>&1 || true
}

# A replacement, deletion or insertion must preserve the untouched suffix.
test_compact_edits() {
  local b="$BACKMUX_TEST_BIN" f
  "$b" detach --name edits --size 80 10 -- python3 -c '
import os, tty
tty.setcbreak(0)
os.write(1, ("abcdef界-end\rX\033[3G\033[2PZ\r\n"
             "0123456789\033[5G\033[Kabc\r\n"
             "Abcd\033[2G\u0301\r\n"
             "ABC界Z\033[6G\u0301\r\n"
             "same\r\033[31ms\033[0m\033[3GQ\r\n"
             "Split\033[2G").encode())
os.read(0,1)
os.write(1,"\u0301".encode())
os.read(0,1)' >/dev/null || return 1
  "$b" wait edits --match Split --timeout 5000 || return 1
  "$b" send edits x || return 1
  "$b" wait edits --match 'Śplit' --timeout 5000 || return 1
  "$b" send edits x || return 1
  "$b" wait edits --exit --timeout 5000 >/dev/null || return 1
  f=$(recording_of edits) || return 1
  "$TH6_TEXT" "$f" --size 80x10 >"$TEST_ROOT/edits.out" || return 1
  for text in 'XbZf界-end' '0123abc' 'Ábcd' 'ABC界́Z' 'saQe' 'Śplit'; do
    grep -Fxq "$text" "$TEST_ROOT/edits.out" || { cat "$TEST_ROOT/edits.out"; return 1; }
  done
}

# At exact margins Bash may send CR LF CR inside a colored prompt.
# Exercise the live divider, the broker and the recording of that shell.
test_colored_prompt_reflow() {
  local b="$BACKMUX_TEST_BIN" x=50 next evt before archive
  "$b" -dt --name view --size 100 26 -- "$BACKMUX_TEST_REAL_BIN" shell --name prompt bash --norc >/dev/null || return 1
  "$b" wait view --match prompt --timeout 5000 || return 1
  "$b" send view -k C-Space -k Enter || return 1
  "$b" wait view --regex '[┲┱]' --timeout 5000 || return 1
  "$b" send prompt 'PS1="\[\e[32m\]demo@laptop-work\[\e[m\]:\[\e[34m\]~/backmux-dir\[\e[m\]$ "; clear; for i in {01..19}; do echo "$i-ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789"; done' --enter || return 1
  "$b" wait view --match 'demo@laptop-work:~/backmux-dir$' --timeout 5000 || return 1
  before=$("$b" screenshot prompt) || return 1
  for next in 19 18 16 12 10 11 10 19 35 50; do
    printf -v evt '\033[<0;%d;6M\033[<32;%d;6M\033[<0;%d;6m' "$x" "$next" "$next"
    "$b" send view --text "$evt" || return 1
    "$b" wait view --regex "^.{$((next-1))}[┲┱]" --timeout 5000 || return 1
    "$b" wait prompt --idle 50 --timeout 5000 || return 1
    x=$next
  done
  "$b" wait view --match 01-ABCDEFGHIJKLMNOPQRSTUVWXYZ --timeout 5000 || return 1
  [ "$before" = "$("$b" screenshot prompt)" ] || { "$b" screenshot prompt >&2; return 1; }
  "$b" send prompt -k C-d || return 1
  "$b" wait prompt --exit --timeout 5000 >/dev/null || return 1
  archive=$(recording_of prompt) || return 1
  "$TH6_TEXT" "$archive" --size 47x24 >"$TEST_ROOT/last-frame" || return 1
  grep -v '^$' "$TEST_ROOT/last-frame" | tail -n +2 | tail -n 21 >"$TEST_ROOT/actual" || return 1
  printf '%s\nexit\n' "$before" | diff -u - "$TEST_ROOT/actual" || return 1
  "$b" end view >/dev/null 2>&1 || true
}
