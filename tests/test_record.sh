# tests/test_record.sh - the screen recording the broker writes for every
# terminal (src/console/record.c): <id>.thst beside the log, in libth's
# format. Sourced by test_backmux.sh, which registers these with run_test.
# Why a file of its own: the 500-line rule (AGENTS.md) - new tests go in
# files by area.
#
# The recordings are read back with crates/libth/examples/thst_text.rs
# (make builds it for the suite), which prints the screen an archive holds at
# a moment, or the first moment the screen shows a text.

THST_TEXT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)/target/release/examples/thst_text"

# recording_of NAME: the path of NAME's recording.
recording_of() {
  local id
  id=$("$BACKMUX_TEST_BIN" info "$1" 2>/dev/null | awk '/^ *(id|process id|backmux id):/ {print $NF; exit}')
  local f
  f=$(find "$HOME/.local/state/backmux" -name '*.thst' 2>/dev/null | grep -F "${id:-NO-ID}" | head -1)
  [ -n "$f" ] || f=$(find "$HOME/.local/state/backmux" -name '*.thst' 2>/dev/null | head -1)
  printf '%s\n' "$f"
}

# wait_ms TERM MS: let MS pass, watching TERM (the suite does not sleep blind).
wait_ms() { "$BACKMUX_TEST_BIN" wait "$1" --match 'NO-SUCH-TEXT-ON-SCREEN' --timeout "$2" >/dev/null 2>&1 || true; }

# A terminal is recorded from its start, with nothing asked for: the
# recording holds each moment as it was, and its end is the live screen.
test_terminal_is_recorded() {
  [ -x "$THST_TEXT" ] || { echo "thst_text is not built (make test builds it)" >&2; return 1; }
  "$BACKMUX_TEST_BIN" detach --size 60 10 --name rec -- /bin/sh >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send rec "printf 'first-line\\n\\nblank-tail\\n'" -k Enter || return 1
  "$BACKMUX_TEST_BIN" wait rec --regex '^first-line$' --timeout 5000 >/dev/null || return 1
  wait_ms rec 2300
  "$BACKMUX_TEST_BIN" send rec 'echo second-line' -k Enter || return 1
  "$BACKMUX_TEST_BIN" wait rec --regex '^second-line$' --timeout 5000 >/dev/null || return 1
  wait_ms rec 3500 # a second is written two seconds after it ends
  local f
  f=$(recording_of rec)
  [ -s "$f" ] || { echo "no recording beside the log" >&2; find "$HOME/.local/state/backmux" >&2; return 1; }
  # the end of the recording is the screen as it is: the shell's lines, laid
  # out at its size
  "$THST_TEXT" "$f" --size 60x10 >"$TEST_ROOT/rec.end" || return 1
  "$BACKMUX_TEST_BIN" peek rec >"$TEST_ROOT/rec.live" || return 1
  grep -qx 'second-line' "$TEST_ROOT/rec.end" || { echo "the recording does not end on the live screen" >&2; cat "$TEST_ROOT/rec.end" >&2; return 1; }
  python3 - "$TEST_ROOT/rec.end" <<'PY' || return 1
import pathlib, sys
lines = pathlib.Path(sys.argv[1]).read_text().splitlines()
start = lines.index("first-line")
assert lines[start:start + 3] == ["first-line", "", "blank-tail"]
PY
  [ "$(grep -v '^#' "$TEST_ROOT/rec.end" | sed -e :a -e '/^\n*$/{$d;N;ba' -e '}')" = "$(sed -e :a -e '/^\n*$/{$d;N;ba' -e '}' "$TEST_ROOT/rec.live")" ] ||
    { echo "the recording's last screen differs from peek" >&2; cat "$TEST_ROOT/rec.end" "$TEST_ROOT/rec.live" >&2; return 1; }
  # each moment as it was: the second line appears over two seconds after
  # the first, and just before it the screen has the first line only
  local a b
  a=$("$THST_TEXT" "$f" --size 60x10 --when first-line) || { echo "first-line is never on the recorded screen" >&2; return 1; }
  b=$("$THST_TEXT" "$f" --size 60x10 --when second-line) || { echo "second-line is never on the recorded screen" >&2; return 1; }
  awk -v a="$a" -v b="$b" 'BEGIN { exit !(b - a >= 2.0) }' || { echo "second-line at $b s is not 2 s after first-line at $a s" >&2; return 1; }
  "$THST_TEXT" "$f" "$(awk -v b="$b" 'BEGIN { print b - 0.3 }')" --size 60x10 >"$TEST_ROOT/rec.mid" || return 1
  grep -qx 'first-line' "$TEST_ROOT/rec.mid" || { echo "the moment before lacks the first line" >&2; cat "$TEST_ROOT/rec.mid" >&2; return 1; }
  ! grep -q 'second-line' "$TEST_ROOT/rec.mid" || { echo "the second line is on the screen before it was typed" >&2; return 1; }
  "$BACKMUX_TEST_BIN" end rec >/dev/null 2>&1 || true
}

