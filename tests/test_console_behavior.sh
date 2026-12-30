#!/usr/bin/env bash
# The native player must reconstruct effects after the original scene is gone.
set -euo pipefail
. "$(dirname "$0")/as_test_user.sh"
bm="$(realpath "${BACKMUX_TEST_BIN:-./backmux-test}")"
root="$(mktemp -d)"
export HOME="$root" XDG_RUNTIME_DIR="$root/run" XDG_STATE_HOME="$root/state" XDG_CONFIG_HOME="$root/config"
export BACKMUX_TEST_SYSTEM_STATE_DIR="$root/sys" BACKMUX_BEHAVIOR_SIDECAR="$root/scene.pinot"
mkdir -p "$root"/{run,sys}
trap '"$bm" purge all >/dev/null || true; rm -rf "$root"' EXIT
send() { "$bm" send host "$@"; }
see() { "$bm" wait host --regex "$1" --timeout 6000 || { "$bm" screenshot host --ruler; exit 1; }; }
"$bm" config set wizard skipped
"$bm" config set fx-location off
"$bm" config set slide off
# Both seeks are fractions of the complete pane run, including cold startup.
started=$(python3 -c 'import time; print(time.monotonic_ns() // 1000000)')
"$bm" detach --size 100 30 --name host -- "$bm" shell --name source /bin/sh
see '≡'
send --text 'echo PLAYBACK_SENTINEL' -k Enter
see '^PLAYBACK_SENTINEL'
send -k C-Space e
see 'Weather.*Clear'
send --keys 'Down Right Right Right Right'
see 'Weather.*Blizzard'
send -k Enter
see '[⠂⠄⡀⠈⠐⠠⢀].*[⠂⠄⡀⠈⠐⠠⢀].*[⠂⠄⡀⠈⠐⠠⢀]'
# Start the quiet interval AFTER the first rendered effects. Otherwise source
# idle can already have elapsed before the engine even attached. Ensure the
# midpoint of the recording falls after this marker even under a cold build.
send --text 'echo EFFECTS_ATTACHED' -k Enter
"$bm" wait source --regex '^EFFECTS_ATTACHED' --timeout 10000
see '^EFFECTS_ATTACHED'
ready=$(python3 -c 'import time; print(time.monotonic_ns() // 1000000)')
quiet=$((ready - started + 1200))
if (( quiet < 2400 )); then quiet=2400; fi
"$bm" wait source --idle "$quiet" --timeout "$((quiet + 6000))"
test -s "$root/scene.fbeh"
"$bm" screenshot host --text >"$root/live"
if grep -F 'effects follower' "$root/live"; then exit 1; fi
send -k C-Space e
see 'Reset world'
send -k x
send --text 'echo CLEARED' -k Enter
see '^CLEARED'
"$bm" screenshot host --text >"$root/cleared"
send -k C-Space -k ',' -k End
see PAUSED
"$bm" screenshot host --ruler
# At 100 columns, seek spans columns 35–67. Read the row from the rendered bar.
row=$("$bm" screenshot host --text | awk '/PAUSED/ { print NR-1; exit }')
cut() {
    send --mouse "click,$1,$row"
    # Wait for the requested progress fill (33 cells over 32 intervals).
    # A paused frame from the previous cut cannot satisfy this condition.
    see "PAUSED[^█]*█{$(($1 - 35))}[^█]"
    "$bm" screenshot host --text >"$root/$2"
}
cut 52 first
cut 59 forward
cut 52 reverse
"$bm" screenshot source --text >"$root/program"
# Removing the optional track must leave the original terminal recording usable.
send -k Escape
see '^CLEARED'
mv "$root/scene.fbeh" "$root/scene.saved"
send -k C-Space -k ',' -k End
see PAUSED
cut 52 absent
python3 - "$root" <<'PY'
from pathlib import Path
import sys
root = Path(sys.argv[1])
def body(name):
    return (root / name).read_text().splitlines()[:-2]
def effects(name):
    lines = body(name)
    assert any('PLAYBACK_SENTINEL' in line for line in lines), lines
    return {(x, y): c for y, line in enumerate(lines)
            for x, c in enumerate(line) if '⠁' <= c <= '⣿'}
assert not effects('cleared') and not effects('program') and not effects('absent')
first, forward, reverse = map(effects, ('first', 'forward', 'reverse'))
assert len(first) > 20 and len(forward) > 20, (len(first), len(forward))
assert first != forward and first == reverse
assert body('first') == body('reverse')
print(f"Native playback rendered {len(first)} then {len(forward)} effects cells. "
      "Reverse restored an identical frame. The program and missing-track playback stayed clean.")
PY
