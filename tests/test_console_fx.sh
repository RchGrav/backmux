#!/usr/bin/env bash
# Exercise console visual effects and pane animation speed:
# - config validation & defaults (fx, fx-speed 20..500, fx-attach/detach/tui/weather)
# - Ctrl-Space p opens the speed slider
# - prefix + e Effects menu (single-key persistence, never touching slide, Screen effect gated by fx)
# - full-screen ripple + resize + formatted output (printf, never matching command echo)
# - separate altscreen enter (burn) and leave (melt) transitions
# - user-requested Ctrl-Space k on a second pane
# - Record Manager attach beside the idle shell without terminating it
# - detach crt-off exit animation preserving unread stdin typed for the outer shell (TCSADRAIN)
# - zero leaked processes checked BEFORE purge all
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
export SHELL=/bin/sh

cleanup() {
  "$BM" purge all >/dev/null 2>&1 || true
  rm -rf "$TEST_ROOT"
}
trap cleanup EXIT

fail() {
  echo "test_console_fx: FAIL: $*" >&2
  exit 1
}

# 1. Config defaults and validation.
if "$BM" config set fx maybe >/dev/null 2>&1; then fail "fx accepted invalid value"; fi
if "$BM" config set fx-speed 2x >/dev/null 2>&1; then fail "fx-speed accepted invalid value"; fi
if "$BM" config set fx-attach crt-on >/dev/null 2>&1; then fail "fx-attach accepted invalid value"; fi
if "$BM" config set fx-detach crt-off >/dev/null 2>&1; then fail "fx-detach accepted invalid value"; fi
if "$BM" config set fx-kill vortex >/dev/null 2>&1; then fail "fx-kill accepted invalid value"; fi
if "$BM" config set zone1-fx-kill on >/dev/null 2>&1; then fail "removed zone fx-kill still accepted"; fi
if "$BM" config set fx-kill on >/dev/null 2>&1; then fail "removed fx-kill still accepted"; fi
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
"$BM" send fxhost -k C-Space p --mouse click,75,19
"$BM" wait fxhost --regex 'Animation speed +500%' --timeout 5000 >/dev/null || fail "Click during menu opening"
"$BM" send fxhost --mouse click,62,19
"$BM" wait fxhost --match '100% ━━━━━━━━━━━━━●─────────────' --timeout 5000 >/dev/null || fail "Missing speed slider"
"$BM" send fxhost --mouse click,75,19 -k Right
"$BM" wait fxhost --match '500% ━━━━━━━━━━━━━━━━━━━━━━━━━━●' --timeout 5000 >/dev/null || fail "Maximum speed"
[ "$("$BM" config get zone1-fx-speed)" = 500 ] || fail "Maximum speed did not persist"
"$BM" send fxhost --mouse press,62,19 --mouse release,62,19
"$BM" wait fxhost --regex 'Animation speed +100%' --timeout 5000 >/dev/null || fail "Logarithmic midpoint"
"$BM" send fxhost -k Right
"$BM" wait fxhost --match '113% ━━━━━━━━━━━━━━●' --timeout 5000 >/dev/null || fail "Step above the midpoint"
"$BM" send fxhost -k Left
"$BM" wait fxhost --match '100% ━━━━━━━━━━━━━●─────────────' --timeout 5000 >/dev/null || fail "Midpoint knob"
"$BM" send fxhost --mouse press,75,19 --mouse drag,49,19 --mouse release,49,19
"$BM" wait fxhost --regex 'Animation speed +20%' --timeout 5000 >/dev/null || fail "Speed slider drag"
[ "$("$BM" config get zone1-fx-speed)" = 20 ] || fail "Speed drag did not persist"
"$BM" send fxhost --keys 'Left Right Right Right'
"$BM" wait fxhost --regex 'Animation speed +29%' --timeout 5000 >/dev/null || fail "Speed keys"
"$BM" send fxhost -k Enter
[ "$("$BM" config get zone1-fx-speed)" = 29 ] || fail "Speed keys"
if "$BM" config get slide >/dev/null 2>&1; then fail "Ctrl-Space p changed slide"; fi

