# Purge can remove the process record while keeping its log and recording.
test_manager_recording_retention() {
  local id dest archive html log
  dest=$(actor_dir) || return 1
  archive="$dest/editor.pinot" html="$dest/editor.html" log="$dest/editor.log"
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
  run_mcp_script tests/retained_recording.py "$id" || return 1
  "$BACKMUX_TEST_BIN" manager export editor archive "$archive" || return 1
  "$BACKMUX_TEST_BIN" manager export editor log "$log" || return 1
  "$BACKMUX_TEST_BIN" manager export editor raw "$dest/editor.raw" || return 1
  python3 - "$log" "$dest/editor.raw" <<'PYTEST' || return 1
import pathlib, sys
clean = pathlib.Path(sys.argv[1]).read_bytes()
raw = pathlib.Path(sys.argv[2]).read_bytes()
assert b"Editor run" in clean and b"Second run" in clean, clean
assert b"\x1b[" not in clean, clean
assert b"\x1b[32;44mEditor run\x1b[0m" in raw, raw
PYTEST
  local sid
  sid=$("$BACKMUX_TEST_BIN" detach --name cleanlog -- sh -c 'printf "spin-1\rspin-2\rFINAL-CLEAN\r\nabc\b\bXY\r\n"') || return 1
  "$BACKMUX_TEST_BIN" wait "$sid" --exit --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" export "$sid" "$dest/cleanlog.log" || return 1
  "$BACKMUX_TEST_BIN" export "$sid" --format raw -o "$dest/cleanlog.raw" || return 1
  python3 - "$dest/cleanlog.log" "$dest/cleanlog.raw" <<'PYTEST' || return 1
import pathlib, sys
clean = pathlib.Path(sys.argv[1]).read_text(encoding="utf-8")
raw = pathlib.Path(sys.argv[2]).read_bytes()
assert "FINAL-CLEAN" in clean and "aXY" in clean, repr(clean)
assert "spin-1" not in clean and "\x08" not in clean and "\x1b" not in clean, repr(clean)
assert b"spin-1\rspin-2\r" in raw and b"\x08" in raw, raw
PYTEST
  "$BACKMUX_TEST_BIN" manager export editor html "$html" 1 --progress >"$TEST_ROOT/progress" || return 1
  awk 'NR == 1 && $1 != "000" {exit 1} $1 < previous {exit 1} {previous = $1} END {if (NR < 3 || previous != "100") exit 1}' "$TEST_ROOT/progress" || return 1
  python3 tests/assert_html_recording.py "$html" 'Editor run' 'Second run' || return 1
  "$BACKMUX_TEST_BIN" manager export editor html "$dest/second.html" 2 || return 1
  python3 tests/assert_html_recording.py "$dest/second.html" 'Second run' 'Editor run' || return 1
  "$BACKMUX_TEST_BIN" detach --name replay --size 84 16 -- "$BACKMUX_TEST_REAL_BIN" manager play editor 2 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait replay --match 'Run 2/2' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send replay -k End || return 1
  "$BACKMUX_TEST_BIN" wait replay --match 'Second run' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" screenshot replay > "$TEST_ROOT/second.frame" || return 1
  if grep -q 'Editor run' "$TEST_ROOT/second.frame"; then return 1; fi
  "$BACKMUX_TEST_BIN" send replay q || return 1
  "$BACKMUX_TEST_BIN" wait replay --exit --timeout 5000 >/dev/null || return 1
  grep -q 'Editor run' "$log" || return 1
  "$TH6_TEXT" "$archive" | grep -qx 'Second run' || return 1
  if "$BACKMUX_TEST_BIN" manager export editor archive "$archive" >/dev/null 2>&1; then return 1; fi
  if command -v ffmpeg >/dev/null && ffmpeg -hide_banner -encoders 2>/dev/null | grep 'libx264 ' >/dev/null; then
    "$BACKMUX_TEST_BIN" manager export editor video "$dest/editor.mp4" 1 0 0.5 || return 1
    ffprobe -v error -select_streams v:0 -show_entries stream=codec_name -of csv=p=0 "$dest/editor.mp4" | grep -qx h264 ||
      return 1
  fi
  "$BACKMUX_TEST_BIN" detach --name exporthost -- sh -c 'echo HOLDER; exec cat' >/dev/null || return 1
  mkfifo "$dest/release" || return 1
  cat >"$dest/ffmpeg" <<'SH'
#!/usr/bin/env python3
from pathlib import Path
import signal
import sys

signal.alarm(25)
sys.stdin.buffer.read()
with Path(__file__).with_name("release").open() as gate:
    assert gate.readline().strip() == "save"
Path(sys.argv[-1]).write_bytes(b"video")
SH
  chmod +x "$dest/ffmpeg" || return 1
  PATH="$dest:$PATH" start_term term exporthost 96 23 || return 1
  "$BACKMUX_TEST_BIN" send term -k C-Space -k r || return 1
  "$BACKMUX_TEST_BIN" wait term --match 'Record Manager' --timeout 5000 >/dev/null || return 1
  out_has '1 recorded run' "$BACKMUX_TEST_BIN" screenshot term || { "$BACKMUX_TEST_BIN" screenshot term >&2; return 1; }
  # the Keep Running cell: off for a terminal; Space turns it on, then off
  "$BACKMUX_TEST_BIN" send term -k Right -k Right -k Right -k Right || return 1
  "$BACKMUX_TEST_BIN" wait term --match 'Keep Running is off: purge all ends the process.' --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" screenshot term >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term ' ' && "$BACKMUX_TEST_BIN" wait term --match 'Keep Running is on: purge all leaves the process running.' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send term ' ' && "$BACKMUX_TEST_BIN" wait term --match 'Keep Running is off: purge all ends the process.' --timeout 5000 >/dev/null || return 1
  # editor has only a log and a recording left: its row is on Ended
  "$BACKMUX_TEST_BIN" send term -k Left -k Left -k Left -k Left -k Tab || return 1
  "$BACKMUX_TEST_BIN" send term /editor -k Enter || return 1
  "$BACKMUX_TEST_BIN" wait term --match '2 recorded runs' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send term ',' || return 1
  "$BACKMUX_TEST_BIN" wait term --match 'Run 2/2' --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" screenshot term >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term '[' || return 1
  "$BACKMUX_TEST_BIN" wait term --match 'Run 1/2' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send term x && "$BACKMUX_TEST_BIN" wait term --match 'Clip Selection' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send term -k Enter && "$BACKMUX_TEST_BIN" wait term --match 'HTML and MP4 use all of run 1.' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send term -k Enter || return 1
  "$BACKMUX_TEST_BIN" wait term --match 'Save Export' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send term -k C-u --text "$html" -k Enter || return 1
  "$BACKMUX_TEST_BIN" wait term --match 'Choose another name.' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send term -k C-u && "$BACKMUX_TEST_BIN" send term "$dest/from manager.html" -k Enter || return 1
  "$BACKMUX_TEST_BIN" wait term --match 'Export complete' --timeout 5000 >/dev/null || return 1
  # The dialog and CLI both start at Fit.
  "$BACKMUX_TEST_BIN" manager export editor html "$dest/cli.html" 1 || return 1
  cmp "$dest/cli.html" "$dest/from manager.html" || return 1
  "$BACKMUX_TEST_BIN" send term -k Enter || return 1
  "$BACKMUX_TEST_BIN" wait term --match 'Run 1/2' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send term x -k Enter -k Down -k Enter || return 1
  "$BACKMUX_TEST_BIN" wait term --match 'Save Export' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send term -k C-u --text "$dest/slow.mp4" -k Enter || return 1
  "$BACKMUX_TEST_BIN" wait term --regex '\] [1-9][0-9]?%' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send term -k Escape || return 1
  "$BACKMUX_TEST_BIN" wait term --match 'Run 1/2' --timeout 2000 >/dev/null || return 1
  [ ! -e "$dest/slow.mp4" ] || return 1
  "$BACKMUX_TEST_BIN" send term q || return 1
  "$BACKMUX_TEST_BIN" wait term --match 'Record Manager' --timeout 5000 >/dev/null || return 1
  python3 - "$dest/release" <<'PYTEST' || return 1
import signal, sys
signal.alarm(10)
with open(sys.argv[1], "w") as gate:
    print("save", file=gate)
PYTEST
  "$BACKMUX_TEST_BIN" wait term --match 'Export saved.' --timeout 5000 >/dev/null || return 1
  [ "$(cat "$dest/slow.mp4")" = video ] || return 1
  "$BACKMUX_TEST_BIN" end term exporthost >/dev/null || return 1

  "$BACKMUX_TEST_BIN" manager unprotect editor recording || return 1
  "$BACKMUX_TEST_BIN" purge >/dev/null || return 1
  "$BACKMUX_TEST_BIN" manager show editor --json | python3 -c 'import json, sys; d = json.load(sys.stdin); assert d["log"] and not d["recording"]' ||
    return 1
  "$BACKMUX_TEST_BIN" manager unprotect editor log || return 1
  "$BACKMUX_TEST_BIN" purge all >/dev/null || return 1
  if "$BACKMUX_TEST_BIN" manager show editor >/dev/null 2>&1; then return 1; fi
}

