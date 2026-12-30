#!/usr/bin/env bash
# Actual display capture complements the controlled material fixtures. Keep
# the pane output stationary while the enclosing console paints over it.
set -euo pipefail
. "$(dirname "$0")/as_test_user.sh"
bm="$(realpath "${BACKMUX_TEST_BIN:-./backmux-test}")"
root="$(mktemp -d)"
export HOME="$root" XDG_RUNTIME_DIR="$root/run" XDG_STATE_HOME="$root/state" XDG_CONFIG_HOME="$root/config"
export BACKMUX_TEST_SYSTEM_STATE_DIR="$root/sys"
out="${BACKMUX_OPTICS_EVIDENCE:-$root/frames}"
mkdir -p "$root"/{run,state,config,sys} "$out"
trap '"$bm" purge all >/dev/null || true; rm -rf "$root"' EXIT
"$bm" config set wizard skipped
"$bm" config set fx-location off
"$bm" config set slide off
cat >"$root/chart.py" <<'PY'
import os
print("\033[2J\033[?25l", end="")
def line(row, col, style, title):
    print(f"\033[{row};{col}H\033[{style}m{title}\033[0m", end="")
line(1, 4, "38;2;175;175;175", "Gray")
line(2, 18, "97;44", "Overcast")
line(3, 42, "97;40", "Nightfall")
line(5, 54, "38;5;255;48;5;236", "Highlights")
last = os.get_terminal_size().lines
for row in [last - 5, last - 2]:
    line(row, 5, "97;48;2;12;167;82", "Meadow")
    line(row, 19, "97;48;2;199;173;12", "Sunlight")
    line(row, 34, "97;44", "Ocean")
    line(row, 46, "7;42;37", "Reverse")
    line(row, 60, "38;2;96;16;16;48;2;244;160;160", "Scarlet")
line(last - 1, 9, "97", "North")
line(last - 1, 31, "97", "Ridge")
print("\033[9;2H", end="")
input()
PY
"$bm" detach --size 80 24 --name host -- "$bm" shell --name source python3 "$root/chart.py"
python3 -BI - "$bm" "$out" "$(dirname "$0")" <<'PY'
import json
from pathlib import Path
from subprocess import check_output
import sys

bm, out = sys.argv[1], Path(sys.argv[2])
sys.path.insert(0, sys.argv[3])
from mcp_capture import pixel_reader

def samples(name):
    # Pixel coordinates include the ruler at scale two. Sample the
    # backgrounds and glyphs in the first column of each application color.
    pixel = pixel_reader((out / (name + ".png")).read_bytes())
    return [tuple(pixel(68 + 16*x + dx, 84 + 32*y + dy)
                  for dy in range(0, 32, 2) for dx in range(0, 16, 2))
            for x, y in [(3, 1), (17, 2), (41, 3), (53, 5),
                         (4, 20), (18, 20), (33, 20), (45, 20), (59, 20)]]


def run(*args):
    return check_output([bm, *args], text=True, timeout=20)

def see(text, *extra):
    run("wait", "host", "--regex", text, "--timeout", "12000", *extra)

def send(keys):
    run("send", "host", "--keys", keys)

def menu():
    send("C-Space e")
    see("Weather.*Clear")
    send("Down Down " + " ".join(["Right"] * 20))
    see("Intensity.*500%")

def capture(name):
    lines = run("screenshot", "host", "--text")
    assert all(label in lines for label in (
        "Gray", "Overcast", "Nightfall", "Highlights", "North", "Ridge",
        "Meadow", "Sunlight", "Ocean", "Reverse", "Scarlet")), lines
    assert run("screenshot", "source", "--text") == source
    (out / (name + ".txt")).write_text(lines)
    run("screenshot", "host", "--scale", "2", "--image", str(out / (name + ".png")))
    return lines

see("North.*Ridge")
source = run("screenshot", "source", "--text")
initial = capture("native")
native = samples("native")
for mode, key in [("blizzard", "b"), ("rain", "r"), ("storm", "Up Left Left Left Enter")]:
    menu()
    send(key)
    see("[⠁-⣿].*[⠁-⣿].*[⠁-⣿]")
    seen = set()
    previous = 0
    for seconds in (0, 3, 6, 12):
        if seconds:
            # Wait for a quiet source *and* fresh output from its console.
            # Do not scrape every intervening animation frame.
            seq = json.loads(run("screenshot", "host", "--json"))["output_seq"]
            run("wait", "source", "--idle", str(1000 * (seconds - previous)), "--timeout", "12000")
            see("North.*Ridge", "--since", str(seq))
        previous = seconds
        seen.add(capture(f"{mode}-{seconds:02d}"))
    assert len(seen) == 4 and initial not in seen
    send("C-Space e")
    see("Reset world")
    opened = json.loads(run("screenshot", "host", "--json"))["output_seq"]
    send("x")
    see("North {17}Ridge", "--since", str(opened))
    restored = capture(mode + "-reset")
    assert restored.splitlines()[1:-1] == initial.splitlines()[1:-1], restored
    assert samples(mode + "-reset") == native, "colors changed across reset"
    if mode != "blizzard":
        water = samples(mode + "-12")[4:]
        assert all(a != b for a, b in zip(water, native[4:])), "dry highlight"
        assert len({cell[0] for cell in water}) == 5, "highlights collapsed"
        for cell in water[:3]:
            r, g, b = max(cell, key=sum)
            assert b > g > r, (r, g, b)
    print(mode, "four distinct live cuts, source untouched, reset restored text and colors")
PY
