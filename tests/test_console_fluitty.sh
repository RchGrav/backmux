#!/usr/bin/env bash
# Verify clean Blood-core console presentation, mouse grab forwarding across the
# bottom bar, and inert retirement of legacy FluiTTY weather/snow overlays.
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
send --text 'echo FLUITTY_CLEAN_PRESENT' -k Enter
see FLUITTY_CLEAN_PRESENT
# Triggering retired Effects shortcut shows notice cleanly without Braille weather pollution.
send -k C-Space e
see 'retired'
# Mouse-aware program owns secondary presses and releases even over the bottom bar.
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
send --text 'python3 "$HOME/mouse.py" grab && echo GRAB_RELEASED' -k Enter
see '^GRAB_READY'
send --mouse press,70,27,3 --mouse release,70,29,3
see '^GRAB_RELEASED'
"$bm" screenshot source | python3 -c 'import sys; sys.exit(any("⠁" <= c <= "⣿" for c in sys.stdin.read()))'
echo "Clean Blood-core presenter & retired FluiTTY effects OK"