# The writer must never mix a new run with an incompatible archive.
test_compact_relaunch() {
  local b="$BACKMUX_TEST_BIN" file
  "$b" detach --name separate -- sh -c 'printf "\033[Hnew screen"; read x' >/dev/null || return 1
  "$b" wait separate --match 'new screen' --timeout 5000 || return 1
  "$b" send separate --enter || return 1
  "$b" wait separate --exit --timeout 5000 >/dev/null || return 1
  file=$(recording_of separate) || return 1
  python3 - "$file" "$TEST_ROOT/before" <<'PY' || return 1
import pathlib, sys
archive = pathlib.Path(sys.argv[1])
old = pathlib.Path(sys.argv[2])
old.mkdir()
with archive.open('r+b') as stream:
    assert stream.read(8) == b'THRUN006'
    stream.seek(0)
    stream.write(b'THRUN005')
# Include an older format alongside the current chunks to exercise preservation.
assert not archive.with_suffix('.th6').exists()
chunks = archive.with_suffix('.pinot')
assert list(chunks.glob('*/*_*'))
import shutil
shutil.copytree(chunks, old / chunks.name)
for ext in ('.th6', '.th6.tail', '.th6.closing', '.th6.gap', '.runs.gap'):
    archive.with_suffix(ext).write_bytes(ext.encode())
for suffix in ('.runs', '.th6', '.th6.tail', '.th6.closing', '.th6.gap', '.runs.gap'):
    f = archive.with_suffix(suffix)
    (old / f.name).write_bytes(f.read_bytes())
assert len(list(old.iterdir())) == 7
PY
  if "$b" manager export separate html "$TEST_ROOT/rejected.html" 1 2>"$TEST_ROOT/export-error"; then return 1; fi
  grep -q 'Unsupported recording format' "$TEST_ROOT/export-error" || return 1
  [ ! -e "$TEST_ROOT/rejected.html" ] || return 1
  if "$b" manager runs separate --json 2>"$TEST_ROOT/runs-error"; then return 1; fi
  grep -q 'Unsupported recording format' "$TEST_ROOT/runs-error" || return 1
  "$b" manager relaunch separate >/dev/null || return 1
  "$b" wait separate --match 'new screen' --timeout 5000 || return 1
  "$b" send separate --enter || return 1
  "$b" wait separate --exit --timeout 5000 >/dev/null || return 1
  python3 - "$file" "$TEST_ROOT/before" <<'PY' || return 1
import pathlib, sys
archive = pathlib.Path(sys.argv[1])
saved, = archive.parent.glob(archive.name + '.saved.*')
assert saved.stat().st_mode & 0o077 == 0
for f in pathlib.Path(sys.argv[2]).iterdir():
    if f.is_dir():
        for chunk in f.glob('*/*_*'):
            assert (saved / f.name / chunk.relative_to(f)).read_bytes() == chunk.read_bytes()
    else:
        assert (saved / f.name).read_bytes() == f.read_bytes(), f
assert archive.read_bytes()[:8] == b'THRUN006'
assert not archive.with_suffix('.th6').exists()
chunks = list(archive.with_suffix('.pinot').glob('*/*_*'))
assert chunks and all(f.read_bytes().startswith(b'PNCH007') for f in chunks)
PY
  "$b" manager runs separate --json | python3 -c 'import json,sys; assert [r["run"] for r in json.load(sys.stdin)] == [1]' || return 1
  "$TH6_TEXT" "$file" --when 'new screen' >/dev/null || return 1
}

