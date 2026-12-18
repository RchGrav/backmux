#!/usr/bin/env bash
# Each zone inherits the global speed and weather until changed.
set -euo pipefail
. "$(dirname "$0")/as_test_user.sh"

ROOT="$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)"
BM="${BACKMUX_TEST_BIN:-$ROOT/backmux-test}"

if [ ! -x "$BM" ]; then
  echo "test_console_fx: $BM not found; run 'make backmux-test' first" >&2
  exit 1
fi

TEST_ROOT="$(mktemp -d "${TMPDIR:-/tmp}/backmux-console-fx.XXXXXX")"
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

"$BM" config set wizard skipped
"$BM" config set fx-location off
"$BM" config set fx on
"$BM" config set fx-attach off
"$BM" config set slide off
"$BM" -dt --name zonetest --size 110 34 -- "$BM" shell /bin/sh
"$BM" wait zonetest --match Records --timeout 5000
# Start a storm, visit all the other zones and return to the same scene.
"$BM" send zonetest -k C-Space e --keys 'Down Down Down Down Down Down Right Right'
"$BM" wait zonetest --regex 'Screen effect +storm' --timeout 3000
"$BM" send zonetest -k Escape
for z in 2 3 4 5 6 7 8 9 1; do
 "$BM" send zonetest -k C-Space -k t
 "$BM" wait zonetest --match 'Terminal zones' --timeout 5000
 "$BM" send zonetest "$z"
 "$BM" wait zonetest --match "Window Panel · zone $z" --timeout 5000
 "$BM" send zonetest -k Escape -k C-Space t -k C-Space e
 "$BM" wait zonetest --match "Zone $z" --timeout 3000
 scene=Off
 if [[ $z == 1 ]]; then scene=storm; fi
 "$BM" wait zonetest --regex "Screen effect +$scene" --timeout 3000
 "$BM" wait zonetest --regex "Animation speed +100%" --timeout 3000
 "$BM" send zonetest --keys 'Down Down Down Down Down Enter'
 "$BM" wait zonetest --regex 'Weather +Off' --timeout 3000
 test "$("$BM" config get "zone$z-fx-weather")" = off
 "$BM" send zonetest --keys "Down Down Down Down Down Down Down Down Right"
 "$BM" wait zonetest --regex "Animation speed +1[01][1-9]%" --timeout 3000
 test "$("$BM" config get "zone$z-fx-speed")" -gt 100
 "$BM" send zonetest -k Escape
done

"$BM" send zonetest -k C-Space r
"$BM" wait zonetest --match 'R Capture Off' --timeout 5000
for mode in Screen 'Screen + effects' Off; do
 "$BM" send zonetest R
 "$BM" wait zonetest --match "R Capture $mode" --timeout 3000
done
"$BM" send zonetest -k Tab
"$BM" wait zonetest --regex 'compositor_[0-9]+ +Recording' --timeout 3000
"$BM" send zonetest p
"$BM" wait zonetest --match PAUSED --timeout 3000
echo "Zone settings and compositor recording passed"