# A full-screen program and a resize are in the recording: the alternate
# screen as screens at its size while it was up, the shell around it as
# lines, which have no size of their own.
test_recording_resize_and_full_screen() {
  [ -x "$THST_TEXT" ] || { echo "thst_text is not built (make test builds it)" >&2; return 1; }
  "$BACKMUX_TEST_BIN" detach --size 60 10 --name rec2 -- /bin/sh >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send rec2 "printf '\\033[?1049h\\033[HFULL-SCREEN-%s' HERE; sleep 1; printf '\\033[?1049l'; echo back-again" -k Enter || return 1
  "$BACKMUX_TEST_BIN" wait rec2 --regex '^back-again$' --timeout 8000 >/dev/null || { "$BACKMUX_TEST_BIN" peek rec2 >&2; return 1; }
  "$BACKMUX_TEST_BIN" resize rec2 72 12 >/dev/null 2>&1 || return 1
  "$BACKMUX_TEST_BIN" send rec2 'echo after-resize' -k Enter || return 1
  "$BACKMUX_TEST_BIN" wait rec2 --regex '^after-resize$' --timeout 5000 >/dev/null || return 1
  local f
  f=$(recording_of rec2)
  # ending the terminal closes the recording: all of it is readable at once
  "$BACKMUX_TEST_BIN" end rec2 >/dev/null 2>&1 || return 1
  "$BACKMUX_TEST_BIN" wait rec2 --exit --timeout 8000 >/dev/null 2>&1 || true
  # the shell is recorded as lines: the end is text, before and after both
  "$THST_TEXT" "$f" --size 72x12 >"$TEST_ROOT/rec2.end" || return 1
  head -1 "$TEST_ROOT/rec2.end" | grep -q '^# 72x12 lines ' || { echo "the recording does not end in the shell's lines" >&2; head -1 "$TEST_ROOT/rec2.end" >&2; return 1; }
  grep -qx 'back-again' "$TEST_ROOT/rec2.end" && grep -qx 'after-resize' "$TEST_ROOT/rec2.end" || { echo "the lines around the full-screen program are not in the recording" >&2; cat "$TEST_ROOT/rec2.end" >&2; return 1; }
  local t
  t=$("$THST_TEXT" "$f" --when FULL-SCREEN-HERE) || { echo "the full-screen moment is not in the recording" >&2; return 1; }
  "$THST_TEXT" "$f" "$t" | head -1 | grep -q '^# 60x10 buffer 1 ' || { echo "the full-screen moment is not 60x10 on the alternate screen" >&2; "$THST_TEXT" "$f" "$t" | head -1 >&2; return 1; }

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
  "$THST_TEXT" "$f" --when FRAME-BEFORE >/dev/null || return 1
  "$THST_TEXT" "$f" --when FRAME-AFTER >/dev/null || return 1
  if "$THST_TEXT" "$f" --when FRAME-HIDDEN >/dev/null; then
    echo "playback displayed a partially synchronized update" >&2
    return 1
  fi

  "$BACKMUX_TEST_BIN" detach --size 60 10 --name primary -- /bin/sh -c '
    echo earlier-line; sleep 0.2
    printf "\033[H\033[2JPRIMARY-FRAME"; sleep 0.2
    printf "\033csubsequent-line\n"
  ' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait primary --timeout 5000 >/dev/null || return 1
  f=$(recording_of primary)
  t=$("$THST_TEXT" "$f" --when PRIMARY-FRAME) || return 1
  "$THST_TEXT" "$f" "$t" >"$TEST_ROOT/primary.frame" || return 1
  head -1 "$TEST_ROOT/primary.frame" | grep -q '^# 60x10 buffer 0 ' || return 1
  grep -qx PRIMARY-FRAME "$TEST_ROOT/primary.frame" || return 1
  if grep -qx earlier-line "$TEST_ROOT/primary.frame"; then return 1; fi
  "$THST_TEXT" "$f" | grep -qx subsequent-line
}