# 3. Effects menu (prefix + e): Screen effect gated by Special effects Off -> On.
seq="$("$BM" send fxhost --seq -k C-Space e)" || fail "prefix + e failed"
"$BM" wait fxhost --since "$seq" --match 'Special effects' --timeout 5000 >/dev/null || { "$BM" screenshot fxhost >&2; fail "Effects menu did not open"; }
"$BM" screenshot fxhost | grep -q 'Special effects[[:space:]]*Off' || { "$BM" screenshot fxhost >&2; fail "Special effects should default Off"; }

if "$BM" screenshot fxhost | grep -q 'Kill effect'; then fail "obsolete Kill effect row"; fi
"$BM" wait fxhost --match 'aurora' --timeout 5000 >/dev/null || fail "missing aurora preview"
seq="$("$BM" send fxhost --seq --keys "Up Right")"
"$BM" wait fxhost --since "$seq" --regex 'Animation speed +33%' --timeout 5000 >/dev/null || fail "speed menu"
[ "$("$BM" config get zone1-fx-speed)" = 33 ] || fail "speed menu did not save the change"
"$BM" send fxhost --keys "Left Down"
# Attempting to enable ripple while Special effects is Off must keep Screen effect off.
"$BM" send fxhost --keys "Down Down Down Down Down Space" >/dev/null || fail "attempt ripple while Off failed"
if "$BM" screenshot fxhost | grep -q 'Screen effect[[:space:]]*ripple'; then
  fail "ripple activated while Special effects was Off"
fi

# Toggle Special effects On, then enable ripple across the screen.
seq="$("$BM" send fxhost --seq --keys "Up Up Up Up Up Enter")" || fail "toggle Special effects On failed"
"$BM" wait fxhost --since "$seq" --regex 'Special effects[[:space:]]+On' --timeout 5000 >/dev/null || { "$BM" screenshot fxhost >&2; fail "Special effects did not toggle On"; }
"$BM" wait fxhost --match '(clock)' --timeout 3000 >/dev/null || fail "Missing local clock"
[ "$("$BM" config get zone1-fx)" = "on" ] || fail "fx not persisted as on"
if "$BM" config get slide >/dev/null 2>&1; then fail "prefix + e unexpectedly wrote slide"; fi

seq="$("$BM" send fxhost --seq --keys "Down Down Down Down Down Space")" || fail "enable ripple failed"
"$BM" wait fxhost --since "$seq" --regex 'Screen effect[[:space:]]+ripple' --timeout 5000 >/dev/null || { "$BM" screenshot fxhost >&2; fail "Screen effect did not switch to ripple"; }
for effect in storm fog breeze snow sand sun flock Off ripple; do
  seq="$("$BM" send fxhost --seq -k Right)"
  "$BM" wait fxhost --since "$seq" --regex "Screen effect[[:space:]]+$effect" --timeout 5000 >/dev/null ||
    fail "Screen effect did not switch to $effect"
done
"$BM" send fxhost --keys 'Left Down'
for effect in ripple storm fog breeze snow sand sun flock Off; do
  seq=$("$BM" send fxhost --seq -k Right)
  "$BM" wait fxhost --since "$seq" --regex "Active pane +$effect" --timeout 5000 >/dev/null ||
    fail "Active pane did not switch to $effect"
