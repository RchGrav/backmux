# Two terminals and one zone (docs/linked-workspaces.md, section 5,
# rule 5): showing a zone that another terminal shows takes it, and the
# two swap zones. The zone's sizes and its layout come with it: they are
# the same in every terminal. Sourced by tests/test_backmux.sh, which
# calls register_zone_swap_tests; it uses test_bus.sh's helpers.

# The column of the first line between two panes on row 10 of a terminal.
divider_col() {
  "$BACKMUX_TEST_BIN" screenshot "$1" --json | python3 -c 'import json,sys; print(json.load(sys.stdin)["lines"][10].replace("┃","│").find("│"))'
}

test_zone_swap_keeps_sizes_and_layout() {
  socket_console_only || return $? # the bus is a Unix socket
  local p1 p2 i c moved
  "$BACKMUX_TEST_BIN" detach --name zs1 -- sh -c 'echo ZS1-UP; exec cat' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" detach --name zs2 -- sh -c 'echo ZS2-UP; exec cat' >/dev/null || return 1
  start_term term1 zs1 120 30 || return 1
  "$BACKMUX_TEST_BIN" send term1 -k C-Space -k Enter || return 1
  p1=$(wait_new_mux) || return 1
  wait_bus_holder "$p1" || return 1
  for i in $(seq 1 50); do c=$(divider_col term1); [ "${c:--1}" -gt 0 ] && break; sleep 0.1; done
  # in the first terminal: the line between its two panes 20 columns left,
  # and zone 1 saved as the layout zl
  "$BACKMUX_TEST_BIN" send term1 --text $'\033[<0;'$((c + 1))$';10M\033[<32;'$((c - 9))$';10M\033[<32;'$((c - 19))$';10M\033[<0;'$((c - 19))$';10m' || return 1
  for i in $(seq 1 50); do moved=$(divider_col term1); [ "$moved" -lt "$c" ] && break; sleep 0.1; done
  [ "$moved" -lt "$c" ] || { echo "the drag did not move the line" >&2; "$BACKMUX_TEST_BIN" screenshot term1 >&2; return 1; }
  "$BACKMUX_TEST_BIN" layout save zl >/dev/null 2>&1 || return 1
  start_term term2 zs2 120 30 || return 1
  "$BACKMUX_TEST_BIN" send term2 -k C-Space -k Enter || return 1
  p2=$(wait_new_mux "$p1") || return 1
  for i in $(seq 1 50); do [[ "$(mux_map_of "$p2")" == *" 21A:zs2 21D:"* ]] && break; sleep 0.1; done
  # the second terminal goes to zone 1: it takes it, and the first gets zone 2
  "$BACKMUX_TEST_BIN" send term2 -k C-Space -k t || return 1
  "$BACKMUX_TEST_BIN" wait term2 --match 'Terminal zones' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send term2 1 || return 1
  "$BACKMUX_TEST_BIN" wait term2 --match 'currently in use' --timeout 5000 || return 1
  "$BACKMUX_TEST_BIN" send term2 n || return 1
  wait_gone term2 'currently in use' || return 1
  out_has 'ZS2-UP' "$BACKMUX_TEST_BIN" screenshot term2 || return 1
  "$BACKMUX_TEST_BIN" send term2 1 || return 1
  "$BACKMUX_TEST_BIN" wait term2 --match 'currently in use' --timeout 5000 || return 1
  local x y
  read -r x y < <(screen_pos term2 '[ YES ]') || return 1
  "$BACKMUX_TEST_BIN" send term2 --mouse "click,$((x + 3)),$y" || return 1
  "$BACKMUX_TEST_BIN" wait term2 --match 'ZS1-UP' --timeout 5000 >/dev/null || { echo "the second terminal did not take zone 1" >&2; "$BACKMUX_TEST_BIN" screenshot term2 >&2; return 1; }
  "$BACKMUX_TEST_BIN" wait term1 --match 'ZS2-UP' --timeout 5000 >/dev/null || { echo "the first terminal did not go to zone 2" >&2; "$BACKMUX_TEST_BIN" screenshot term1 >&2; return 1; }
  "$BACKMUX_TEST_BIN" wait term1 --match 'took zone 1' --timeout 5000 >/dev/null || { echo "no notice in the first terminal" >&2; "$BACKMUX_TEST_BIN" screenshot term1 >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term2 -k Escape || return 1
  for i in $(seq 1 50); do [ "$(divider_col term2)" = "$moved" ] && break; sleep 0.1; done
  [ "$(divider_col term2)" = "$moved" ] || { echo "zone 1's sizes did not come with it: the line is at $(divider_col term2), not $moved" >&2; "$BACKMUX_TEST_BIN" screenshot term2 >&2; return 1; }
  # zone 1's layout, saved in the first terminal, is zl here too, unchanged
  layout_row_shows term2 'Zone 1: zl  ' zl || { echo "the second terminal does not know zone 1's layout" >&2; return 1; }
  # and back: the first terminal takes zone 1 again
  "$BACKMUX_TEST_BIN" send term1 -k C-Space -k t || return 1
  "$BACKMUX_TEST_BIN" wait term1 --match 'Terminal zones' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send term1 1 || return 1
  "$BACKMUX_TEST_BIN" wait term1 --match 'currently in use' --timeout 5000 || return 1
  "$BACKMUX_TEST_BIN" send term1 y || return 1
  "$BACKMUX_TEST_BIN" wait term1 --match 'ZS1-UP' --timeout 5000 >/dev/null || { echo "the first terminal did not take zone 1 back" >&2; "$BACKMUX_TEST_BIN" screenshot term1 >&2; return 1; }
  "$BACKMUX_TEST_BIN" wait term2 --match 'ZS2-UP' --timeout 5000 >/dev/null || { echo "the second terminal did not go back to zone 2" >&2; "$BACKMUX_TEST_BIN" screenshot term2 >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term1 -k Escape || return 1
  "$BACKMUX_TEST_BIN" ps -q | xargs -r "$BACKMUX_TEST_BIN" kill >/dev/null 2>&1 || true
}

# A terminal that shows an empty zone stays open when another terminal
# takes the zone its panes are in: going to a zone starts no pane, so it
# can answer for none, and a terminal on a shared map that still holds
# panes stays (mux_share_keeps_open).
test_terminal_on_an_empty_zone_stays() {
  socket_console_only || return $? # the bus is a Unix socket
  local p1 p2 i
  "$BACKMUX_TEST_BIN" detach --name ez1 -- sh -c 'echo EZ1-UP; exec cat' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" detach --name ez2 -- sh -c 'echo EZ2-UP; exec cat' >/dev/null || return 1
  start_term term1 ez1 120 30 || return 1
  "$BACKMUX_TEST_BIN" send term1 -k C-Space -k Enter || return 1
  p1=$(wait_new_mux) || return 1
  wait_bus_holder "$p1" || return 1
  "$BACKMUX_TEST_BIN" send term1 -k C-Space -k t || return 1
  "$BACKMUX_TEST_BIN" wait term1 --match 'Terminal zones' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send term1 3 || return 1
  "$BACKMUX_TEST_BIN" wait term1 --match 'Window Panel · zone 3' --timeout 5000 >/dev/null || { echo "the first terminal did not show empty zone 3" >&2; "$BACKMUX_TEST_BIN" screenshot term1 >&2; return 1; }
  start_term term2 ez2 120 30 || return 1
  "$BACKMUX_TEST_BIN" send term2 -k C-Space -k Enter || return 1
  p2=$(wait_new_mux "$p1") || return 1
  "$BACKMUX_TEST_BIN" send term2 -k C-Space -k t || return 1
  "$BACKMUX_TEST_BIN" wait term2 --match 'Terminal zones' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send term2 1 || return 1
  "$BACKMUX_TEST_BIN" wait term2 --match 'EZ1-UP' --timeout 5000 >/dev/null || { echo "the second terminal did not show zone 1" >&2; "$BACKMUX_TEST_BIN" screenshot term2 >&2; return 1; }
  sleep 1
  kill -0 "$p1" 2>/dev/null || { echo "the first terminal exited when its last pane went to the second" >&2; return 1; }
  "$BACKMUX_TEST_BIN" ps -q | xargs -r "$BACKMUX_TEST_BIN" kill >/dev/null 2>&1 || true
}

# Keep both panels open. Verify the occupied half block on both screens
# before touching the receiving terminal.
test_zone_panel_live_drop() {
  socket_console_only || return $?
  local b=$BACKMUX_TEST_BIN f="$HOME/.config/backmux/layouts/positions" p1 p2 x y c r zc zr t
  mkdir -p "${f%/*}" || return 1
  printf '# Backmux layout 7\nview 1 0 3 2\npane 1A anchor\npane 2A pullme\n' >"$f" || return 1
  actor_chown "$HOME/.config" || return 1
  "$b" -dt --name term1 --size 104 30 -- "$BACKMUX_TEST_REAL_BIN" shell --name starterone /bin/sh || return 1
  "$b" wait term1 --match starterone --timeout 5000 || { "$b" screenshot term1 --ruler; return 1; }
  p1=$(wait_new_mux) || return 1
  wait_bus_holder "$p1" || return 1
  "$b" layout load positions || return 1
  "$b" -dt --name term2 --size 120 32 -- "$BACKMUX_TEST_REAL_BIN" shell --name other /bin/sh || return 1
  "$b" wait term2 --match other --timeout 5000 || return 1
  p2=$(wait_new_mux "$p1") || return 1
  for t in term1 term2; do
    "$b" send "$t" -k C-Space -k w -k C-Space -k t || return 1
    "$b" wait "$t" --match 'Terminal zones' --timeout 5000 || return 1
  done
  read -r c r < <(screen_pos_last term1 pullme) || return 1
  read -r zc zr < <(zone_panel_pos term1) || return 1
  read -r x y < <(zone_cell 2 1 "$zc" "$zr")
  "$b" send term1 --mouse "press,$c,$r" --mouse "drag,$x,$y" --mouse "release,$x,$y" || return 1
  "$b" wait term2 --match pullme --timeout 5000 || return 1
  for t in term1 term2; do
    read -r zc zr < <(zone_panel_pos "$t") || return 1
    read -r x y < <(zone_cell 2 1 "$zc" "$zr")
    "$b" screenshot "$t" --json | python3 -c '
import sys,json
x,y=map(int,sys.argv[1:])
line=json.load(sys.stdin)["lines"][y]
assert line[x:x+2]=="▀▀", line' "$x" "$y" || return 1
  done
  [ "$(mux_map_of "$p1")" = "11A:anchor 21A:other 21D:pullme " ] || return 1
  [ "$(mux_map_of "$p2")" = "$(mux_map_of "$p1")" ] || return 1
  grep -qx 'viewport 1 0' "$HOME/.local/state/backmux/chat/mux.$p1" || return 1
  grep -qx 'viewport 6 0' "$HOME/.local/state/backmux/chat/mux.$p2" || return 1

  # The first pane is clipped to B and D. D comes first in split order.
  "$b" send term1 -k C-Space -k r || return 1
  "$b" wait term1 --match 'Record Manager' --timeout 5000 || return 1
  "$b" send term1 --text /pullme -k Enter -k Enter || return 1
  "$b" wait term1 --match '┥ pullme ┝' --timeout 5000 || return 1
  "$b" wait term2 --idle 200 --timeout 5000 || return 1
  [ "$(mux_map_of "$p1")" = "11A:anchor 11D:pullme 21A:other " ] || return 1
  [ "$(mux_map_of "$p2")" = "$(mux_map_of "$p1")" ] || return 1

  "$b" send term2 1 || return 1
  "$b" wait term2 --match 'There 104x30' --timeout 5000 || return 1
  "$b" send term2 -k Enter || return 1
  "$b" wait term2 --match 'Window Panel · zone 1' --timeout 5000 || return 1
  "$b" wait term1 --match 'other' --timeout 5000 || return 1
  grep -qx 'viewport 1 0' "$HOME/.local/state/backmux/chat/mux.$p2" || return 1
  grep -qx 'viewsize 3 2' "$HOME/.local/state/backmux/chat/mux.$p2" || return 1
  grep -qx 'viewport 6 0' "$HOME/.local/state/backmux/chat/mux.$p1" || return 1
  grep -qx 'viewsize 2 2' "$HOME/.local/state/backmux/chat/mux.$p1" || return 1
  "$b" end term1 term2 anchor other pullme >/dev/null 2>&1 || true
}

# When the window has no free home, a pull can use another pane in
# this zone. Refuse only when the last free home is occupied.
test_zone_panel_pull_fallback() {
  socket_console_only || return $?
  local b=$BACKMUX_TEST_BIN f="$HOME/.config/backmux/layouts/almostfull" p1 p2 i q
  mkdir -p "${f%/*}" || return 1
  {
    printf '# Backmux layout 7\nview 0 0 2 2\n'
    for i in {1..9}; do
      for q in A B C D; do
        [ "$i$q" = 2A ] || printf 'pane %s%s cell%s%s\n' "$i" "$q" "$i" "$q"
      done
    done
  } >"$f"
  actor_chown "$HOME/.config" || return 1
  # Keep the focus marker on one row even in long checkout paths.
  "$b" -dt --name term1 --size 120 30 -e SHELL=/bin/sh -e 'PS1=$ ' -- "$BACKMUX_TEST_REAL_BIN" shell --name zoneone /bin/sh || return 1
  "$b" wait term1 --match zoneone --timeout 5000 || return 1
  p1=$(wait_new_mux) || return 1
  wait_bus_holder "$p1" || return 1
  "$b" layout load almostfull || return 1
  "$b" -dt --name term2 --size 120 30 -- "$BACKMUX_TEST_REAL_BIN" shell --name bringback /bin/sh || return 1
  "$b" wait term2 --match bringback --timeout 5000 || return 1
  p2=$(wait_new_mux "$p1") || return 1
  "$b" send term2 -k C-Space -k Enter || return 1
  "$b" wait term2 --match '1D' --timeout 5000 || return 1
  "$b" send term1 --text 'focusbefore' || return 1
  "$b" wait term1 --match 'focusbefore' --timeout 5000 || return 1
  "$b" send term1 -k C-Space -k r --text /bringback -k Enter -k Enter || return 1
  "$b" wait term1 --match 'Placed at 2A' --timeout 5000 || { "$b" screenshot term1 --ruler; return 1; }
  grep -qx 'viewport 0 0' "$HOME/.local/state/backmux/chat/mux.$p1" || return 1
  grep -q '^12A .* bringback' "$HOME/.local/state/backmux/chat/mux.$p1" || return 1
  "$b" send term1 --text 'after' || return 1
  "$b" wait term1 --match 'focusbeforeafter' --timeout 5000 || return 1
  local remaining
  remaining=$(awk '$1 == "21D" {print $3}' "$HOME/.local/state/backmux/chat/mux.$p2")
  [ -n "$remaining" ] || return 1
  "$b" send term1 -k C-Space -k r --text "/$remaining" -k Enter -k Enter || return 1
  "$b" wait term1 --match 'Zone 1 is full' --timeout 5000 || { "$b" screenshot term1 --ruler; return 1; }
  grep -q "^21D .* $remaining here" "$HOME/.local/state/backmux/chat/mux.$p2" || return 1
  "$b" ps -q | xargs -r "$b" kill >/dev/null 2>&1 || true
}

register_zone_swap_tests() {
  run_test "Record Manager uses the last free home outside the window and reports a full zone" test_zone_panel_pull_fallback
  run_test "Terminal zones updates both maps on drop, Record Manager pulls back and swaps restore window geometry" test_zone_panel_live_drop
  run_test "zones: showing a zone another terminal shows takes it, and the two swap; its sizes and layout come with it" test_zone_swap_keeps_sizes_and_layout
  run_test "zones: a terminal showing an empty zone stays open when another takes its panes' zone" test_terminal_on_an_empty_zone_stays
}