# Purge can remove the process record while keeping its log and recording.
test_manager_recording_retention() {
  local id dest archive html log
  dest=$(actor_dir) || return 1
  archive="$dest/editor.thst" html="$dest/editor.html" log="$dest/editor.log"
  id=$("$BACKMUX_TEST_BIN" detach --name editor -- sh -c '
    if [ -e "$HOME/editor-ran" ]; then echo "Second run"; else printf "\033[32;44mEditor run\033[0m\n"; fi
    touch "$HOME/editor-ran"; sleep 0.6
  ') || return 1
  "$BACKMUX_TEST_BIN" wait editor --exit --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" manager relaunch editor >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait editor --exit --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" manager protect editor log && "$BACKMUX_TEST_BIN" manager protect editor recording && "$BACKMUX_TEST_BIN" purge >/dev/null || return 1
  if "$BACKMUX_TEST_BIN" inspect "$id" >/dev/null 2>&1; then return 1; fi
  out_has 'editor  *No record  *Keep  *Keep' "$BACKMUX_TEST_BIN" manager list || { "$BACKMUX_TEST_BIN" manager list >&2; return 1; }
  "$BACKMUX_TEST_BIN" manager show editor --json > "$TEST_ROOT/editor.json" || return 1
  "$BACKMUX_TEST_BIN" manager runs editor --json > "$TEST_ROOT/editor.runs" || return 1
  python3 - "$TEST_ROOT/editor.json" "$TEST_ROOT/editor.runs" <<'PYTEST' || return 1
import json, sys
item, runs = (json.load(open(path)) for path in sys.argv[1:])
assert not item["has_record"] and item["log_protected"] and item["recording_protected"], item
assert [r["run"] for r in runs] == [1, 2], runs
assert all(r["end_ns"] > r["start_ns"] for r in runs), runs
PYTEST
  "$BACKMUX_TEST_BIN" manager export editor archive "$archive" || return 1
  "$BACKMUX_TEST_BIN" manager export editor log "$log" || return 1
  "$BACKMUX_TEST_BIN" manager export editor html "$html" 1 --progress >"$TEST_ROOT/progress" || return 1
  awk 'NR == 1 && $1 != "000" {exit 1} $1 < previous {exit 1} {previous = $1} END {if (NR < 3 || previous != "100") exit 1}' "$TEST_ROOT/progress" || return 1
  python3 tests/assert_html_recording.py "$html" "$TEST_ROOT/html.thst" "$THST_TEXT" 'Editor run' 'Second run' || return 1
  grep -q 'Editor run' "$log" || return 1
  "$THST_TEXT" "$archive" | grep -qx 'Second run' || return 1
  grep -q 'CUT HERE: BEGIN BACKMUX RECORDING' "$html" && grep -q 'CUT HERE: END BACKMUX RECORDING' "$html" || return 1
  if "$BACKMUX_TEST_BIN" manager export editor archive "$archive" >/dev/null 2>&1; then return 1; fi
  if command -v ffmpeg >/dev/null && ffmpeg -hide_banner -encoders 2>/dev/null | grep 'libx264 ' >/dev/null; then
    "$BACKMUX_TEST_BIN" manager export editor video "$dest/editor.mp4" 1 0 0.5 || return 1
    ffprobe -v error -select_streams v:0 -show_entries stream=codec_name -of csv=p=0 "$dest/editor.mp4" | grep -qx h264 ||
      return 1
  fi
  "$BACKMUX_TEST_BIN" detach --name holder -- sh -c 'echo HOLDER; exec cat' >/dev/null || return 1
  cat >"$dest/ffmpeg" <<'SH'
#!/bin/sh
for output do :; done
cat >/dev/null
sleep 4
printf video >"$output"
SH
  chmod +x "$dest/ffmpeg" || return 1
  PATH="$dest:$PATH" start_term term holder 96 23 || return 1
  "$BACKMUX_TEST_BIN" send term -k C-Space -k r || return 1
  "$BACKMUX_TEST_BIN" wait term --match 'Record Manager' --timeout 5000 >/dev/null || return 1
  out_has '1 recorded run' "$BACKMUX_TEST_BIN" peek term || { "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  # the Keep Running cell: off for a terminal; Space turns it on, then off
  "$BACKMUX_TEST_BIN" send term -k Right -k Right -k Right -k Right || return 1
  "$BACKMUX_TEST_BIN" wait term --match 'Keep Running is off: purge all ends the process.' --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term ' ' && "$BACKMUX_TEST_BIN" wait term --match 'Keep Running is on: purge all leaves the process running.' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send term ' ' && "$BACKMUX_TEST_BIN" wait term --match 'Keep Running is off: purge all ends the process.' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send term -k Left -k Left -k Left -k Left || return 1
  for _ in 1 2 3 4 5 6 7 8; do out_has '2 recorded runs' "$BACKMUX_TEST_BIN" peek term && break; "$BACKMUX_TEST_BIN" send term -k Down; sleep 0.2; done
  out_has '2 recorded runs' "$BACKMUX_TEST_BIN" peek term || { "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term ',' || return 1
  "$BACKMUX_TEST_BIN" wait term --match 'Run 2/2' --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term '[' || return 1
  "$BACKMUX_TEST_BIN" wait term --match 'Run 1/2' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send term x && "$BACKMUX_TEST_BIN" wait term --match '(S)tart' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send term -k Enter && "$BACKMUX_TEST_BIN" wait term --match 'HTML and MP4 use all of run 1.' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send term -k Enter || return 1
  "$BACKMUX_TEST_BIN" wait term --match 'Save export' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send term -k C-u --text "$html" -k Enter || return 1
  "$BACKMUX_TEST_BIN" wait term --match 'Choose another name.' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send term -k C-u && "$BACKMUX_TEST_BIN" send term "$dest/from manager.html" -k Enter || return 1
  "$BACKMUX_TEST_BIN" wait term --match 'Export complete' --timeout 5000 >/dev/null || return 1
  cmp "$html" "$dest/from manager.html" || return 1
  "$BACKMUX_TEST_BIN" send term -k Enter || return 1
  "$BACKMUX_TEST_BIN" wait term --match 'Run 1/2' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send term x -k Enter -k Down -k Enter || return 1
  "$BACKMUX_TEST_BIN" wait term --match 'Save export' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send term -k C-u --text "$dest/slow.mp4" -k Enter || return 1
  "$BACKMUX_TEST_BIN" wait term --regex '\] [1-9][0-9]?%' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send term -k Escape || return 1
  "$BACKMUX_TEST_BIN" wait term --match 'Run 1/2' --timeout 2000 >/dev/null || return 1
  [ ! -e "$dest/slow.mp4" ] || return 1
  local i
  for i in $(seq 1 50); do [ -e "$dest/slow.mp4" ] && break; sleep 0.1; done
  [ "$(cat "$dest/slow.mp4")" = video ] || return 1
  "$BACKMUX_TEST_BIN" end term holder >/dev/null || return 1

  "$BACKMUX_TEST_BIN" manager unprotect editor recording || return 1
  "$BACKMUX_TEST_BIN" purge >/dev/null || return 1
  "$BACKMUX_TEST_BIN" manager show editor --json | python3 -c 'import json, sys; d = json.load(sys.stdin); assert d["log"] and not d["recording"]' ||
    return 1
  "$BACKMUX_TEST_BIN" manager unprotect editor log || return 1
  "$BACKMUX_TEST_BIN" purge all >/dev/null || return 1
  if "$BACKMUX_TEST_BIN" manager show editor >/dev/null 2>&1; then return 1; fi
}

test_manager_service_and_home() {
  local a="$TEST_ROOT/home-a" b="$TEST_ROOT/home-b"
  mkdir -p "$a" "$b" || return 1
  "$BACKMUX_TEST_BIN" -dw --name keeper -- /bin/sleep 240 >/dev/null || return 1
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

# Verify idle markers, blink phases, and explicit cursor hiding in playback.
test_idle_recording_markers_and_cursor() {
  BACKMUX_TEST_RECORD_IDLE_SECONDS=5 "$BACKMUX_TEST_BIN" detach --size 96 22 --name idle-lines -- /bin/sh -c '
    printf "idle line"; sleep 0.45; printf "\033[?25l"; exec sleep 40
  ' >/dev/null || return 1
  BACKMUX_TEST_RECORD_IDLE_SECONDS=5 "$BACKMUX_TEST_BIN" detach --size 96 22 --name idle-screen -- /bin/sh -c '
    printf "\033[?1049h\033[Hidle screen\033[5;7H\033[5 q\033[?25h"; exec sleep 40
  ' >/dev/null || return 1
  local logical spatial
  logical=$(recording_of idle-lines)
  spatial=$(recording_of idle-screen)
  python3 - "$THST_TEXT" "$logical" "$spatial" <<'PY' || return 1
import pathlib, re, struct, subprocess, sys, time

reader, logical, spatial = sys.argv[1:]
def snapshot(path, *position):
    return subprocess.check_output([reader, path, *position], text=True).splitlines()

def length(rows):
    return float(re.search(r'length ([0-9.]+)s', rows[0])[1])

deadline = time.monotonic() + 16
while min(length(snapshot(path)) for path in (logical, spatial)) < 10:
    assert time.monotonic() < deadline, 'Both idle recordings must publish two markers'
    time.sleep(0.15)

for path, label, anchors in ((logical, 'idle line', 0), (spatial, 'idle screen', 3)):
    data = pathlib.Path(path).read_bytes()
    offset, count = 32, 0
    while offset < len(data):
        magic, kind, _, _, size = struct.unpack_from('<4sHHQQ', data, offset)
        assert magic == b'THR1'
        offset += 32
        count += kind == 2 and struct.unpack_from('<H', data, offset)[0] == 1
        offset += size + (32 if kind == 7 else 0)
    assert count == anchors, (label, count, anchors)
    first, second = (snapshot(path, t)[1:] for t in ('2', '7'))
    assert first == second and label in first, (label, first, second)
PY

  start_term idle-view idle-screen 96 22 || return 1
  "$BACKMUX_TEST_BIN" send idle-view -k C-Space -k ',' ' ' || return 1
  "$BACKMUX_TEST_BIN" wait idle-view --match PAUSED --timeout 5000 >/dev/null || return 1
  local col row
  read -r col row < <(screen_pos idle-view PAUSED) || return 1
  col=$((col + 22)) # the progress bar starts 22 columns after PAUSED, on its row
  wait_mouse idle-view || return 1
  "$BACKMUX_TEST_BIN" send idle-view --mouse "press,$((col + 2)),$row" --mouse "release,$((col + 2)),$row" || return 1
  "$BACKMUX_TEST_BIN" wait idle-view --idle 200 --timeout 5000 >/dev/null || return 1
  out_has '"cursor": {"row": 4, "col": 6, "visible": true}' "$BACKMUX_TEST_BIN" peek idle-view --json || return 1
  "$BACKMUX_TEST_BIN" send idle-view --mouse "press,$((col + 5)),$row" --mouse "release,$((col + 5)),$row" || return 1
  "$BACKMUX_TEST_BIN" wait idle-view --idle 200 --timeout 5000 >/dev/null || return 1
  out_has '"cursor": {"row": 4, "col": 6, "visible": false}' "$BACKMUX_TEST_BIN" peek idle-view --json || return 1
  start_term idle-line-view idle-lines 96 22 || return 1
  "$BACKMUX_TEST_BIN" send idle-line-view -k C-Space -k ',' ' ' || return 1
  "$BACKMUX_TEST_BIN" wait idle-line-view --match PAUSED --timeout 5000 >/dev/null || return 1
  read -r col row < <(screen_pos idle-line-view PAUSED) || return 1
  col=$((col + 22))
  wait_mouse idle-line-view || return 1
  "$BACKMUX_TEST_BIN" send idle-line-view --mouse "press,$((col + 2)),$row" --mouse "release,$((col + 2)),$row" || return 1
  "$BACKMUX_TEST_BIN" wait idle-line-view --idle 200 --timeout 5000 >/dev/null || return 1
  out_has '"cursor": {"row": 0, "col": 9, "visible": true}' "$BACKMUX_TEST_BIN" peek idle-line-view --json || return 1
  "$BACKMUX_TEST_BIN" send idle-line-view --mouse "press,$((col + 8)),$row" --mouse "release,$((col + 8)),$row" || return 1
  "$BACKMUX_TEST_BIN" wait idle-line-view --idle 200 --timeout 5000 >/dev/null || return 1
  out_has '"cursor": {.*"visible": false}' "$BACKMUX_TEST_BIN" peek idle-line-view --json || return 1
  "$BACKMUX_TEST_BIN" end idle-line-view idle-view idle-screen idle-lines >/dev/null || return 1
}

# Playback opens at the newest recorded frame. Verify speed adjustments,
# reversal, seeking on the progress bar, and return to the live pane.
test_playback_of_a_pane() {
  "$BACKMUX_TEST_BIN" detach --size 90 20 --name pb -- /bin/sh >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send pb 'trap "echo UNEXPECTED-RESIZE" WINCH' -k Enter || return 1
  "$BACKMUX_TEST_BIN" send pb 'for i in 1 2 3 4 5 6 7 8; do echo "tick $i"; sleep 0.5; done; echo LOOP"-"OVER' -k Enter || return 1
  "$BACKMUX_TEST_BIN" wait pb --regex '^LOOP-OVER$' --timeout 15000 >/dev/null || { "$BACKMUX_TEST_BIN" peek pb >&2; return 1; }
  wait_ms pb 3500 # a second is written two seconds after it ends
  start_term pbterm pb 90 20 || return 1
  # it opens going back at 1x; Space pauses
  "$BACKMUX_TEST_BIN" send pbterm -k C-Space -k ',' && "$BACKMUX_TEST_BIN" wait pbterm --match '◀ 1.00×' --timeout 5000 >/dev/null && "$BACKMUX_TEST_BIN" send pbterm ' ' || return 1
  "$BACKMUX_TEST_BIN" wait pbterm --match 'PAUSED' --timeout 5000 >/dev/null || return 1
  out_has '^LOOP-OVER$' "$BACKMUX_TEST_BIN" peek pbterm || return 1
  "$BACKMUX_TEST_BIN" send pbterm -k Left || return 1
  "$BACKMUX_TEST_BIN" wait pbterm --match '◀ .001×' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send pbterm -k Up || return 1
  "$BACKMUX_TEST_BIN" wait pbterm --match '◀ .0011×' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send pbterm -k Left || return 1
  "$BACKMUX_TEST_BIN" wait pbterm --match '◀ .0014×' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send pbterm -k Right -k Down -k Down || return 1
  "$BACKMUX_TEST_BIN" wait pbterm --match '◀ .001×' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send pbterm -k Right || return 1
  "$BACKMUX_TEST_BIN" wait pbterm --match 'PAUSED' --timeout 5000 >/dev/null || return 1
  # , and . take the shuttle speeds: 1x from a stop, the next one up or down while playing, a stop below 1/8x
  "$BACKMUX_TEST_BIN" send pbterm ',' ',' ',' && "$BACKMUX_TEST_BIN" wait pbterm --match '◀ 4.00×' --timeout 5000 >/dev/null || { echo ", did not step up to 4x" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send pbterm '.' '.' '.' '.' && "$BACKMUX_TEST_BIN" wait pbterm --match '◀ .250×' --timeout 5000 >/dev/null || { echo ". did not step down to 1/4x" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send pbterm '.' '.' && "$BACKMUX_TEST_BIN" wait pbterm --match 'PAUSED' --timeout 5000 >/dev/null || { echo "stepping below 1/8x did not stop" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send pbterm ',' || return 1
  # it is going back: what the program printed last leaves the screen
  wait_gone pbterm 'LOOP-OVER' || { echo "playback did not move back" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send pbterm ' ' || return 1
  "$BACKMUX_TEST_BIN" wait pbterm --regex 'PAUSED +[0-9][0-9]:[0-9][0-9]:[0-9][0-9]:[0-9][0-9] ' --timeout 5000 >/dev/null || { echo "Space did not pause on a timecode" >&2; "$BACKMUX_TEST_BIN" peek pbterm >&2; return 1; }
  out_has 'tick 1$' "$BACKMUX_TEST_BIN" peek pbterm || { echo "the paused screen is not the program's past" >&2; "$BACKMUX_TEST_BIN" peek pbterm >&2; return 1; }
  # typed while the past is shown: not for the program
  "$BACKMUX_TEST_BIN" send pbterm 'zzz' || return 1
  # ? shows playback's own keys; any key puts them away
  "$BACKMUX_TEST_BIN" send pbterm '?' || return 1
  "$BACKMUX_TEST_BIN" wait pbterm --match 'Return to the live pane' --timeout 5000 >/dev/null || { echo "? did not show playback's keys" >&2; "$BACKMUX_TEST_BIN" peek pbterm >&2; return 1; }
  "$BACKMUX_TEST_BIN" send pbterm 'x' || return 1
  wait_gone pbterm 'Return to the live pane' || return 1
  # the large timecode goes up and away on /
  "$BACKMUX_TEST_BIN" send pbterm '/' || return 1
  "$BACKMUX_TEST_BIN" wait pbterm --regex '^ +██' --timeout 5000 >/dev/null || { echo "/ did not put the large timecode up" >&2; "$BACKMUX_TEST_BIN" peek pbterm >&2; return 1; }
  "$BACKMUX_TEST_BIN" send pbterm '/' || return 1
  wait_ms pbterm 200
  "$BACKMUX_TEST_BIN" peek pbterm >"$TEST_ROOT/playback-screen" || return 1
  if sed '$d' "$TEST_ROOT/playback-screen" | sed '$d' | grep -q '██'; then
    echo "the large timecode stayed on screen" >&2
    return 1
  fi
  # The 55-column progress bar follows the pointer off its row: half is 27 cells and a half cell.
  local col row track
  wait_mouse pbterm || return 1
  read -r col row < <(screen_pos pbterm PAUSED) && col=$((col + 22)) || return 1
  "$BACKMUX_TEST_BIN" send pbterm --mouse "press,$col,$row" --mouse "drag,$((col + 27)),$((row - 2))" || return 1
  track=" $(printf '█%.0s' $(seq 1 27))▌"
  "$BACKMUX_TEST_BIN" wait pbterm --match "$track" --timeout 5000 >/dev/null || { echo "the progress bar is not at half" >&2; "$BACKMUX_TEST_BIN" peek pbterm >&2; return 1; }
  "$BACKMUX_TEST_BIN" send pbterm --mouse "release,$((col + 27)),$((row - 2))" || return 1
  out_has 'PAUSED' "$BACKMUX_TEST_BIN" peek pbterm || return 1

  "$BACKMUX_TEST_BIN" send pbterm -k Right && "$BACKMUX_TEST_BIN" wait pbterm --match '▶ .001×' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send pbterm -k Left && "$BACKMUX_TEST_BIN" wait pbterm --match 'PAUSED' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send pbterm -k Left && "$BACKMUX_TEST_BIN" wait pbterm --match '◀ .001×' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send pbterm '.' || return 1
  "$BACKMUX_TEST_BIN" wait pbterm --match 'PAUSED' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send pbterm ' ' || return 1 # Space plays forward at 1x from a stop
  "$BACKMUX_TEST_BIN" wait pbterm --match '▶ 1.00×' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send pbterm '.' '.' '.' '.' '.' '.' || return 1
  # caught up with the live end: paused there, still open after a reread (0.5 s), until Esc
  "$BACKMUX_TEST_BIN" wait pbterm --match 'PAUSED' --timeout 5000 >/dev/null && sleep 0.6 && out_has 'PAUSED' "$BACKMUX_TEST_BIN" peek pbterm || { echo "playback did not stay paused at the live end" >&2; "$BACKMUX_TEST_BIN" peek pbterm >&2; return 1; }
  "$BACKMUX_TEST_BIN" send pbterm -k Escape && wait_gone pbterm 'PAUSED' || { echo "Esc did not leave playback at the live end" >&2; return 1; }
  "$BACKMUX_TEST_BIN" wait pbterm --regex '^LOOP-OVER$' --timeout 5000 >/dev/null || { echo "the live pane is not back" >&2; "$BACKMUX_TEST_BIN" peek pbterm >&2; return 1; }
  ! out_has 'zzz' "$BACKMUX_TEST_BIN" peek pb || { echo "keys typed during playback reached the program" >&2; "$BACKMUX_TEST_BIN" peek pb >&2; return 1; }
  # Esc leaves at once
  "$BACKMUX_TEST_BIN" send pbterm -k C-Space -k ',' ' ' && "$BACKMUX_TEST_BIN" wait pbterm --match 'PAUSED' --timeout 5000 >/dev/null || return 1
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
  for i in $(seq 1 20); do out_has '"mouse": "drag"' "$BACKMUX_TEST_BIN" peek copy-workspace --json && break; sleep 0.1; done
  "$BACKMUX_TEST_BIN" wait copy-workspace --match 'LIVE-COPY-2' --timeout 5000 >/dev/null || return 1
  read -r col row < <("$BACKMUX_TEST_BIN" peek copy-workspace | awk 'match($0,/LIVE-COPY-2/){print RSTART-1, NR-1; exit}') || return 1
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

# The scrollback: Shift-PgUp in a pane shows its earlier text, read from the
# recording and laid out at the pane's width, so a line cut off at the edge
# of the live screen reads whole; the wheel scrolls it, and scrolling down
# past the newest line is the live pane again.
test_scrollback_of_a_pane() {
  "$BACKMUX_TEST_BIN" detach --size 80 10 --name sb -- /bin/sh >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send sb 'for i in $(seq 1 40); do echo "old-line-$i of a text long enough to wrap in a narrow pane"; done' -k Enter || return 1
  "$BACKMUX_TEST_BIN" wait sb --regex '^old-line-40 ' --timeout 5000 >/dev/null || return 1
  start_term sbterm sb 40 10 || return 1
  "$BACKMUX_TEST_BIN" send sbterm -k S-PageUp || return 1
  "$BACKMUX_TEST_BIN" wait sbterm --regex '^p in a narrow pane' --timeout 5000 >/dev/null || { echo "Shift-PgUp did not show the text reflowed" >&2; "$BACKMUX_TEST_BIN" peek sbterm >&2; return 1; }
  "$BACKMUX_TEST_BIN" send sbterm '?' || return 1
  "$BACKMUX_TEST_BIN" wait sbterm --match 'Copy selected text' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send sbterm -k Escape || return 1
  out_has '^old-line-3[0-9] of a text' "$BACKMUX_TEST_BIN" peek sbterm || { echo "the scrollback is not a page up" >&2; "$BACKMUX_TEST_BIN" peek sbterm >&2; return 1; }
  "$BACKMUX_TEST_BIN" send sbterm --text $'\033[<0;40;5M\033[<32;40;1M\033[<0;40;1m' || return 1
  "$BACKMUX_TEST_BIN" wait sbterm --regex '^old-line-1 of a text' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send sbterm -k End || return 1
  wait_gone sbterm 'p in a narrow pane' || return 1
  "$BACKMUX_TEST_BIN" send sbterm -k S-PageUp || return 1
  "$BACKMUX_TEST_BIN" wait sbterm --regex '^p in a narrow pane' --timeout 5000 >/dev/null || return 1
  local i
  # the compositor turns the mouse on just after its first frame
  for i in $(seq 1 30); do out_has '"mouse": "drag"' "$BACKMUX_TEST_BIN" peek sbterm --json && break; sleep 0.1; done
  # a page up is three turns of the wheel down; at the end a lone pane is
  # plain attach again, which takes no mouse
  for i in 1 2 3 4 5 6; do "$BACKMUX_TEST_BIN" send sbterm --mouse scroll-down,5,5 >/dev/null 2>&1 || break; done
  "$BACKMUX_TEST_BIN" send sbterm -k S-PageUp || return 1
  "$BACKMUX_TEST_BIN" wait sbterm --regex '^p in a narrow pane' --timeout 5000 >/dev/null || return 1
  # The first six characters of the first visible line are "old-li".
  "$BACKMUX_TEST_BIN" send sbterm -k v -k Right -k Right -k Right -k Right -k Right -k y || return 1
  # the copy goes to the system clipboard; End is the live pane again
  "$BACKMUX_TEST_BIN" wait sbterm --match 'Copied' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" logs --plain sbterm | python3 -c 'import base64, sys; assert b"\x1b]52;c;" + base64.b64encode(b"old-li") + b"\x07" in sys.stdin.buffer.read(), "no clipboard request"' || return 1
  "$BACKMUX_TEST_BIN" send sbterm -k End || return 1
  wait_gone sbterm 'p in a narrow pane' || { echo "End did not go back to the live pane" >&2; return 1; }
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
  out_has '^distinct first$' "$BACKMUX_TEST_BIN" peek searchterm || return 1
  out_has '^distinct last$' "$BACKMUX_TEST_BIN" peek searchterm || return 1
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
  "$BACKMUX_TEST_BIN" wait searchterm --match '1 matches' --timeout 5000 >/dev/null || return 1
  out_has '^distinct first$' "$BACKMUX_TEST_BIN" peek searchterm || return 1
  "$BACKMUX_TEST_BIN" send searchterm -k Escape || return 1
  "$BACKMUX_TEST_BIN" end searched >/dev/null 2>&1 || true

  "$BACKMUX_TEST_BIN" server -w --name raw-output -- /bin/sh -c 'echo rawmatch-first; seq 2500; echo rawmatch-last' >/dev/null ||
    return 1
  "$BACKMUX_TEST_BIN" wait raw-output >/dev/null || return 1
  "$BACKMUX_TEST_BIN" -dt --size 76 16 --name raw-viewer -- "$BACKMUX_TEST_REAL_BIN" logs --view -f raw-output >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait raw-viewer --match 'Log viewer' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send raw-viewer rawmatch || return 1
  "$BACKMUX_TEST_BIN" wait raw-viewer --match '2 matches' --timeout 6000 >/dev/null || return 1
  out_has '^rawmatch-first$' "$BACKMUX_TEST_BIN" peek raw-viewer || return 1
  out_has '^rawmatch-last$' "$BACKMUX_TEST_BIN" peek raw-viewer || return 1
  "$BACKMUX_TEST_BIN" send raw-viewer -k Space || return 1
  "$BACKMUX_TEST_BIN" wait raw-viewer --match 'No matching lines' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send raw-viewer -k Escape
}