done
seq=$("$BM" send fxhost --seq --keys 'Left f')
"$BM" wait fxhost --since "$seq" --regex 'Screen effect +flock' --timeout 5000 >/dev/null || fail "Expand Flock"
"$BM" screenshot fxhost | grep -Eq 'Active pane +Off' || fail "Duplicate local Flock"
# The same effect can move between scopes without drawing two copies.
"$BM" send fxhost --keys 'Down Left'
"$BM" wait fxhost --regex 'Active pane +sun' --timeout 5000 || fail "Duplicate pane Flock"
"$BM" send fxhost --keys 'Right f'
"$BM" wait fxhost --regex 'Active pane +flock' --timeout 5000 || fail "Move Flock to one pane"
"$BM" screenshot fxhost | grep -Eq 'Screen effect +Off' || fail "Screen Flock still running"
"$BM" send fxhost --keys 'Up Left'
"$BM" wait fxhost --regex 'Screen effect +flock' --timeout 5000 || fail "Restore shared Flock"
"$BM" screenshot fxhost | grep -Eq 'Active pane +Off' || fail "Local Flock still running"
seq=$("$BM" send fxhost --seq --keys 'Right Right Down Down')
"$BM" wait fxhost --since "$seq" --regex 'Screen effect +ripple' --timeout 5000 >/dev/null || fail "Return to ripple"
for opt in report:Weather drizzle:Drizzle light:Light moderate:Moderate heavy:Heavy torrent:Torrential bands:Varying; do
  seq=$("$BM" send fxhost --seq -k Right)
  "$BM" wait fxhost --since "$seq" --regex "Storm intensity +${opt#*:}" --timeout 5000 >/dev/null ||
    fail "Storm intensity did not switch to $opt"
  test "$("$BM" config get zone1-fx-rain)" = "${opt%:*}"
done
"$BM" send fxhost --keys 'r Left'
"$BM" wait fxhost --match 'Torrential   Left/Right change' --timeout 5000 || fail "Storm control strip"
"$BM" send fxhost --keys 'Right Escape'
"$BM" wait fxhost --match 'Varying (automatic)' --timeout 5000 || fail "Return from Storm controls"
seq="$("$BM" send fxhost --seq --keys "Down Right")"
"$BM" wait fxhost --since "$seq" --regex 'Water flow[[:space:]]+Per pane' --timeout 5000 >/dev/null || fail "Water flow Per pane"
[ "$("$BM" config get zone1-fx-flow)" = "pane" ] || fail "zone1-fx-flow pane not saved"
seq="$("$BM" send fxhost --seq -k Right)"
"$BM" wait fxhost --since "$seq" --regex 'Water flow[[:space:]]+Through text' --timeout 5000 >/dev/null || fail "Water flow Through text"
[ "$("$BM" config get zone1-fx-flow)" = "porous" ] || fail "zone1-fx-flow porous not saved"
seq="$("$BM" send fxhost --seq -k Right)"
"$BM" wait fxhost --since "$seq" --regex 'Water flow[[:space:]]+Across panes' --timeout 5000 >/dev/null || fail "Water flow Across panes"
[ "$("$BM" config get zone1-fx-flow)" = "zone" ] || fail "zone1-fx-flow zone not saved"

seq="$("$BM" send fxhost --seq --keys "Down Right")"
"$BM" wait fxhost --since "$seq" --regex 'Drain[[:space:]]+Auto-level' --timeout 5000 >/dev/null || fail "Drain Auto-level"
[ "$("$BM" config get zone1-fx-drain)" = "overflow" ] || fail "zone1-fx-drain overflow not saved"
seq="$("$BM" send fxhost --seq -k Right)"
"$BM" wait fxhost --since "$seq" --regex 'Drain[[:space:]]+Open' --timeout 5000 >/dev/null || fail "Drain Open"
[ "$("$BM" config get zone1-fx-drain)" = "open" ] || fail "zone1-fx-drain open not saved"
seq="$("$BM" send fxhost --seq -k Right)"
"$BM" wait fxhost --since "$seq" --regex 'Drain[[:space:]]+Soil' --timeout 5000 >/dev/null || fail "Drain Soil"
[ "$("$BM" config get zone1-fx-drain)" = "soil" ] || fail "zone1-fx-drain soil not saved"
seq="$("$BM" send fxhost --seq -k Right)"
"$BM" wait fxhost --since "$seq" --regex 'Drain[[:space:]]+Manual' --timeout 5000 >/dev/null || fail "Drain Manual"
[ "$("$BM" config get zone1-fx-drain)" = "manual" ] || fail "zone1-fx-drain manual not saved"

