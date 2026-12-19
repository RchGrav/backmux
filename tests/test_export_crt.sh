#!/usr/bin/env bash
# Exercise CRT (cathode-ray tube) view export: export-crt config (default on),
# --crt/--no-crt overrides and mutual exclusion, Record Manager [x] CRT view
# checkbox (mouse button-1 click, wheel ignore, Up/Down/Tab + Space, Enter
# from focused checkbox, narrow 40x16 hint, config inheritance, archive/log
# unchanged), and CRT vs plain MP4 frame pixel verification.
set -euo pipefail
. "$(dirname "$0")/as_test_user.sh"

ROOT="$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)"
BM="${BACKMUX_TEST_BIN:-$ROOT/backmux-test}"

if [ ! -x "$BM" ]; then
  echo "test_export_crt: $BM not found; run 'make backmux-test' first" >&2
  exit 1
fi

HAVE_PYTHON3=0
if command -v python3 >/dev/null 2>&1; then
  HAVE_PYTHON3=1
fi

TEST_ROOT="$(mktemp -d "${TMPDIR:-/tmp}/backmux-export-crt.XXXXXX")"
mkdir -p "$TEST_ROOT/home" "$TEST_ROOT/run" "$TEST_ROOT/sys"
export HOME="$TEST_ROOT/home"
export XDG_STATE_HOME="$TEST_ROOT/home/.local/state"
export XDG_CONFIG_HOME="$TEST_ROOT/home/.config"
export XDG_RUNTIME_DIR="$TEST_ROOT/run"
export BACKMUX_TEST_SYSTEM_STATE_DIR="$TEST_ROOT/sys"

cleanup() {
  "$BM" purge all >/dev/null 2>&1 || true
  rm -rf "$TEST_ROOT"
}
trap cleanup EXIT

fail() {
  echo "test_export_crt: FAIL: $*" >&2
  exit 1
}

html_is_crt() {
  grep -q '<input type="checkbox" checked disabled> CRT' "$1"
}

html_is_plain() {
  grep -q '<input type="checkbox" disabled> CRT' "$1" && ! html_is_crt "$1"
}

text_at() {
  "$BM" screenshot "$1" --json | python3 -c '
import json, sys
for row, line in enumerate(json.load(sys.stdin)["lines"]):
    col = line.find(sys.argv[1])
    if col >= 0:
        print(col, row)
        sys.exit(0)
sys.exit(1)' "$2"
}

# Record a terminal process with bright text in the center of the screen.
"$BM" detach --name crtrec --size 80 24 -- sh -c '
printf "\033[?1049h\033[2J\033[H"
printf "\033[12;24H\033[1;37mCENTER CRT TEST MESSAGE\033[0m"
printf "\033[13;24H\033[1;32mPHOSPHOR GLOW LINE TWO\033[0m"
printf "\033[2;2H"
sleep 1.2
' >/dev/null || fail "could not start crtrec"
"$BM" wait crtrec --exit --timeout 10000 >/dev/null || fail "crtrec did not exit"

# 1. Config setting export-crt: unset defaults to on; rejects invalid values.
if "$BM" config get export-crt >/dev/null 2>&1; then
  fail "export-crt should be unset initially"
fi
if "$BM" config set export-crt maybe >/dev/null 2>&1; then
  fail "export-crt accepted invalid value"
fi

# 2. Default (unset -> on), --no-crt, --crt, and refusing --crt --no-crt together.
"$BM" manager export crtrec html "$TEST_ROOT/default.html" || fail "default html export failed"
html_is_crt "$TEST_ROOT/default.html" || fail "default HTML export did not enable CRT"

"$BM" manager export crtrec html "$TEST_ROOT/flag-off.html" --no-crt || fail "--no-crt html export failed"
html_is_plain "$TEST_ROOT/flag-off.html" || fail "--no-crt did not disable CRT"

if "$BM" manager export crtrec html "$TEST_ROOT/both-flags.html" --crt --no-crt >/dev/null 2>&1; then
  fail "export accepted --crt and --no-crt together"
fi
[ ! -e "$TEST_ROOT/both-flags.html" ] || fail "rejected --crt --no-crt created output file"

# 3. export-crt off makes default unchecked; --crt overrides it back on.
"$BM" config set export-crt off >/dev/null || fail "config set export-crt off failed"
[ "$("$BM" config get export-crt)" = "off" ] || fail "config get export-crt != off"

