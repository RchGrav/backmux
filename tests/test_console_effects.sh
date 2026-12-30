#!/usr/bin/env bash
# Exercise the session-wide dialog through an isolated, real outer terminal.
set -euo pipefail
. "$(dirname "$0")/as_test_user.sh"
bm="$(realpath "${BACKMUX_TEST_BIN:-./backmux-test}")"
root="$(mktemp -d)"
export HOME="$root" XDG_RUNTIME_DIR="$root/run" XDG_STATE_HOME="$root/state" XDG_CONFIG_HOME="$root/config"
export BACKMUX_TEST_SYSTEM_STATE_DIR="$root/sys"
out="${BACKMUX_EFFECTS_EVIDENCE:-$root/screens}"
mkdir -p "$root"/{run,sys} "$out"
trap '"$bm" purge all >/dev/null || true; rm -rf "$root"' EXIT
send() { "$bm" send host "$@"; }
see() { "$bm" wait host --regex "$1" --timeout 6000 || { "$bm" screenshot host --ruler; exit 1; }; }
open_menu() { send -k C-Space e; see 'Enter or v'; }
capture() {
    see "$2"
    local file="$out/${cols}x${rows}-$1"
    "$bm" screenshot host --text >"$file.txt"
    "$bm" screenshot host --image "$file.png"
    grep -q '╭─ Effects ─' "$file.txt"
    if grep -Eq 'Snowman|Effects.*Zone|effects follower|could not prepare' "$file.txt"; then
        cat "$file.txt"
        exit 1
    fi
}
"$bm" config set wizard skipped
"$bm" config set fx-location off
"$bm" config set slide off
"$bm" detach --size 80 24 --name host -- "$bm" shell --name source /bin/sh
see '≡'
for cols in 80 100; do
    rows=24
    if (( cols == 100 )); then
        rows=30
        "$bm" resize host "$cols" "$rows"
    fi
    open_menu
    capture visibility 'Effects +< +On'
    send -k v
    see 'Effects +< +Hidden'
    send -k Enter
    see 'Effects +< +On'
    send --keys 'j h'
    see 'Set a location first'
    send -k Enter
    see 'Alert checks off'
    send -k Escape
    open_menu
    send --keys 'Down Right Right'
    capture precipitation 'Secondary drag rolls snowballs'
    see 'Weather.*Snow'
    send -k Enter
    open_menu
    see 'Weather.*Snow'
    send --keys 'Down Down Right'
    capture intensity 'Intensity.*120%'
    send -k '-'
    see 'Intensity.*100%'
    send --keys 'Left Left Left Left Left'
    see 'Intensity.*20%'
    send --keys 'Right Right Right Right'
    see 'Intensity.*100%'
    send --keys 'j l'
    capture flow 'Water flow.*Per pane'
    send -k Enter
    see 'Water flow.*Porous'
    send --keys 'j l'
    capture drainage 'Drainage.*Soil'
    send -k Enter
    see 'Drainage.*Manual'
    send -k Right
    see 'Drainage.*Open'
    send -k Left
    see 'Drainage.*Manual'
    send -k j
    capture drain 'Enter or d drains'
    send -k Enter
    open_menu
    see 'Weather.*Snow'
    see 'Water flow.*Porous'
    see 'Drainage.*Manual'
    send --keys 'k k k k k Enter'
    capture inhabitants 'Inhabitants.*Off'
    send -k Right
    see 'Inhabitants.*On'
    # Coordinates are zero-based. Find the track from its displayed row.
    y=$(awk '/Animation speed/ {print NR-1; exit}' "$out/${cols}x${rows}-drain.txt")
    start=$(((cols - 58) / 2 + 23))
    end=$((start + 26))
    send --mouse "press,$start,$y" --mouse "drag,$end,$y" --mouse "release,$end,$y"
    capture speed 'Animation speed.*500%'
    test "$("$bm" config get fx-speed)" = 500
    send --mouse "click,$start,$y"
    see 'Animation speed.*20%'
    send --mouse "click,$((start+13)),$y"
    see 'Animation speed.*100%'
    test "$("$bm" config get fx-speed)" = 100
    send -k j
    capture smooth-off 'Smooth scrolling.*Off'
    send -k Right
    capture smooth-on 'Smooth scrolling.*On'
    see 'Animate pane scrolling'
    send -k Enter
    see 'Smooth scrolling.*Off'
    send --mouse "click,$((start+4)),$((y+1))"
    see 'Smooth scrolling.*On'
    send -k j
    capture weather 'Enter or w opens the report'
    see 'Local weather.*Clock only'
    send -k Enter
    see 'Alert checks off'
    send -k Escape
    open_menu
    send -k Up
    capture reset 'Enter or x clears'
    send -k Enter
    open_menu
    see 'Drainage.*Auto-level'
    see 'Water flow.*Across panes'
    see 'Weather.*Clear'
    # Reset world affects weather, not the console scrolling preference.
    see 'Smooth scrolling.*On'
    send --mouse "click,$start,$((y+1))"
    see 'Smooth scrolling.*Off'
    send --mouse "click,$((start+32)),$((y-6))"
    see 'Weather.*Flurries'
    send --mouse "click,$((start+4)),$((y-6))"
    open_menu
    see 'Weather.*Flurries'
    send -k d
    open_menu
    see 'Weather.*Flurries'
    send -k w
    see 'Alert checks off'
    send -k Escape
    open_menu
    send -k x
    send --text "echo VERIFIED_$cols" -k Enter
    see "^VERIFIED_$cols"
    echo "Effects $cols x $rows passed"
done