test_mouse_early_exit() {
  command -v node >/dev/null || { skip "node is not installed"; return; }
  local b="$BACKMUX_TEST_BIN" dir run
  dir=$(actor_dir) || return 1
  "$b" detach --name rapid --size 80 16 -- python3 -c '
import os, tty
tty.setraw(0)
os.write(1,b"\033[?1003h\033[?1006h\033[HReady")
data = b""
while data.count(b"M") + data.count(b"m") < 5:
    data += os.read(0, 4096)
' >/dev/null || return 1
  for run in 1 2; do
    if [ "$run" = 2 ]; then "$b" manager relaunch rapid >/dev/null || return 1; fi
    "$b" wait rapid --match Ready --timeout 5000 >/dev/null || return 1
    "$b" send rapid --mouse press,5,3 --mouse release,5,3 --mouse press,11,6 \
      --mouse release,11,6 --mouse move,19,8 || return 1
    "$b" wait rapid --exit --timeout 5000 >/dev/null || return 1
  done
  # The older writer deferred motion into synthetic beats. Pinot preserves
  # ordinals within the last real beat without extending process lifetime.
  local recording
  recording=$(recording_of rapid) || return 1
  "$b" manager runs rapid --json | python3 -c '
import json, pathlib, sys
first, second = json.load(sys.stdin)
assert first["end_ns"] < second["start_ns"]
for run in (first, second):
    chunks=pathlib.Path(sys.argv[1]).with_suffix(".pinot")
    if chunks.is_dir():
        assert run["end_ns"] > run["start_ns"], run
        assert list((chunks / ("%016x" % run["start_ns"])).glob("0_*")), run
    else:
        assert run["end_ns"] - run["start_ns"] > 125000000, run
' "$recording" || return 1
  for run in 1 2; do
    "$b" manager export rapid html "$dir/rapid$run.html" "$run" || return 1
  done
  node tests/check_html_clicks.cjs "$dir/rapid1.html" "$dir/rapid2.html"
}