"$BM" manager export crtrec html "$TEST_ROOT/cfg-off.html" || fail "cfg-off html export failed"
html_is_plain "$TEST_ROOT/cfg-off.html" || fail "export-crt off did not disable CRT by default"

"$BM" manager export crtrec html "$TEST_ROOT/cfg-off-flag-on.html" --crt || fail "--crt override failed"
html_is_crt "$TEST_ROOT/cfg-off-flag-on.html" || fail "--crt did not override export-crt off"

# 4. export-crt on makes default checked; --no-crt overrides it back off.
"$BM" config set export-crt on >/dev/null || fail "config set export-crt on failed"
[ "$("$BM" config get export-crt)" = "on" ] || fail "config get export-crt != on"

"$BM" manager export crtrec html "$TEST_ROOT/cfg-on.html" || fail "cfg-on html export failed"
html_is_crt "$TEST_ROOT/cfg-on.html" || fail "export-crt on did not enable CRT"

"$BM" manager export crtrec html "$TEST_ROOT/cfg-on-flag-off.html" --no-crt || fail "--no-crt override failed"
html_is_plain "$TEST_ROOT/cfg-on-flag-off.html" || fail "--no-crt did not override export-crt on"

# 5. Archive and log exports reject --crt and --no-crt cleanly and still work without them.
if "$BM" manager export crtrec archive "$TEST_ROOT/bad.runs" --crt >/dev/null 2>&1; then
  fail "archive export accepted --crt"
fi
if "$BM" manager export crtrec log "$TEST_ROOT/bad.log" --no-crt >/dev/null 2>&1; then
  fail "log export accepted --no-crt"
fi
"$BM" manager export crtrec archive "$TEST_ROOT/ok.runs" || fail "archive export failed"
"$BM" manager export crtrec log "$TEST_ROOT/ok.log" || fail "log export failed"
[ -s "$TEST_ROOT/ok.runs" ] && [ -s "$TEST_ROOT/ok.log" ] || fail "archive/log export empty"

open_crtrec_in_manager() {
  local name="$1" cols="${2:-100}" rows="${3:-24}"
  "$BM" detach --name "$name" --size "$cols" "$rows" -- "$BM" manager >/dev/null || fail "could not start $name"
  "$BM" wait "$name" --match 'Record Manager' --timeout 5000 >/dev/null || fail "$name manager did not open"
  if ! "$BM" screenshot "$name" | grep -q 'crtrec'; then
    "$BM" send "$name" -k Tab || fail "Tab to Ended failed in $name"
  fi
  "$BM" wait "$name" --match 'crtrec' --timeout 5000 >/dev/null || { "$BM" screenshot "$name" >&2; fail "crtrec not listed in $name"; }
  "$BM" send "$name" '/' --text crtrec -k Enter || fail "filter crtrec failed in $name"
  "$BM" wait "$name" --match 'filter crtrec' --timeout 5000 >/dev/null || { "$BM" screenshot "$name" >&2; fail "filter crtrec did not apply in $name"; }
}

# 5b. Plain shell recording (no screen chunks) carries its terminal width in exported HTML.
"$BM" detach --name plainsh --size 92 24 -- sh -c 'printf "hello\n"' >/dev/null || fail "could not start plainsh"
"$BM" wait plainsh --exit --timeout 10000 >/dev/null || fail "plainsh did not exit"
"$BM" manager export plainsh html "$TEST_ROOT/plainsh.html" || fail "plainsh html export failed"
grep -q '"widths":\[\[0,92\]\]' "$TEST_ROOT/plainsh.html" || fail "plainsh HTML missing stored width 92"

# Tab clicks keep the filter. Only a left click changes the CRT checkbox.
# Archive and log exports omit the checkbox.
"$BM" config unset export-crt >/dev/null || fail "config unset export-crt failed"
open_crtrec_in_manager tui 100 24

if [ "$HAVE_PYTHON3" -eq 1 ]; then
  read -r cx cy < <(text_at tui 'Running 0') || fail "could not locate Running"
  "$BM" send tui --mouse "click,$cx,$cy" || fail "could not select Running"
  "$BM" wait tui --match 'No row in this tab matches the filter' --timeout 5000 >/dev/null || fail "Running did not keep the filter"
  read -r cx cy < <(text_at tui 'Ended 1') || fail "could not locate Ended"
  "$BM" send tui --mouse "click,$cx,$cy" || fail "could not select Ended"
  "$BM" wait tui --match 'x Export' --timeout 5000 >/dev/null || fail "Ended did not restore the recording"
