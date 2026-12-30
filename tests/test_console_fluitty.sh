#!/usr/bin/env bash
set -euo pipefail
. "$(dirname "$0")/as_test_user.sh"
bm="$(realpath "${BACKMUX_TEST_BIN:-./backmux-test}")"
root="$(mktemp -d)"
export HOME="$root" XDG_RUNTIME_DIR="$root/run" XDG_STATE_HOME="$root/state" XDG_CONFIG_HOME="$root/config"
export BACKMUX_TEST_SYSTEM_STATE_DIR="$root/sys"
mkdir -p "$root"/{run,sys}
trap '"$bm" purge all >/dev/null || true; rm -rf "$root"' EXIT
send() { "$bm" send host "$@"; }
see() { "$bm" wait host --regex "$1" --timeout 6000 || { "$bm" screenshot host --ruler; exit 1; }; }
"$bm" config set wizard skipped
"$bm" config set fx-location off
"$bm" config set slide off
"$bm" detach --size 100 30 --name host -- "$bm" shell --name source /bin/sh
see '≡'
send --text 'echo FLUITTY_GLYPHS' -k Enter
see FLUITTY_GLYPHS
# BM-127. Take a single display sample after the shell signals five seconds
# of live output. The figure must extend above the old four-row cone.
send -k C-Space e
# Hidden m loads the SnowRef art fixture. It has no row in Effects.
see 'Weather.*Clear'
send -k m
send -k C-Space e
see 'Weather.*Clear'
send --keys 'Down Right Right Right Right'
see 'Weather.*Blizzard'
send -k Enter
send --text 'sleep 5 && echo WEATHER-READY' -k Enter
"$bm" wait source --regex '^WEATHER-READY' --timeout 9000
see '^WEATHER-READY'
"$bm" screenshot host --text >"$root/weather"
"$bm" screenshot host --scale 2 --image "$root/weather.png"
if [[ -n "${BACKMUX_EFFECTS_EVIDENCE:-}" ]]; then
    mkdir -p "$BACKMUX_EFFECTS_EVIDENCE"
    cp "$root/weather.png" "$BACKMUX_EFFECTS_EVIDENCE/snowman.png"
    cp "$root/weather" "$BACKMUX_EFFECTS_EVIDENCE/snowman.txt"
fi
python3 -B "$(dirname "$0")/check_snowman.py" "$root/weather.png"
"$bm" screenshot source --text >"$root/program"
python3 - "$root/weather" "$root/program" <<'PY'
from pathlib import Path
import sys

display, program = (Path(f).read_text(encoding="utf8") for f in sys.argv[1:])
rows = display.splitlines()
assert len(rows) == 30
def cells(s):
    return sum("⠁" <= c <= "⣿" for c in s)
assert cells(program) == 0, "weather leaked into program output"
sky = cells("".join(rows[2:21]))
assert sky >= 250, f"sparse blizzard ({sky} occupied cells)"
# Count dots in the head and scarf area, excluding terrain and bottom bar.
dots = [sum((ord(c)-0x2800).bit_count() for c in line[66:75] if "⠁" <= c <= "⣿")
        for line in rows[22:26]]
assert sum(dots[:2]) >= 8 and max(dots[2:]) >= 20, f"missing head or scarf {dots}"
assert cells(rows[29][62:79]) == 0, "snowman crossed into the bottom bar"
PY
# A mouse-aware program owns secondary presses even over a live snowman.
cat >"$root/mouse.py" <<'PYMOUSE'
import os, re, select, sys, termios, tty
saved = termios.tcgetattr(0)
try:
    tty.setraw(0)
    os.write(1, b"\033[?1000h\033[?1006h\r\nMOUSE_READY\r\n")
    if len(sys.argv) > 1: os.write(1, b"GRAB_READY\r\n")
    data = b""
    while not re.search(rb"\033\[<2;\d+;\d+m", data):
        assert select.select([0], [], [], 5)[0], data
        data += os.read(0, 256)
        assert len(data) < 2048
    assert re.search(rb"\033\[<2;\d+;\d+M", data), data
finally:
    os.write(1, b"\033[?1006l\033[?1000l")
    termios.tcsetattr(0, termios.TCSANOW, saved)
print("MOUSE_FORWARDED", flush=True)
PYMOUSE
send --text 'python3 "$HOME/mouse.py"' -k Enter
see '^MOUSE_READY'
send --mouse press,70,27,3 --mouse release,70,27,3
see '^MOUSE_FORWARDED'
# Native grabs must also deliver an Up over the protected bottom bar.
send --text 'python3 "$HOME/mouse.py" grab && echo GRAB_RELEASED' -k Enter
see '^GRAB_READY'
send --mouse press,70,27,3 --mouse release,70,29,3
see '^GRAB_RELEASED'
send -k C-Space e
see 'Reset world'
send -k x
send -k C-Space e
see 'Weather.*Clear'
send --keys 'Down Down Right Right'
see '140%'
send -k b
# Require Braille away from the bottom bar and map, without polling.
see '[⠂⠄⡀⠈⠐⠠⢀].*[⠂⠄⡀⠈⠐⠠⢀].*[⠂⠄⡀⠈⠐⠠⢀].*[⠂⠄⡀⠈⠐⠠⢀]'
"$bm" screenshot host --ruler
send --text 'echo SOURCE_OK' -k Enter
"$bm" wait source --match SOURCE_OK --timeout 4000
clean() { python3 -c 'import sys; sys.exit(any("⠁" <= c <= "⣿" for c in sys.stdin.read()))'; }
"$bm" screenshot source | clean
send -k C-Space e
see 'Reset world'
send --mouse click,1,1
send -k C-Space e
see 'Weather.*Blizzard'
send -k o
send -k C-Space e
# Hidden m loads the SnowRef art fixture. It has no row in Effects.
see 'Weather.*Clear'
send -k m
send --mouse press,70,27,3 --mouse drag,63,22,3 --mouse release,61,21,3
send -k C-Space e
see 'Weather.*Clear'
send --keys 'Down Left Left Left'
see 'Weather.*Thunderstorm'
send -k Enter
send --text "echo STORM_READY" -k Enter
see STORM_READY
"$bm" screenshot source | clean
send -k C-Space e
see 'Weather.*Thunderstorm'
send --keys 'Down Left'
see 'Weather.*Rain'
send -k Enter
send -k C-Space e
see 'Weather.*Rain'
send --keys 'Down Right Right'
see 'Weather.*Thaw'
send -k Enter
send -k C-Space e
see 'Local weather'
send -k x
send --text 'echo AFTER_CLEAR' -k Enter
see AFTER_CLEAR
"$bm" screenshot host | sed '$d' | clean
send -k C-Space e
see 'Weather.*Clear'
send --keys 'Down Right Right'
see 'Weather.*Snow'
send -k Enter
send --text 'echo IN_FLIGHT' -k Enter
see IN_FLIGHT
"$bm" wait source --match IN_FLIGHT --timeout 4000
"$bm" resize host 80 24
send -k C-Space e
see 'Weather.*Snow'
send -k Escape
echo "FluiTTY console OK"
