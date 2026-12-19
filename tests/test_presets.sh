# tests/test_presets.sh - tmux's preset layouts (the prefix then Alt-1 to
# Alt-5; console/mux_preset.c): the active pane's window arranged as
# tmux arranges a window, the active pane as the main one. Sourced by
# test_backmux.sh, which calls register_preset_tests; slot_name comes from
# test_map.sh.

# Until each PLACE:NAME given holds, and no other place of window 1 has a pane.
preset_wait() {
  local i want got
  want=$(printf '%s\n' "$@" | sort | tr '\n' ' ')
  for i in $(seq 1 50); do
    got=$(mux_slots | tr ' ' '\n' | grep '^11[ABCD]:' | sort | tr '\n' ' ')
    [ "$got" = "$want" ] && return 0
    sleep 0.1
  done
  echo "window 1 is \"$got\", not \"$want\"" >&2
  return 1
}

test_presets_arrange_the_window() {
  local i b d wide
  "$BACKMUX_TEST_BIN" detach --name pr -- sh -c 'echo PR-UP; exec cat' >/dev/null || return 1
  start_term term pr 160 30 || return 1
  "$BACKMUX_TEST_BIN" send term -k C-Space -k Enter || return 1 # 1D, then 1B
  for i in $(seq 1 50); do [ -n "$(slot_name 11D)" ] && break; sleep 0.1; done
  d=$(slot_name 11D)
  "$BACKMUX_TEST_BIN" send term -k C-Space -k Enter || return 1
  for i in $(seq 1 50); do [ -n "$(slot_name 11B)" ] && break; sleep 0.1; done
  b=$(slot_name 11B)
  [ -n "$b" ] && [ -n "$d" ] || { echo "the new panes did not open at 1D and 1B: $(mux_slots)" >&2; return 1; }
  "$BACKMUX_TEST_BIN" wait term --idle 300 --timeout 3000 >/dev/null 2>&1 || true
  # three panes: the even layouts refuse them; the active pane (1B) is main
  "$BACKMUX_TEST_BIN" send term -k C-Space -k M-1 || return 1
  "$BACKMUX_TEST_BIN" wait term --match 'even-horizontal fits 2 processes, not 3' --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" screenshot term >&2; return 1; }
  preset_wait "11A:pr" "11B:$b" "11D:$d" || return 1
  "$BACKMUX_TEST_BIN" send term -k C-Space -k M-4 || return 1 # main-vertical
  preset_wait "11A:$b" "11B:pr" "11D:$d" || return 1
  "$BACKMUX_TEST_BIN" send term -k C-Space -k M-3 || return 1 # main-horizontal
  preset_wait "11A:$b" "11C:pr" "11D:$d" || return 1
  "$BACKMUX_TEST_BIN" send term -k C-Space -k M-5 || return 1 # tiled
  preset_wait "11A:$b" "11B:pr" "11C:$d" || return 1
  # the free quad D goes to the pane beside it: 1C's name bar runs the
  # screen's width, its close mark past the middle of 160 columns
  wide=
  for i in $(seq 1 30); do
    "$BACKMUX_TEST_BIN" screenshot term | python3 -c 'import sys
bars = [l for l in sys.stdin.read().split("\n") if " 1C " in l]
sys.exit(0 if bars and bars[0].rfind("[x]") > 100 else 1)' && { wide=1; break; }
    sleep 0.1
  done
  [ -n "$wide" ] || { echo "tiled did not give quad D to 1C" >&2; "$BACKMUX_TEST_BIN" screenshot term >&2; return 1; }
  # two panes: side by side, then stacked
  "$BACKMUX_TEST_BIN" end "$d" >/dev/null 2>&1 || return 1
  preset_wait "11A:$b" "11B:pr" || return 1
  "$BACKMUX_TEST_BIN" send term -k C-Space -k M-2 || return 1 # even-vertical
  preset_wait "11A:$b" "11C:pr" || return 1
  "$BACKMUX_TEST_BIN" send term -k C-Space -k M-1 || return 1 # even-horizontal
  preset_wait "11A:$b" "11B:pr" || return 1
  "$BACKMUX_TEST_BIN" end pr "$b" term >/dev/null 2>&1 || true
}

register_preset_tests() {
  run_test "the prefix then Alt-1 to Alt-5: tmux's layouts for the active pane's window, the active pane as main; a layout that cannot show the window's panes says so" test_presets_arrange_the_window
}