seq="$("$BM" send fxhost --seq --keys "Down Space")"
"$BM" wait fxhost --since "$seq" --regex 'Inhabitants[[:space:]]+Off' --timeout 5000 >/dev/null || fail "Inhabitants Off"
[ "$("$BM" config get zone1-fx-life)" = "off" ] || fail "zone1-fx-life off not saved"
seq="$("$BM" send fxhost --seq -k Space)"
"$BM" wait fxhost --since "$seq" --regex 'Inhabitants[[:space:]]+On' --timeout 5000 >/dev/null || fail "Inhabitants On"
[ "$("$BM" config get zone1-fx-life)" = "on" ] || fail "zone1-fx-life on not saved"

seq="$("$BM" send fxhost --seq --keys "Down Left")"
"$BM" wait fxhost --since "$seq" --match disintegrate --timeout 5000 >/dev/null || fail "missing disintegrate preview"
# At 29%, Aurora runs for about four seconds. A second preview can
# start immediately from the same row. Escape returns to the menu.
seq=$("$BM" send fxhost --keys "Right Enter" --seq)
"$BM" wait fxhost --since "$seq" --regex 'Records|Info| WX | Weather ' --timeout 2000 >/dev/null || fail "Preview did not hide the menu"
if "$BM" screenshot fxhost | grep -q "Special effects"; then fail "Menu covered the preview"; fi
"$BM" wait fxhost --regex 'Screen effect +ripple' --timeout 6500 >/dev/null || fail "Preview lost ripple or the menu"
seq=$("$BM" send fxhost --keys "Left Enter" --seq)
"$BM" wait fxhost --since "$seq" --regex 'Records|Info| WX | Weather ' --timeout 2000 >/dev/null || fail "Second preview did not start"
"$BM" send fxhost -k Escape
"$BM" wait fxhost --match disintegrate --timeout 3000 >/dev/null || fail "Lost preview selection"
"$BM" screenshot fxhost | grep -Eq 'Screen effect +ripple' || fail "Interrupted preview lost ripple"
"$BM" send fxhost --keys "Down Right Right Right Right Right Right Right Right Right Right"
"$BM" wait fxhost --regex 'Animation speed +100%' --timeout 3000 >/dev/null || fail "Restore speed"


"$BM" send fxhost -k Escape >/dev/null || fail "Esc close failed"
"$BM" send fxhost --text "printf '%s_%s\n' FMT RIPPLE1" -k Enter >/dev/null || fail "send printf under ripple failed"
"$BM" wait fxhost --match 'FMT_RIPPLE1' --timeout 5000 >/dev/null || { "$BM" screenshot fxhost >&2; fail "printf output under ripple failed"; }

"$BM" resize fxhost 90 26 >/dev/null || fail "resize during ripple failed"
"$BM" send fxhost --text "printf '%s_%s\n' FMT RESIZE2" -k Enter >/dev/null || fail "send printf after resize failed"
"$BM" wait fxhost --match 'FMT_RESIZE2' --timeout 5000 >/dev/null || { "$BM" screenshot fxhost >&2; fail "printf output after resize failed"; }

# 4. Separate alt-screen enter (burn) and leave (melt) transitions.
"$BM" send fxhost --text "printf '\033[?1049h%s_%s\n' ALT SCREENON" -k Enter >/dev/null || fail "enter altscreen failed"
"$BM" wait fxhost --match 'ALT_SCREENON' --timeout 5000 >/dev/null || { "$BM" screenshot fxhost >&2; fail "altscreen enter (burn) did not render"; }

"$BM" send fxhost --text "printf '\033[?1049l%s_%s\n' FMT MELTDONE" -k Enter >/dev/null || fail "leave altscreen failed"
"$BM" wait fxhost --match 'FMT_MELTDONE' --timeout 5000 >/dev/null || { "$BM" screenshot fxhost >&2; fail "altscreen leave (melt) did not render"; }