fi

"$BM" send tui x || fail "x failed"
"$BM" wait tui --match 'Clip Selection' --timeout 5000 >/dev/null || fail "Clip Selection did not open"
"$BM" send tui -k Enter || fail "Enter on clip failed"
"$BM" wait tui --match 'Choose a file type' --timeout 5000 >/dev/null || fail "Choose a file type did not open"
"$BM" send tui -k Enter || fail "Enter on HTML failed"
"$BM" wait tui --match '[x] CRT view' --timeout 5000 >/dev/null || { "$BM" screenshot tui >&2; fail "Save Export did not start with [x] CRT view"; }
"$BM" screenshot tui | grep -q 'Up/Down Field  Space Change  Enter Save  Esc Back' || { "$BM" screenshot tui >&2; fail "Save Export hint did not match edit form"; }

if [ "$HAVE_PYTHON3" -eq 1 ]; then
  read -r cx cy < <(text_at tui '[x] CRT view') || fail "could not locate [x] CRT view"
  # Wheel-up over [x] CRT view must NOT toggle it; send a visible marker key
  # afterward and wait on it so the wheel event is guaranteed processed first.
  "$BM" send tui --mouse "scroll-up,$((cx + 1)),$cy" || fail "mouse scroll-up failed"
  "$BM" send tui --text "WHEELMARK" || fail "wheel marker failed"
  "$BM" wait tui --match 'WHEELMARK' --timeout 5000 >/dev/null || fail "wheel marker did not render"
  "$BM" screenshot tui | grep -q '\[x\] CRT view' || { "$BM" screenshot tui >&2; fail "wheel-up unexpectedly toggled CRT view"; }
  # Button-1 click over [x] CRT view toggles it to [ ] CRT view.
  "$BM" send tui --mouse "click,$((cx + 1)),$cy" || fail "mouse click on checkbox failed"
  "$BM" wait tui --match '[ ] CRT view' --timeout 5000 >/dev/null || { "$BM" screenshot tui >&2; fail "mouse click did not untick CRT view"; }
else
  # Fallback without python3: use Down + Space to untick so the rest of the check runs.
  "$BM" send tui -k Down ' ' || fail "Down + Space failed"
  "$BM" wait tui --match '[ ] CRT view' --timeout 5000 >/dev/null || fail "Space did not untick CRT view"
  "$BM" send tui -k Up || fail "Up back to filename failed"
fi

# Typing a path containing 'c' still edits Filename while Filename is focused.
"$BM" send tui -k C-u --text "$TEST_ROOT/tui-click-crt.html" -k Enter || fail "typing filename failed"
"$BM" wait tui --match 'Export complete' --timeout 10000 >/dev/null || { "$BM" screenshot tui >&2; fail "tui click export did not complete"; }
html_is_plain "$TEST_ROOT/tui-click-crt.html" || fail "mouse-unticked TUI export still had CRT checked"
"$BM" send tui -k Enter || fail "dismiss export complete failed"
"$BM" wait tui --match 'Record Manager' --timeout 5000 >/dev/null || fail "did not return to manager"

# Verify archive and log save screens omit CRT view.
"$BM" send tui x && "$BM" wait tui --match 'Clip Selection' --timeout 5000 >/dev/null || fail "reopen export failed"
"$BM" send tui -k Enter && "$BM" wait tui --match 'Choose a file type' --timeout 5000 >/dev/null || fail "format step failed"
"$BM" send tui -k Down -k Down -k Enter || fail "select archive failed"
"$BM" wait tui --match 'Save Export' --timeout 5000 >/dev/null || fail "archive save screen failed"
if "$BM" screenshot tui | grep -q 'CRT view'; then
  fail "archive save screen unexpectedly showed CRT view"
fi
"$BM" send tui -k Escape && "$BM" wait tui --match 'Choose a file type' --timeout 5000 >/dev/null || fail "back to format failed"
"$BM" send tui -k Down -k Enter || fail "select log failed"
"$BM" wait tui --match 'Save Export' --timeout 5000 >/dev/null || fail "log save screen failed"
if "$BM" screenshot tui | grep -q 'CRT view'; then
  fail "log save screen unexpectedly showed CRT view"
