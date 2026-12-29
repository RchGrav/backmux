#!/usr/bin/env bash
# Retained configuration, UI timing, input and process boundary regressions.
set -euo pipefail
. "$(dirname "$0")/as_test_user.sh"

ROOT="$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)"
BM="${BACKMUX_TEST_BIN:-$ROOT/backmux-test}"

if [ ! -x "$BM" ]; then
  echo "test_console_motion: $BM not found; run 'make backmux-test' first" >&2
  exit 1
fi

TEST_ROOT="$(mktemp -d "${TMPDIR:-/tmp}/backmux-console-fx.XXXXXX")"
mkdir -p "$TEST_ROOT/home" "$TEST_ROOT/run" "$TEST_ROOT/sys"
export HOME="$TEST_ROOT/home"
export XDG_STATE_HOME="$TEST_ROOT/home/.local/state"
export XDG_CONFIG_HOME="$TEST_ROOT/home/.config"
export XDG_RUNTIME_DIR="$TEST_ROOT/run"
export BACKMUX_TEST_SYSTEM_STATE_DIR="$TEST_ROOT/sys"
export SHELL=/bin/sh

cleanup() {
  "$BM" purge all >/dev/null 2>&1 || true
  rm -rf "$TEST_ROOT"
}
trap cleanup EXIT

fail() {
  echo "test_console_motion: FAIL: $*" >&2
  exit 1
}

# 1. Config defaults and validation.
if "$BM" config set fx maybe >/dev/null 2>&1; then fail "fx accepted invalid value"; fi
if "$BM" config set fx-speed 2x >/dev/null 2>&1; then fail "fx-speed accepted invalid value"; fi
if "$BM" config set fx-attach crt-on >/dev/null 2>&1; then fail "fx-attach accepted invalid value"; fi
if "$BM" config set fx-detach crt-off >/dev/null 2>&1; then fail "fx-detach accepted invalid value"; fi
if "$BM" config set fx-kill vortex >/dev/null 2>&1; then fail "fx-kill accepted invalid value"; fi
if "$BM" config set fx-tui burn >/dev/null 2>&1; then fail "fx-tui accepted invalid value"; fi
if "$BM" config set fx-weather storm >/dev/null 2>&1; then fail "fx-weather accepted invalid value"; fi
if "$BM" config set fx-flow river >/dev/null 2>&1; then fail "fx-flow accepted invalid value"; fi
if "$BM" config set fx-drain siphon >/dev/null 2>&1; then fail "fx-drain accepted invalid value"; fi
if "$BM" config set fx-life fish >/dev/null 2>&1; then fail "fx-life accepted invalid value"; fi

for flow in zone pane porous; do
  "$BM" config set fx-flow "$flow" >/dev/null || fail "fx-flow rejected $flow"
  [ "$("$BM" config get fx-flow)" = "$flow" ] || fail "fx-flow readback $flow"
done
"$BM" config unset fx-flow >/dev/null

for drain in manual overflow open soil; do
  "$BM" config set fx-drain "$drain" >/dev/null || fail "fx-drain rejected $drain"
  [ "$("$BM" config get fx-drain)" = "$drain" ] || fail "fx-drain readback $drain"
done
"$BM" config unset fx-drain >/dev/null

for bad in -1 1000 left 12x; do
  if "$BM" config set fx-drain-at "$bad" >/dev/null 2>&1; then fail "fx-drain-at accepted $bad"; fi
done
for at in 0 42 auto; do
  "$BM" config set fx-drain-at "$at" >/dev/null || fail "fx-drain-at rejected $at"
  [ "$("$BM" config get fx-drain-at)" = "$at" ] || fail "fx-drain-at readback $at"
done
"$BM" config unset fx-drain-at >/dev/null

for life in off on; do
  "$BM" config set fx-life "$life" >/dev/null || fail "fx-life rejected $life"
  [ "$("$BM" config get fx-life)" = "$life" ] || fail "fx-life readback $life"
done
"$BM" config unset fx-life >/dev/null

for point in 91,0 30,191 30 nan,42; do
  if "$BM" config set fx-location "$point" >/dev/null 2>&1; then fail "Accepted $point"; fi
done
"$BM" config set fx-location 40,-75 >/dev/null
[ "$("$BM" config get fx-location)" = 40.0000,-75.0000 ] || fail "Location"
"$BM" config set fx-location auto >/dev/null
[ "$("$BM" config get fx-location)" = auto ] || fail "Automatic location"
"$BM" config unset fx-location >/dev/null
# Keep the console test independent of external services.
"$BM" config set fx-location off >/dev/null

# These scenes exercise the optional bar controls and their hit targets.
"$BM" config set bar-layout 'L:windows,zones,drain;R:records' >/dev/null || fail "set bar controls"
"$BM" config set wizard skipped >/dev/null || fail "config set wizard skipped failed"