# Ctrl-Space k closes an idle shell without displaying an exit notice.
before=$("$BM" ps -q | sort)
seq="$("$BM" send fxhost --seq -k C-Space -k Enter)" || fail "open second pane failed"
"$BM" wait fxhost --since "$seq" --match '1D' --timeout 8000 >/dev/null || { "$BM" screenshot fxhost >&2; fail "second pane did not open"; }

second=$(comm -13 <(printf '%s\n' "$before") <("$BM" ps -q | sort))
[ -n "$second" ] && [[ "$second" != *$'\n'* ]] || fail "expected one new process for the second pane"
"$BM" wait "$second" --regex '[$#%>]' --timeout 5000 >/dev/null || { "$BM" screenshot fxhost >&2; fail "second shell prompt did not appear"; }
"$BM" send fxhost -k C-Space k >/dev/null || fail "Ctrl-Space k failed"
"$BM" wait "$second" --exit --timeout 8000 >/dev/null || { "$BM" screenshot fxhost >&2; fail "the second shell did not exit"; }

"$BM" send fxhost --text 'exit' -k Enter >/dev/null || fail "exit fxhost inner shell failed"
"$BM" wait fxhost --regex 'No.terminals.are.attached.here|Ctrl-Space.Enter:.shell' --timeout 8000 >/dev/null || { "$BM" screenshot fxhost >&2; fail "fxhost did not show empty workspace"; }

# Closing the last shell leaves the resident console in raw mode. A new
# program must receive CR LF unchanged, even with effects enabled.
seq=$("$BM" send fxhost --seq -k C-Space -k Enter)
"$BM" wait fxhost --since "$seq" --regex '[$#%>]' --timeout 5000 || fail "new shell after last close"
"$BM" send fxhost --text "stty raw -echo; printf '%s_%s' RAW READY; dd bs=1 count=2 2>/dev/null | od -An -tx1; stty sane" -k Enter
"$BM" wait fxhost --match RAW_READY --timeout 5000 || fail "raw input probe"
"$BM" send fxhost --text $'\r\n'
"$BM" wait fxhost --match '0d 0a' --timeout 5000 || { "$BM" screenshot fxhost >&2; fail "console changed CR LF"; }
"$BM" send fxhost --text exit -k Enter
"$BM" wait fxhost --regex 'No.terminals.are.attached.here|Ctrl-Space.Enter:.shell' --timeout 8000 || fail "raw probe shell exit"
"$BM" send fxhost -k C-Space x >/dev/null || fail "exit fxhost failed"
"$BM" wait fxhost --exit --timeout 8000 >/dev/null || fail "fxhost did not exit cleanly"

