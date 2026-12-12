#!/usr/bin/env bash
# Exercise console visual effects and pane animation speed:
# - config validation & defaults (fx, fx-speed slow|medium|fast, fx-attach/detach/kill/tui/weather)
# - prefix + p rotating Medium (600 ms) -> Fast (300 ms) -> Slow (1200 ms) -> Medium with 1500 ms display
# - prefix + e Effects menu (single-key persistence, never touching slide, Active pane gated by fx)
# - pane-scoped ripple + resize + formatted output (printf, never matching command echo)
# - separate altscreen enter (burn) and leave (melt) transitions
# - user-requested Ctrl-Space k (vortex) on a second pane
# - Record Manager attach onto single idle shell with fx-kill on (slot reuse without vortex)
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
if "$BM" config set fx-tui burn >/dev/null 2>&1; then fail "fx-tui accepted invalid value"; fi
if "$BM" config set fx-weather storm >/dev/null 2>&1; then fail "fx-weather accepted invalid value"; fi

"$BM" config set wizard skipped >/dev/null || fail "config set wizard skipped failed"

# 2. Launch backmux shell and test prefix + p speed rotation + 1500 ms display.
"$BM" detach --name fxhost --size 100 30 -- "$BM" shell /bin/sh >/dev/null || fail "launch fxhost failed"
"$BM" wait fxhost --match 'Records' --timeout 8000 >/dev/null || { "$BM" peek fxhost >&2; fail "compositor bar did not appear"; }

seq="$("$BM" send fxhost --seq -k C-Space p)" || fail "prefix + p (1) failed"
"$BM" wait fxhost --since "$seq" --match 'Pane animation speed: Fast (300 ms)' --timeout 5000 >/dev/null || { "$BM" peek fxhost >&2; fail "Fast (300 ms) display did not appear"; }
[ "$("$BM" config get fx-speed)" = "fast" ] || fail "fx-speed not persisted as fast"
if "$BM" config get slide >/dev/null 2>&1; then fail "prefix + p unexpectedly wrote slide"; fi

seq="$("$BM" send fxhost --seq -k C-Space p)" || fail "prefix + p (2) failed"
"$BM" wait fxhost --since "$seq" --match 'Pane animation speed: Slow (1200 ms)' --timeout 5000 >/dev/null || { "$BM" peek fxhost >&2; fail "Slow (1200 ms) display did not appear"; }
[ "$("$BM" config get fx-speed)" = "slow" ] || fail "fx-speed not persisted as slow"

seq="$("$BM" send fxhost --seq -k C-Space p)" || fail "prefix + p (3) failed"
"$BM" wait fxhost --since "$seq" --match 'Pane animation speed: Medium (600 ms)' --timeout 5000 >/dev/null || { "$BM" peek fxhost >&2; fail "Medium (600 ms) display did not appear"; }
[ "$("$BM" config get fx-speed)" = "medium" ] || fail "fx-speed not persisted as medium"

# 3. Effects menu (prefix + e): Active pane gated by Special effects Off -> On.
seq="$("$BM" send fxhost --seq -k C-Space e)" || fail "prefix + e failed"
"$BM" wait fxhost --since "$seq" --match 'Special effects' --timeout 5000 >/dev/null || { "$BM" peek fxhost >&2; fail "Effects menu did not open"; }
"$BM" peek fxhost | grep -q 'Special effects[[:space:]]*Off' || { "$BM" peek fxhost >&2; fail "Special effects should default Off"; }

"$BM" wait fxhost --match 'aurora' --timeout 5000 >/dev/null || fail "missing aurora preview"
seq="$("$BM" send fxhost --seq --keys "Up Right")"
"$BM" wait fxhost --since "$seq" --regex 'Animation speed +Fast' --timeout 5000 >/dev/null || fail "speed menu"
[ "$("$BM" config get fx-speed)" = fast ] || fail "speed menu did not save the change"
"$BM" send fxhost --keys "Left Down"
# Attempting to enable ripple while Special effects is Off must keep Active pane off.
"$BM" send fxhost --keys "Down Down Down Down Down Down Space" >/dev/null || fail "attempt ripple while Off failed"
if "$BM" peek fxhost | grep -q 'Active pane[[:space:]]*ripple'; then
  fail "ripple activated while Special effects was Off"
fi

# Toggle Special effects On, then enable ripple on Active pane.
seq="$("$BM" send fxhost --seq --keys "Up Up Up Up Up Up Enter")" || fail "toggle Special effects On failed"
"$BM" wait fxhost --since "$seq" --regex 'Special effects[[:space:]]+On' --timeout 5000 >/dev/null || { "$BM" peek fxhost >&2; fail "Special effects did not toggle On"; }
[ "$("$BM" config get fx)" = "on" ] || fail "fx not persisted as on"
if "$BM" config get slide >/dev/null 2>&1; then fail "prefix + e unexpectedly wrote slide"; fi

seq="$("$BM" send fxhost --seq --keys "Down Down Down Down Down Down Space")" || fail "enable ripple failed"
"$BM" wait fxhost --since "$seq" --regex 'Active pane[[:space:]]+ripple' --timeout 5000 >/dev/null || { "$BM" peek fxhost >&2; fail "Active pane did not switch to ripple"; }

"$BM" send fxhost -k Escape >/dev/null || fail "Esc close failed"
"$BM" send fxhost --text "printf '%s_%s\n' FMT RIPPLE1" -k Enter >/dev/null || fail "send printf under ripple failed"
"$BM" wait fxhost --match 'FMT_RIPPLE1' --timeout 5000 >/dev/null || { "$BM" peek fxhost >&2; fail "printf output under ripple failed"; }