if "$BM" config set fx-speed medium >/dev/null 2>&1; then fail "fx-speed accepted medium"; fi
printf 'fx-speed medium\n' >>"$HOME/.config/backmux/config"
[ "$("$BM" config get fx-speed)" = slow ] || fail "Saved medium should read as slow"
printf 'fx-speed 10\n' >>"$HOME/.config/backmux/config"
[ "$("$BM" config get fx-speed)" = 20 ] || fail "Saved minimum should use the new floor"
grep -qx 'fx-speed 10' "$HOME/.config/backmux/config" || fail "Reading the speed changed the file"
"$BM" config unset fx-speed >/dev/null || fail "Cannot clear the saved speed"

# 2. Test the slider independently of the Slide setting.
"$BM" detach --name fxhost --size 100 30 -- "$BM" shell /bin/sh >/dev/null || fail "launch fxhost failed"
"$BM" wait fxhost --regex 'Records|Info| WX | Weather ' --timeout 8000 >/dev/null || { "$BM" screenshot fxhost >&2; fail "compositor bar did not appear"; }

for value in 0 9 10 19 501 -1 25.5; do
  if "$BM" config set fx-speed "$value" >/dev/null 2>&1; then fail "fx-speed accepted $value"; fi
done
"$BM" send fxhost -k C-Space p --mouse click,59,14
"$BM" wait fxhost --regex '500%' --timeout 5000 >/dev/null || fail "Click during menu opening"
"$BM" send fxhost --mouse click,46,14
"$BM" wait fxhost --match '━━━━━━━━━━━━━●─────────────  100%' --timeout 5000 >/dev/null || fail "Missing speed slider"
"$BM" send fxhost --mouse click,59,14 -k Right
"$BM" wait fxhost --match '━━━━━━━━━━━━━━━━━━━━━━━━━━●  500%' --timeout 5000 >/dev/null || fail "Maximum speed"
[ "$("$BM" config get zone1-fx-speed)" = 500 ] || fail "Maximum speed did not persist"
"$BM" send fxhost --mouse press,46,14 --mouse release,46,14
"$BM" wait fxhost --regex '100%' --timeout 5000 >/dev/null || fail "Logarithmic midpoint"
"$BM" send fxhost -k Right
"$BM" wait fxhost --match "113%" --timeout 5000
"$BM" wait fxhost --match '━━━━━━━━━━━━━━●' --timeout 5000 >/dev/null || fail "Step above the midpoint"
"$BM" send fxhost -k Left
"$BM" wait fxhost --match '━━━━━━━━━━━━━●─────────────  100%' --timeout 5000 >/dev/null || fail "Midpoint knob"
"$BM" send fxhost --mouse press,59,14 --mouse drag,33,14 --mouse release,33,14
"$BM" wait fxhost --regex '20%' --timeout 5000 >/dev/null || fail "Speed slider drag"
[ "$("$BM" config get zone1-fx-speed)" = 20 ] || fail "Speed drag did not persist"
"$BM" send fxhost --keys 'Left Right Right Right'
"$BM" wait fxhost --regex '29%' --timeout 5000 >/dev/null || fail "Speed keys"
"$BM" send fxhost -k Enter
[ "$("$BM" config get zone1-fx-speed)" = 29 ] || fail "Speed keys"
if "$BM" config get slide >/dev/null 2>&1; then fail "Ctrl-Space p changed slide"; fi

"$BM" send fxhost -k C-Space x
"$BM" wait fxhost --exit --timeout 8000
"$BM" purge all >/dev/null
"$BM" config set fx on
# The retired key can still exist in a pre-upgrade settings file.
printf 'fx-kill on\n' >>"$HOME/.config/backmux/config"
# Old settings must never delay entering or leaving a console.
"$BM" config set fx-speed fast >/dev/null || fail "set fx-speed fast failed"
"$BM" detach --name target_proc -- /bin/sh -c 'printf "%s_%s\n" TARGET READY; sleep 30' >/dev/null || fail "launch target_proc failed"
"$BM" wait target_proc --match 'TARGET_READY' --timeout 5000 >/dev/null || fail "target_proc not ready"

"$BM" detach --name outer --size 100 30 -- env PS1=OUTER_PROMPT /bin/sh >/dev/null || fail "launch outer shell failed"
"$BM" send outer --text "$BM shell --name nested /bin/sh" -k Enter >/dev/null || fail "start nested backmux shell failed"
"$BM" wait outer --regex 'Records|Info| WX | Weather ' --timeout 8000 >/dev/null || { "$BM" screenshot outer >&2; fail "nested backmux shell did not start"; }

