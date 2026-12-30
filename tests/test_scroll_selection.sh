#!/usr/bin/env bash
# Keep the pointer down across wheel events. Check the actual clipboard bytes.
set -euo pipefail
. "$(dirname "$0")/as_test_user.sh"
bm="$(realpath "${BACKMUX_TEST_BIN:-./backmux-test}")"
root="$(mktemp -d)"
export HOME="$root" XDG_RUNTIME_DIR="$root/run" XDG_STATE_HOME="$root/state" XDG_CONFIG_HOME="$root/config"
export BACKMUX_TEST_SYSTEM_STATE_DIR="$root/sys" BACKMUX_TEST_CLIPBOARD=1
export DISPLAY=:99 WAYLAND_DISPLAY="" PATH="$root/bin:/usr/bin:/bin"
unset WSL_DISTRO_NAME WSL_INTEROP
mkdir -p "$root"/{bin,run,sys}
trap '"$bm" purge all >/dev/null || true; rm -rf "$root"' EXIT
mkfifo "$root/clip"
cat >"$root/bin/xclip" <<'CLIP'
#!/bin/sh
cat >"$HOME/clip"
CLIP
chmod +x "$root/bin/xclip"
cp "$root/bin/xclip" "$root/bin/pbcopy"
send() { "$bm" send host "$@"; }
see() { "$bm" wait host --regex "$1" --timeout 5000 || { "$bm" screenshot host --ruler; exit 1; }; }
check() {
    python3 - "$root/clip" "$1" "$2" <<'PY'
import signal, sys
signal.alarm(5)
with open(sys.argv[1]) as f:
    got = f.read()
want = "\n".join("ROW%03d" % n for n in range(int(sys.argv[2]), int(sys.argv[3]) + 1))
assert got == want, (got, want)
PY
}
"$bm" config set wizard skipped
effects=${1:-off}
"$bm" config set fx "$effects"
"$bm" config set fx-location off
"$bm" config set fx-attach off
"$bm" detach --size 80 18 --name host -- "$bm" shell --name primary /bin/bash --norc
see 'bash-'
if [[ $effects == on ]]; then
    send -k C-Space e
    see 'Weather.*Clear'
    send --keys 'Down Down Right Right'
    see '140%'
    send --keys 'Up Left Left Left'
    see 'Weather.*Thunderstorm'
    send -k Enter
    see 'bash-'
    send -k C-Space e
    see 'Weather.*Thunderstorm'
    see 'Intensity.*140%'
    send --keys 'Up Up Up Right'
    see 'Smooth scrolling.*On'
    send -k Escape
    see 'bash-'
fi
send "python3 -c 'print(\"\033[2J\033[HREADY\"); input(); print(\"\033[?2026h\" + \"\\n\".join(\"ROW%03d\" % i for i in range(60)) + \"\033[?2026l\"); input()'" --enter
see '^READY'
send -k Enter
see ROW059
send --mouse scroll-up,5,5 --mouse scroll-up,5,5
see ROW039
send --mouse press,0,5 --mouse drag,5,9 --mouse scroll-down,5,9
see ROW057
# A focus notification must leave the current history selection intact.
send --text $'\033[O\033[I'
see ROW042
send --mouse release,5,9
check 43 50

# Start in the live grid and drag up until the anchor leaves the viewport.
send -k End
see ROW059
send --mouse press,5,12 --mouse drag,0,5
for step in {1..7}; do send --mouse scroll-up,0,5; done
see ROW024
send --mouse release,0,5
check 28 56

# Keep the drag through the last wheel step back to live output.
send --mouse press,0,4 --mouse drag,5,12
for step in {1..7}; do send --mouse scroll-down,5,12; done
see ROW059
send --mouse release,5,12
check 27 56
# A full-screen application repaints its status during the selection.
# The fixed grid must stay in place through all seven wheel events.
# Schedule three frames to span the idle refresh interval. The last frame
# signals that the application repainted while the mouse was held.
send -k Enter
see 'bash-'
cat >"$root/alternate.py" <<'APP'
from threading import Timer