fi
"$BM" end tui >/dev/null 2>&1 || true

# 7. Record Manager TUI with export-crt off: starts unchecked [ ] CRT view,
#    Down/Tab + Space toggles (c does not), and Enter from focused checkbox saves.
"$BM" config set export-crt off >/dev/null || fail "config set export-crt off failed"
open_crtrec_in_manager tui2 100 24
"$BM" send tui2 x && "$BM" wait tui2 --match 'Clip Selection' --timeout 5000 >/dev/null || fail "tui2 clip failed"
"$BM" send tui2 -k Enter && "$BM" wait tui2 --match 'Choose a file type' --timeout 5000 >/dev/null || fail "tui2 format failed"

# Check MP4 inherits export-crt off; c does not toggle it, Space does.
# MP4 fields: Filename -> Destination -> [ Browse… ] -> [ ] CRT view.
"$BM" send tui2 -k Down -k Enter || fail "select MP4 failed"
"$BM" wait tui2 --match '[ ] CRT view' --timeout 5000 >/dev/null || { "$BM" screenshot tui2 >&2; fail "MP4 did not inherit export-crt off"; }
"$BM" send tui2 -k Down -k Down -k Down c -k Up -k Up -k Up --text "CMARK" || fail "Down + c + marker on MP4 failed"
"$BM" wait tui2 --match 'CMARK' --timeout 5000 >/dev/null || fail "c marker did not render"
"$BM" screenshot tui2 | grep -q '\[ \] CRT view' || { "$BM" screenshot tui2 >&2; fail "c key unexpectedly toggled MP4 CRT view"; }
"$BM" send tui2 -k Down -k Down -k Down ' ' || fail "Down + Space on MP4 failed"
"$BM" wait tui2 --match '[x] CRT view' --timeout 5000 >/dev/null || { "$BM" screenshot tui2 >&2; fail "Space did not tick MP4 CRT view"; }
"$BM" send tui2 -k Escape && "$BM" wait tui2 --match 'Choose a file type' --timeout 5000 >/dev/null || fail "back from MP4 failed"

# Switch to HTML, set filename, Tab to CRT view checkbox, Space toggles, Enter from focused checkbox saves!
# HTML fields: Filename -> Destination -> Browse -> Speed -> Font -> CRT view (5 Tabs).
"$BM" send tui2 -k Up -k Enter || fail "select HTML failed"
"$BM" wait tui2 --match '[x] CRT view' --timeout 5000 >/dev/null || { "$BM" screenshot tui2 >&2; fail "HTML did not keep toggled state"; }
"$BM" send tui2 -k C-u --text "$TEST_ROOT/tui-enter-from-box.html" -k Tab -k Tab -k Tab -k Tab -k Tab ' ' || fail "Tab + Space off failed"
"$BM" wait tui2 --match '[ ] CRT view' --timeout 5000 >/dev/null || fail "Space did not toggle off"
"$BM" send tui2 ' ' || fail "Space back on failed"
"$BM" wait tui2 --match '[x] CRT view' --timeout 5000 >/dev/null || fail "Space did not toggle back on"
"$BM" send tui2 -k Enter || fail "Enter from focused checkbox failed"
"$BM" wait tui2 --match 'Export complete' --timeout 10000 >/dev/null || { "$BM" screenshot tui2 >&2; fail "Enter from focused checkbox did not save"; }
html_is_crt "$TEST_ROOT/tui-enter-from-box.html" || fail "Space-ticked TUI export did not have CRT checked"
"$BM" end tui2 >/dev/null 2>&1 || true

# 8. Narrow 40x16 terminal still shows the save-screen hint.
open_crtrec_in_manager tui40 40 16
"$BM" send tui40 x && "$BM" wait tui40 --match 'Clip' --timeout 5000 >/dev/null || fail "tui40 clip failed"
"$BM" send tui40 -k Enter && "$BM" wait tui40 --match 'Choose a file type' --timeout 5000 >/dev/null || fail "tui40 format failed"
"$BM" send tui40 -k Enter && "$BM" wait tui40 --match 'CRT view' --timeout 5000 >/dev/null || { "$BM" screenshot tui40 >&2; fail "tui40 save screen failed"; }
"$BM" screenshot tui40 | grep -q 'Up/Down  Space  Enter  Esc' || { "$BM" screenshot tui40 >&2; fail "40x16 save screen dropped hint"; }
"$BM" end tui40 >/dev/null 2>&1 || true

