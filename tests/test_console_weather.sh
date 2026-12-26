#!/usr/bin/env bash
# Check the location editor without contacting a geocoder or a weather service.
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
for query in 'Cambridge, MA' 'New York' 02139; do
    "$bm" config set fx-location "$query"
    test "$("$bm" config get fx-location)" = "$query"
done
"$bm" config set fx-location off
"$bm" config set fx-attach off
"$bm" config set slide off
"$bm" detach --size 150 26 --name host -- "$bm" shell /bin/sh
see '≡'
if "$bm" screenshot host | grep -Eq 'Weather| WX |ALERT'; then exit 1; fi
send -k C-Space e
see 'Weather +On .*needs Special effects'
send --keys 'Down Down Down Down Down'
see 'Weather appears when Special effects is on'
send --keys 'Up Up Up Up Up Enter'
see 'Special effects +On'
if "$bm" screenshot host | grep -q 'needs Special effects'; then exit 1; fi
send -k Escape
see '≡'
send --mouse 'click,2,25'
see 'Buttons...'
send b
see 'Button Manager'
send --keys 'Up Up Space Escape'
see ' Weather'
left=$("$bm" screenshot host --ruler | tail -1)
left=${left#*|}
left=${left%%Weather*}
send --mouse "click,${#left},25"
see 'Clock only'
see 'Alert checks off'
send l -k C-u --text 30,181 -k Enter
see 'Cannot save location'
send -k Escape
see 'Clock only'
send l -k C-u --text off -k Enter
see 'Alert checks off'
test "$("$bm" config get fx-location)" = off
send e
see 'Special effects'
send w
see 'Local weather'
send -k Escape
see '≡'
send -k C-Space e --keys 'Down Down Down Down Down Enter Escape'
see '≡'
test "$("$bm" config get zone1-fx-weather)" = off
send --mouse 'click,2,25'
see 'Buttons...'
send b
see 'Button Manager'
send --keys 'Up Up Space Escape'
see '≡'
if "$bm" screenshot host | grep -Eq 'Weather| WX '; then exit 1; fi
echo 'Weather controls passed'
