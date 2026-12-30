#!/usr/bin/env bash
# Capture live VT movement independently of the deterministic quarter-row probe.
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
cat >"$root/board.py" <<'PY'
import os
import tty

tty.setraw(0)
def show(text):
    os.write(1, text.encode())

show("\033[?25l\033[2J\033[3;4H\033[38;5;75mDEPARTURES   /   LONDON"
     "\033[20;4H\033[38;5;214mAll times local\033[0m")
for i, city in enumerate(["Copenhagen", "Geneva", "Lisbon", "Vancouver", "Paris", "Berlin"]):
    show(f"\033[{7 + 2*i};4H{10 + i}:30      {city:<26}    Flight {754+i}     Gate {15+i}")
show("\033[7;17r")
assert os.read(0, 1) == b"u"
show("\033[S\033[17;4H16:10      Stockholm                     Flight 760     Gate 21")
assert os.read(0, 1) == b"d"
show("\033[T\033[7;4H10:35      Copenhagen                    Flight 754     Gate 17")
os.read(0, 1)
PY
"$bm" detach --size 80 24 --name host -- "$bm" shell --name source python3 "$root/board.py"
see() { "$bm" wait host --regex "$1" --timeout 6000 || { "$bm" screenshot host --ruler; exit 1; }; }
send() { "$bm" send host --keys "$1"; }
capture() {
    "$bm" screenshot host --json >"$out/scroll-$1.json"
    "$bm" screenshot host --image "$out/scroll-$1.png"
    "$bm" screenshot host --text >"$out/scroll-$1.txt"
    grep -q 'DEPARTURES' "$out/scroll-$1.txt"
    grep -q 'All times local' "$out/scroll-$1.txt"
}
see 'Flight 759'
send 'C-Space e'
see 'Smooth scrolling.*Off'
send 'Up Up Up Enter'
see 'Smooth scrolling.*On'
send Escape
see 'Flight 754'
capture native
for dir in up down; do
    if [[ $dir == up ]]; then key=u; match=Stockholm; else key=d; match='10:35'; fi
    send "$key"
    see '[⠁-⣿][⠁-⣿][⠁-⣿][⠁-⣿]'
    capture "$dir"
    "$bm" screenshot source --text >"$out/source-$dir.txt"
    grep -q "$match" "$out/source-$dir.txt"
    see "$match"
    capture "$dir-aligned"
    python3 - "$out" "$dir" <<'PY'
from pathlib import Path
import sys

out, direction = Path(sys.argv[1]), sys.argv[2]
def rows(name):
    return (out / (name + ".txt")).read_text().splitlines()
source = rows("source-" + direction)
moving = rows("scroll-" + direction)
aligned = rows("scroll-" + direction + "-aligned")
assert any("⠁" <= c <= "⣿" for row in moving[7:18] for c in row)
assert aligned[1:1+len(source)] == source, (source, aligned)
assert moving[:7] == aligned[:7] and moving[18:-1] == aligned[18:-1]
print(direction, "live Braille motion, native source and exact handoff")
PY
done