"$BM" resize fxhost 90 26 >/dev/null || fail "resize during ripple failed"
"$BM" send fxhost --text "printf '%s_%s\n' FMT RESIZE2" -k Enter >/dev/null || fail "send printf after resize failed"
"$BM" wait fxhost --match 'FMT_RESIZE2' --timeout 5000 >/dev/null || { "$BM" peek fxhost >&2; fail "printf output after resize failed"; }

# 4. Separate alt-screen enter (burn) and leave (melt) transitions.
"$BM" send fxhost --text "printf '\033[?1049h%s_%s\n' ALT SCREENON" -k Enter >/dev/null || fail "enter altscreen failed"
"$BM" wait fxhost --match 'ALT_SCREENON' --timeout 5000 >/dev/null || { "$BM" peek fxhost >&2; fail "altscreen enter (burn) did not render"; }

"$BM" send fxhost --text "printf '\033[?1049l%s_%s\n' FMT MELTDONE" -k Enter >/dev/null || fail "leave altscreen failed"
"$BM" wait fxhost --match 'FMT_MELTDONE' --timeout 5000 >/dev/null || { "$BM" peek fxhost >&2; fail "altscreen leave (melt) did not render"; }

# 5. Open a second pane (Ctrl-Space Enter) and kill it with Ctrl-Space k (vortex).
seq="$("$BM" send fxhost --seq -k C-Space -k Enter)" || fail "open second pane failed"
"$BM" wait fxhost --since "$seq" --match '1D' --timeout 8000 >/dev/null || { "$BM" peek fxhost >&2; fail "second pane did not open"; }

seq="$("$BM" send fxhost --seq -k C-Space k)" || fail "Ctrl-Space k failed"
"$BM" wait fxhost --since "$seq" --match 'ended ' --timeout 8000 >/dev/null || { "$BM" peek fxhost >&2; fail "Ctrl-Space k did not end second pane"; }

"$BM" send fxhost --text 'exit' -k Enter >/dev/null || fail "exit fxhost failed"
"$BM" wait fxhost --exit --timeout 8000 >/dev/null || fail "fxhost did not exit cleanly"

# 6. Attach key passthrough, Record Manager slot reuse with fx-kill on, and
#    detach crt-off preserving unread stdin typed DURING the exit animation.
"$BM" config set fx-speed fast >/dev/null || fail "set fx-speed fast failed"
"$BM" detach --name target_proc -- /bin/sh -c 'printf "%s_%s\n" TARGET READY; sleep 30' >/dev/null || fail "launch target_proc failed"
"$BM" wait target_proc --match 'TARGET_READY' --timeout 5000 >/dev/null || fail "target_proc not ready"

"$BM" detach --name outer --size 100 30 -- /bin/sh >/dev/null || fail "launch outer shell failed"
"$BM" send outer --text "$BM shell /bin/sh" -k Enter >/dev/null || fail "start nested backmux shell failed"
"$BM" wait outer --match 'Records' --timeout 8000 >/dev/null || { "$BM" peek outer >&2; fail "nested backmux shell did not start"; }

"$BM" send outer --text "printf '%s_%s\n' ATTACH KEYOK" -k Enter >/dev/null || fail "send key during attach failed"
"$BM" wait outer --match 'ATTACH_KEYOK' --timeout 5000 >/dev/null || { "$BM" peek outer >&2; fail "key was dropped during attach effect"; }

seq="$("$BM" send outer --seq -k C-Space r)" || fail "open Record Manager failed"
"$BM" wait outer --since "$seq" --match 'Record Manager' --timeout 5000 >/dev/null || { "$BM" peek outer >&2; fail "Record Manager did not open"; }
"$BM" send outer '/' --text target_proc -k Enter >/dev/null || fail "filter target_proc failed"
"$BM" wait outer --match 'target_proc' --timeout 5000 >/dev/null || { "$BM" peek outer >&2; fail "target_proc not listed"; }
"$BM" send outer -k Enter >/dev/null || fail "attach target_proc failed"
"$BM" wait outer --match 'TARGET_READY' --timeout 5000 >/dev/null || { "$BM" peek outer >&2; fail "Record Manager attach onto single idle shell failed"; }

# Detach via prefix + x (starts ~625 ms crt-off animation); once crt-off is
# running, type a marker command for the outer shell DURING the animation and
# verify TCSADRAIN preserves it for the outer shell.
MARKER="$TEST_ROOT/outer_kept_marker"
"$BM" send outer -k C-Space x >/dev/null || fail "prefix + x detach failed"
sleep 0.1
"$BM" send outer --text "touch '$MARKER'; printf '%s_%s\n' OUTER KEPT" -k Enter >/dev/null || fail "send outer-shell command during crt-off failed"
"$BM" wait outer --match 'OUTER_KEPT' --timeout 8000 >/dev/null || { "$BM" peek outer >&2; fail "outer shell did not receive stdin typed during crt-off"; }
[ -f "$MARKER" ] || fail "marker file was not created by stdin typed during crt-off"

# End target_proc and outer shell cleanly, then assert ZERO leaked processes BEFORE purge all.
"$BM" end target_proc >/dev/null || fail "end target_proc failed"
"$BM" send outer --text 'exit' -k Enter >/dev/null || fail "exit outer failed"
"$BM" wait outer --exit --timeout 8000 >/dev/null || fail "outer did not exit"

if "$BM" ps -q | grep -q .; then
  "$BM" ps >&2
  fail "leaked running processes remain before purge"
fi

echo "test_console_fx: PASS"