# 5. Click opposite ends of the seven-column outlet. The two maps
# immediately before it stay in place while the label disappears.
"$BM" config set zone1-fx-attach off >/dev/null
"$BM" detach --name drainhost --size 120 30 -- "$BM" shell /bin/sh
"$BM" wait drainhost --match '≡' --timeout 8000
"$BM" send drainhost -k C-Space e
"$BM" wait drainhost --match 'Special effects' --timeout 5000
"$BM" send drainhost --keys 'Down Down Down Down Down Right Right'
"$BM" wait drainhost --regex 'Screen effect +storm' --timeout 5000
"$BM" send drainhost -k Escape
"$BM" wait drainhost --match DRAIN --timeout 10000 || fail "Missing drain"
bar=$("$BM" screenshot drainhost --ruler | tail -1)
buttons=${bar#*|}
before=${buttons%% DRAIN *}
left=${#before}
maps=${before: -6}
seq=$("$BM" send drainhost --seq --mouse "click,$left,29")
"$BM" wait drainhost --since "$seq" --regex "$maps"'.[^D]' --timeout 4000 ||
  { "$BM" screenshot drainhost --ruler >&2; fail "Drain did not open"; }
if "$BM" screenshot drainhost | grep -q DRAIN; then fail "Drain stayed closed"; fi
seq=$("$BM" send drainhost --seq --mouse "click,$((left + 6)),29")
"$BM" wait drainhost --since "$seq" --match DRAIN --timeout 4000 || fail "Drain did not close"
# Hold the closed button by its third letter and drag it 40 columns. It
# moves without opening, and the zone remembers the place.
"$BM" send drainhost --mouse "press,$((left + 3)),29"
"$BM" wait drainhost --match '<DRAIN>' --timeout 4000 || fail "A held drain shows no handles"
"$BM" send drainhost --mouse "drag,$((left + 43)),29" --mouse "release,$((left + 43)),29"
"$BM" wait drainhost --match ' DRAIN ' --timeout 4000 || fail "Dragging opened the drain"
bar=$("$BM" screenshot drainhost --ruler | tail -1)
buttons=${bar#*|}
before=${buttons%% DRAIN *}
[ "${#before}" = "$((left + 40))" ] || fail "Drain is at ${#before}, not $((left + 40))"
case $before in *"$maps"*) ;; *) fail "Dragging the drain moved other buttons" ;; esac
[ "$("$BM" config get zone1-fx-drain-at)" = "$((left + 40))" ] || fail "The drain's place was not saved"
# Switch Water flow to Per pane across split panes and confirm DRAIN remains operational.
before_split=$("$BM" ps -q | sort)
seq=$("$BM" send drainhost --seq -k C-Space -k Enter)
"$BM" wait drainhost --since "$seq" --match '1D' --timeout 8000 || fail "Split pane for per-pane storm did not open"
split_pane=$(comm -13 <(printf '%s\n' "$before_split") <("$BM" ps -q | sort))
"$BM" send drainhost -k C-Space e
"$BM" wait drainhost --match 'Special effects' --timeout 5000
"$BM" send drainhost --keys 'Down Down Down Down Down Down Down Down Right'
"$BM" wait drainhost --regex 'Water flow +Per pane' --timeout 5000 || fail "Per pane mode did not activate"
"$BM" send drainhost -k Escape
"$BM" wait drainhost --match DRAIN --timeout 10000 || fail "Missing drain in Per pane mode"
# A mouse press starts a possible selection. It must not hide the rain.
# The bar maps only use the first four Braille bits in this layout.
rain='⡀|⢀|⠠|⡄|⢠|⡇|⢸'
"$BM" wait drainhost --regex "$rain" --timeout 5000 || fail "No rain before selection"
"$BM" send drainhost --mouse press,10,12 --mouse drag,25,12
seq=$("$BM" send drainhost --seq --mouse drag,28,12)
"$BM" wait drainhost --since "$seq" --regex "$rain" --timeout 5000 || fail "Selection hid the rain"
"$BM" send drainhost --mouse release,28,12
"$BM" wait drainhost --match 'Copied' --timeout 5000 || fail "Selection did not copy"

# Manual sun must remain selected when focus changes across the split.
"$BM" send drainhost -k C-Space e
"$BM" wait drainhost --match 'Special effects' --timeout 5000
"$BM" send drainhost --keys 'Down Down Down Down Down Right Right Right Right Right'
"$BM" wait drainhost --regex 'Screen effect +sun' --timeout 5000 || fail "Sun did not start"
# Add a separate effect to the left pane. Keep the screen selection.
"$BM" send drainhost --keys 'Down Right Right Right'
"$BM" wait drainhost --regex 'Active pane +fog' --timeout 5000 || fail "Pane fog did not start"
"$BM" send drainhost -k Escape
"$BM" send drainhost --mouse click,90,12
seq=$("$BM" send drainhost --seq -k C-Space e)
"$BM" wait drainhost --since "$seq" --regex 'Screen effect +sun' --timeout 5000 || fail "Focus changed the effect"
"$BM" wait drainhost --regex 'Active pane +Off' --timeout 3000 || fail "Fog followed focus"
"$BM" send drainhost -k Escape
# Zoom hides the left pane without discarding its local fog.
seq=$("$BM" send drainhost --seq -k C-Space z)
"$BM" wait drainhost --since "$seq" --match ZOOM --timeout 5000
seq=$("$BM" send drainhost --seq -k C-Space z)
"$BM" wait drainhost --since "$seq" --match 1D --timeout 5000
"$BM" send drainhost --mouse click,10,12
seq=$("$BM" send drainhost --seq -k C-Space e)
"$BM" wait drainhost --since "$seq" --regex 'Active pane +fog' --timeout 5000 || fail "Zoom discarded pane fog"
"$BM" send drainhost -k Escape
if [ -n "$split_pane" ]; then
  "$BM" end "$split_pane" >/dev/null || fail "end split_pane failed"
fi
"$BM" send drainhost --text exit -k Enter
"$BM" wait drainhost --regex 'No.terminals.are.attached.here|Ctrl-Space.Enter:.shell' --timeout 8000 >/dev/null || { "$BM" screenshot drainhost >&2; fail "drainhost did not show empty workspace"; }
"$BM" send drainhost -k C-Space x
"$BM" wait drainhost --exit --timeout 8000 >/dev/null

# 6. Attach key passthrough, Record Manager placement, and
#    detach crt-off preserving unread stdin typed DURING the exit animation.
"$BM" config set fx-speed fast >/dev/null || fail "set fx-speed fast failed"
"$BM" detach --name target_proc -- /bin/sh -c 'printf "%s_%s\n" TARGET READY; sleep 30' >/dev/null || fail "launch target_proc failed"
"$BM" wait target_proc --match 'TARGET_READY' --timeout 5000 >/dev/null || fail "target_proc not ready"

"$BM" detach --name outer --size 100 30 -- /bin/sh >/dev/null || fail "launch outer shell failed"
"$BM" send outer --text "$BM shell --name nested /bin/sh" -k Enter >/dev/null || fail "start nested backmux shell failed"
"$BM" wait outer --regex 'Records|Info| WX | Weather ' --timeout 8000 >/dev/null || { "$BM" screenshot outer >&2; fail "nested backmux shell did not start"; }

"$BM" send outer --text "printf '%s_%s\n' ATTACH KEYOK" -k Enter >/dev/null || fail "send key during attach failed"
"$BM" wait outer --match 'ATTACH_KEYOK' --timeout 5000 >/dev/null || { "$BM" screenshot outer >&2; fail "key was dropped during attach effect"; }

seq="$("$BM" send outer --seq -k C-Space r)" || fail "open Record Manager failed"
"$BM" wait outer --since "$seq" --match 'Record Manager' --timeout 5000 >/dev/null || { "$BM" screenshot outer >&2; fail "Record Manager did not open"; }
"$BM" send outer '/' --text target_proc -k Enter >/dev/null || fail "filter target_proc failed"
"$BM" wait outer --match 'target_proc' --timeout 5000 >/dev/null || { "$BM" screenshot outer >&2; fail "target_proc not listed"; }
"$BM" send outer -k Enter >/dev/null || fail "attach target_proc failed"
"$BM" wait outer --match 'TARGET_READY' --timeout 5000 >/dev/null || { "$BM" screenshot outer >&2; fail "Record Manager attach onto single idle shell failed"; }

# Detach via prefix + x (starts the crt-off animation); once crt-off is
# running, type a marker command for the outer shell DURING the animation and
# verify TCSADRAIN preserves it for the outer shell.
MARKER="$TEST_ROOT/outer_kept_marker"
"$BM" send outer -k C-Space x >/dev/null || fail "prefix + x detach failed"
sleep 0.1
"$BM" send outer --text "touch '$MARKER'; printf '%s_%s\n' OUTER KEPT" -k Enter >/dev/null || fail "send outer-shell command during crt-off failed"
"$BM" wait outer --match 'OUTER_KEPT' --timeout 8000 >/dev/null || { "$BM" screenshot outer >&2; fail "outer shell did not receive stdin typed during crt-off"; }
[ -f "$MARKER" ] || fail "marker file was not created by stdin typed during crt-off"

# Ctrl-Space x keeps both processes running. Check the original shell before cleanup.
"$BM" send nested --text "printf '%s_%s\n' NESTED KEPT" -k Enter || fail "Detached shell unavailable"
"$BM" wait nested --match NESTED_KEPT --timeout 5000 || fail "Detached shell lost its input"
"$BM" end nested target_proc >/dev/null || fail "Failed to end detached processes"
"$BM" send outer --text 'exit' -k Enter >/dev/null || fail "exit outer failed"
"$BM" wait outer --exit --timeout 8000 >/dev/null || fail "outer did not exit"

# A raw caller expects exactly CR LF, even if input arrives during CRT-off.
"$BM" detach --name rawouter --size 100 30 -- /bin/sh -c '
    stty raw -echo
    "$1" shell --name rawinner /bin/sh
    dd bs=1 count=2 2>/dev/null | od -An -tx1
    stty sane
' sh "$BM"
"$BM" wait rawouter --match 'Records' --timeout 8000 || fail "raw caller did not start"
seq=$("$BM" send rawouter --seq -k C-Space x)
"$BM" wait rawouter --since "$seq" --regex "." --timeout 3000 || fail "CRT-off did not start"
"$BM" send rawouter --text $'\r\n'
"$BM" wait rawouter --match '0d 0a' --timeout 8000 || { "$BM" screenshot rawouter >&2; fail "detach translated raw caller input"; }
"$BM" wait rawouter --exit --timeout 5000 || fail "raw caller did not exit"
"$BM" end rawinner || fail "raw inner shell did not detach"

# BM-18: Escape coalesced with text or SGR mouse in one PTY read closes the FX modal.
"$BM" detach --name esc_repro --size 100 28 -- "$BM" shell /bin/sh
"$BM" wait esc_repro --regex 'Records|Info| WX | Weather ' --timeout 8000 || fail "esc_repro did not start"
"$BM" send esc_repro -k C-Space e || fail "open Effects for BM-18 text failed"
"$BM" wait esc_repro --match 'Special effects' --timeout 5000 || fail "Effects modal did not open for BM-18 text"
seq=$("$BM" send esc_repro --seq -k Escape --text "printf '%s_%s' ESC TEXT") || fail "coalesced Escape+text failed"
"$BM" send esc_repro -k Enter >/dev/null || fail "Enter after Escape+text failed"
"$BM" wait esc_repro --since "$seq" --match 'ESC_TEXT' --timeout 5000 || { "$BM" screenshot esc_repro >&2; fail "Escape+text swallowed text or left modal open"; }
if "$BM" screenshot esc_repro | grep -q 'Special effects'; then fail "Effects modal stayed open after Escape+text"; fi
"$BM" send esc_repro -k C-Space e || fail "open Effects for BM-18 mouse failed"
"$BM" wait esc_repro --match 'Special effects' --timeout 5000 || fail "Effects modal did not open for BM-18 mouse"
"$BM" send esc_repro -k Escape --mouse click,10,10 || fail "coalesced Escape+mouse failed"
"$BM" send esc_repro --text "printf '%s_%s' ESC MOUSE" -k Enter >/dev/null || fail "probe after Escape+mouse failed"
"$BM" wait esc_repro --match 'ESC_MOUSE' --timeout 5000 || { "$BM" screenshot esc_repro >&2; fail "Escape+mouse did not return input to shell"; }
if "$BM" screenshot esc_repro | grep -q 'Special effects'; then fail "Effects modal stayed open after Escape+mouse"; fi
"$BM" send esc_repro --text 'exit' -k Enter >/dev/null || fail "exit esc_repro inner shell failed"
"$BM" wait esc_repro --regex 'No.terminals.are.attached.here|Ctrl-Space.Enter:.shell' --timeout 8000 >/dev/null || { "$BM" screenshot esc_repro >&2; fail "esc_repro did not show empty workspace"; }
"$BM" send esc_repro -k C-Space x >/dev/null || fail "exit esc_repro failed"
"$BM" wait esc_repro --exit --timeout 8000 || fail "esc_repro did not exit"

if "$BM" ps -q | grep -q .; then
  "$BM" ps >&2
  fail "leaked running processes remain before purge"
fi

echo "test_console_fx: PASS"