# 9. MP4 with --crt and --no-crt (skip cleanly if ffmpeg with libx264 or python3 is unavailable).
if command -v ffmpeg >/dev/null && ffmpeg -hide_banner -encoders 2>/dev/null | grep 'libx264 ' >/dev/null; then
  "$BM" manager export crtrec video "$TEST_ROOT/crt.mp4" --crt || fail "MP4 --crt export failed"
  "$BM" manager export crtrec video "$TEST_ROOT/plain.mp4" --no-crt || fail "MP4 --no-crt export failed"
  info_crt="$(ffprobe -v error -select_streams v:0 -show_entries stream=codec_name,width,height,r_frame_rate -of csv=p=0 "$TEST_ROOT/crt.mp4")"
  info_plain="$(ffprobe -v error -select_streams v:0 -show_entries stream=codec_name,width,height,r_frame_rate -of csv=p=0 "$TEST_ROOT/plain.mp4")"
  [ "$info_crt" = "h264,1280,768,16/1" ] || fail "unexpected crt.mp4 stream info: $info_crt"
  [ "$info_plain" = "h264,1280,768,16/1" ] || fail "unexpected plain.mp4 stream info: $info_plain"
  if [ "$HAVE_PYTHON3" -eq 1 ]; then
    ffmpeg -hide_banner -loglevel error -y -i "$TEST_ROOT/crt.mp4" -vf "select=eq(n\,8)" -vframes 1 -f rawvideo -pix_fmt rgb24 "$TEST_ROOT/crt.rgb"
    ffmpeg -hide_banner -loglevel error -y -i "$TEST_ROOT/plain.mp4" -vf "select=eq(n\,8)" -vframes 1 -f rawvideo -pix_fmt rgb24 "$TEST_ROOT/plain.rgb"
    python3 - "$TEST_ROOT/crt.rgb" "$TEST_ROOT/plain.rgb" <<'PY' || fail "MP4 pixel verification failed"
import sys
W, H = 1280, 768
crt = open(sys.argv[1], "rb").read()
plain = open(sys.argv[2], "rb").read()
assert len(crt) == W * H * 3 and len(plain) == W * H * 3

def px(buf, x, y):
    i = (y * W + x) * 3
    return buf[i], buf[i + 1], buf[i + 2]

c0 = px(crt, 0, 0)
p0 = px(plain, 0, 0)
assert max(c0) <= 14, f"expected dark bezel corner in CRT MP4, got {c0}"
assert sum(c0) < sum(p0), f"expected CRT corner {c0} darker than plain corner {p0}"

bright = 0
for y in range(340, 440):
    for x in range(340, 940):
        r, g, b = px(crt, x, y)
        if max(r, g, b) > 140:
            bright += 1
assert bright > 500, f"expected rendered text in center of CRT MP4, found only {bright} bright pixels"
PY
    # A program can switch to the alternate screen and exit between two video frames.
    "$BM" detach --name shortvideo --size 80 24 -- sh -c '
      printf "\033[?1049h\033[2J\033[?25l\033[12;20H\033[107;30mSHORT ALTERNATE SCREEN RECORDING\033[0m"
    ' >/dev/null || fail "could not start shortvideo"
    "$BM" wait shortvideo --exit --timeout 5000 >/dev/null || fail "shortvideo did not exit"
    "$BM" manager export shortvideo video "$TEST_ROOT/short.mp4" --no-crt || fail "short MP4 export failed"
    ffmpeg -nostdin -v error -i "$TEST_ROOT/short.mp4" -f rawvideo -pix_fmt gray "$TEST_ROOT/short.gray"
    python3 - "$TEST_ROOT/short.gray" <<'PY' || fail "MP4 lost the final screen"
from pathlib import Path
import sys
last = Path(sys.argv[1]).read_bytes()[-1280 * 768:]
assert len(last) == 1280 * 768
assert sum(pixel > 180 for pixel in last) > 1000
PY
  else
    echo "test_export_crt: skipping MP4 pixel inspection (python3 unavailable)"
  fi
else
  echo "test_export_crt: skipping MP4 test (ffmpeg with libx264 unavailable)"
fi

echo "test_export_crt: PASS"
