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
send -k C-Space e
see 'Living Type'
send --keys 'Right Right'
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
see 'Clear scene'
send --mouse click,1,1
send -k C-Space e
see 'End precipitation'
send -k o
send -k C-Space e
see Snowman
send -k m
send --mouse press,70,27,3 --mouse drag,63,22,3 --mouse release,61,21,3
send -k C-Space e
see Rain
send -k r
send -k C-Space e
see Thaw
send -k t
send -k C-Space e
see 'Local weather'
send -k x
send --text 'echo AFTER_CLEAR' -k Enter
see AFTER_CLEAR
"$bm" screenshot host | sed '$d' | clean
send -k C-Space e
see 'Living Type'
send -k l
send --text 'echo IN_FLIGHT' -k Enter
see IN_FLIGHT
"$bm" wait source --match IN_FLIGHT --timeout 4000
"$bm" resize host 80 24
send -k C-Space e
see Blizzard
send -k Escape
echo "FluiTTY console OK"