"$BM" send outer --text "printf '%s_%s\n' ATTACH KEYOK" -k Enter >/dev/null || fail "send key during attach failed"
"$BM" wait outer --match 'ATTACH_KEYOK' --timeout 5000 >/dev/null || { "$BM" screenshot outer >&2; fail "key was dropped at attach"; }

seq="$("$BM" send outer --seq -k C-Space r)" || fail "open Record Manager failed"
"$BM" wait outer --since "$seq" --match 'Record Manager' --timeout 5000 >/dev/null || { "$BM" screenshot outer >&2; fail "Record Manager did not open"; }
"$BM" send outer '/' --text target_proc -k Enter >/dev/null || fail "filter target_proc failed"
"$BM" wait outer --match 'target_proc' --timeout 5000 >/dev/null || { "$BM" screenshot outer >&2; fail "target_proc not listed"; }
"$BM" send outer -k Enter >/dev/null || fail "attach target_proc failed"
"$BM" wait outer --match 'TARGET_READY' --timeout 5000 >/dev/null || { "$BM" screenshot outer >&2; fail "Record Manager attach onto single idle shell failed"; }

MARKER="$TEST_ROOT/outer_kept_marker"
seq=$("$BM" send outer --seq -k C-Space x) || fail "prefix + x detach failed"
"$BM" wait outer --since "$seq" --match OUTER_PROMPT --timeout 5000 || fail "outer prompt did not return"
"$BM" send outer --text "touch '$MARKER'; printf '%s_%s\n' OUTER KEPT" -k Enter >/dev/null || fail "send outer-shell command after detach failed"
"$BM" wait outer --match 'OUTER_KEPT' --timeout 8000 >/dev/null || { "$BM" screenshot outer >&2; fail "outer shell did not receive stdin typed after detach"; }
[ -f "$MARKER" ] || fail "marker file was not created by stdin typed after detach"

# Ctrl-Space x keeps both processes running. Check the original shell before cleanup.
"$BM" send nested --text "printf '%s_%s\n' NESTED KEPT" -k Enter || fail "Detached shell unavailable"
"$BM" wait nested --match NESTED_KEPT --timeout 5000 || fail "Detached shell lost its input"
"$BM" end nested target_proc >/dev/null || fail "Failed to end detached processes"
"$BM" send outer --text 'exit' -k Enter >/dev/null || fail "exit outer failed"
"$BM" wait outer --exit --timeout 8000 >/dev/null || fail "outer did not exit"

# BM-18: Escape coalesced with text or SGR mouse in one PTY read closes the speed control.
"$BM" detach --name esc_repro --size 100 28 -- "$BM" shell /bin/sh
"$BM" wait esc_repro --regex 'Records|Info| WX | Weather ' --timeout 8000 || fail "esc_repro did not start"
"$BM" send esc_repro -k C-Space p || fail "open Speed for BM-18 text failed"
"$BM" wait esc_repro --match 'Animation speed' --timeout 5000 || fail "Speed modal did not open for BM-18 text"
seq=$("$BM" send esc_repro --seq -k Escape --text "printf '%s_%s' ESC TEXT") || fail "coalesced Escape+text failed"
"$BM" send esc_repro -k Enter >/dev/null || fail "Enter after Escape+text failed"
"$BM" wait esc_repro --since "$seq" --match 'ESC_TEXT' --timeout 5000 || { "$BM" screenshot esc_repro >&2; fail "Escape+text swallowed text or left modal open"; }
if "$BM" screenshot esc_repro | grep -q 'Animation speed'; then fail "Speed modal stayed open after Escape+text"; fi
"$BM" send esc_repro -k C-Space p || fail "open Speed for BM-18 mouse failed"
"$BM" wait esc_repro --match 'Animation speed' --timeout 5000 || fail "Speed modal did not open for BM-18 mouse"
"$BM" send esc_repro -k Escape --mouse click,10,10 || fail "coalesced Escape+mouse failed"
"$BM" send esc_repro --text "printf '%s_%s' ESC MOUSE" -k Enter >/dev/null || fail "probe after Escape+mouse failed"
"$BM" wait esc_repro --match 'ESC_MOUSE' --timeout 5000 || { "$BM" screenshot esc_repro >&2; fail "Escape+mouse did not return input to shell"; }
if "$BM" screenshot esc_repro | grep -q 'Animation speed'; then fail "Speed modal stayed open after Escape+mouse"; fi
"$BM" send esc_repro --text 'exit' -k Enter >/dev/null || fail "exit esc_repro inner shell failed"
# dev exits when the last shell exits, without a second detach command.
"$BM" wait esc_repro --exit --timeout 8000 || fail "esc_repro did not exit"

if "$BM" ps -q | grep -q .; then
  "$BM" ps >&2
  fail "leaked running processes remain before purge"
fi

echo "test_console_motion: PASS"