print("\033[?1049h\033[2J\033[HSTART")
input()
print("\033[?2026h" + "\n".join("ROW%03d" % i for i in range(60)) + "\033[?2026l", flush=True)
input()
for n in range(1, 4):
    Timer(0.25 * n, print, args=(f"\033[16;55HFRAME{n}",), kwargs=dict(end="", flush=True)).start()
input()
print("\033[?1003h\033[?1006h\033[16;55HMOUSE1", end="", flush=True)
if input():
    print("Unexpected mouse input")
    input()
print("\033[?1003l\033[?1006l\033[2J\033[6;4H\033[7mLeft mark\033[0m", flush=True)
input()
APP
send "python3 $root/alternate.py" --enter
see '^START'
send -k Enter
see ROW059
send --mouse press,5,12 --mouse drag,0,5 --mouse scroll-up,0,5
see ROW045
"$bm" send primary --enter
"$bm" wait primary --match FRAME3 --timeout 5000
for step in {1..6}; do send --mouse scroll-up,0,5; done
see ROW045
send --mouse release,0,5
check 49 56
# A fixed-grid application can repaint without producing evicted rows.
# Alt-drag selects the visible rows. Neither the modified wheel event nor
# subsequent plain wheel events should reach the application mid-selection.
see FRAME3
"$bm" send primary --enter
see MOUSE1
send --text $'\033[<8;6;13M\033[<40;1;6M\033[<72;1;6M'
for step in {1..6}; do send --mouse scroll-up,0,5; done
send --text $'\033[<8;1;6m'
check 51 58
"$bm" send primary --enter
# The application owns the reverse-video mark on the left. A separate
# selection on the right must be visible before release and copy its text.
see 'Left mark'
"$bm" open --name second -- /bin/sh -c 'printf "\033[6;4HRight  \033[7mtext\033[0m"; exec cat'
see 'Right  text'
pointer() { "$bm" send --mux --mouse "$1"; }
capture() { "$bm" screenshot --mux --scale 1 --image "${BACKMUX_SELECTION_IMAGES:-$root}/$1-$effects.png"; }
capture before
pointer press,43,6
pointer drag,53,6
capture held
if pointer click,14,7 2>/dev/null; then echo "Click stole a held selection"; exit 1; fi
pointer release,53,6
capture released
PYTHONPATH="$(dirname "$0")" python3 - "$root/clip" "${BACKMUX_SELECTION_IMAGES:-$root}" "$effects" <<'PY'
from pathlib import Path
import signal, sys
from mcp_capture import pixel_reader
signal.alarm(5)
with open(sys.argv[1]) as f:
    got = f.read()
assert got == "Right  text", repr(got)
# At scale 1 the default ruler offsets the 8x16 cell grid by 34x42.
def background(stage, col):
    image = Path(sys.argv[2]) / f"{stage}-{sys.argv[3]}.png"
    return pixel_reader(image.read_bytes())(34 + 8 * col, 42 + 16 * 6)
for col in (3, 7, 11):
    assert background("before", col) == background("held", col) == background("released", col)
for col in (43, 48, 50):
    assert background("held", col) == (153, 204, 102)
    assert background("released", col) != background("held", col)
PY

# Verify immediate scrollback and warm Pinot cache reuse across repeated
# enter -> leave -> enter cycles on a mouse-enabled primary-screen pane with
# zero "Loading scrollback..." flash.
"$bm" open --name mouse_hist -- python3 -c 'print("\033[?1000h\033[?1006h" + "\n".join("HIST%03d" % i for i in range(80)), flush=True); import time; time.sleep(60)'
see 'HIST079'
for cycle in 1 2 3; do
    send -k C-Space -k PageUp
    see 'HIST0(6[0-9]|7[0-3])'
    snap=$("$bm" screenshot host)
    if printf '%s' "$snap" | grep -q 'Loading scrollback'; then
        echo "Unexpected Loading scrollback on cycle $cycle" >&2
        printf '%s\n' "$snap" >&2
        exit 1
    fi
    send -k Home
    see 'HIST000'
    send -k End
    see 'HIST079'
done

echo "Scroll selection passed with effects $effects"
