# Two terminals and one zone (docs/linked-workspaces.md, section 5,
# rule 5): showing a zone that another terminal shows takes it, and the
# two swap zones. The zone's sizes and its layout come with it: they are
# the same in every terminal. Sourced by tests/test_backmux.sh, which
# calls register_zone_swap_tests; it uses test_bus.sh's helpers.

# The column of the first line between two panes on row 10 of a terminal.
divider_col() {
  "$BACKMUX_TEST_BIN" peek "$1" --json | python3 -c 'import json,sys; print(json.load(sys.stdin)["lines"][10].replace("┃","│").find("│"))'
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
  [ "$moved" -lt "$c" ] || { echo "the drag did not move the line" >&2; "$BACKMUX_TEST_BIN" peek term1 >&2; return 1; }
  "$BACKMUX_TEST_BIN" layout save zl >/dev/null 2>&1 || return 1
  start_term term2 zs2 120 30 || return 1
  "$BACKMUX_TEST_BIN" send term2 -k C-Space -k Enter || return 1
  p2=$(wait_new_mux "$p1") || return 1
  for i in $(seq 1 50); do [[ "$(mux_map_of "$p2")" == *" 21A:zs2 21D:"* ]] && break; sleep 0.1; done
  # the second terminal goes to zone 1: it takes it, and the first gets zone 2
  "$BACKMUX_TEST_BIN" send term2 -k C-Space -k T || return 1
  "$BACKMUX_TEST_BIN" wait term2 --match 'Terminal zones' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send term2 1 || return 1
  "$BACKMUX_TEST_BIN" wait term2 --match 'ZS1-UP' --timeout 5000 >/dev/null || { echo "the second terminal did not take zone 1" >&2; "$BACKMUX_TEST_BIN" peek term2 >&2; return 1; }
  "$BACKMUX_TEST_BIN" wait term1 --match 'ZS2-UP' --timeout 5000 >/dev/null || { echo "the first terminal did not go to zone 2" >&2; "$BACKMUX_TEST_BIN" peek term1 >&2; return 1; }
  "$BACKMUX_TEST_BIN" wait term1 --match 'took zone 1' --timeout 5000 >/dev/null || { echo "no notice in the first terminal" >&2; "$BACKMUX_TEST_BIN" peek term1 >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term2 -k Escape || return 1
  for i in $(seq 1 50); do [ "$(divider_col term2)" = "$moved" ] && break; sleep 0.1; done
  [ "$(divider_col term2)" = "$moved" ] || { echo "zone 1's sizes did not come with it: the line is at $(divider_col term2), not $moved" >&2; "$BACKMUX_TEST_BIN" peek term2 >&2; return 1; }
  # zone 1's layout, saved in the first terminal, is zl here too, unchanged
  layout_row_shows term2 'Zone 1: zl  ' zl || { echo "the second terminal does not know zone 1's layout" >&2; return 1; }
  # and back: the first terminal takes zone 1 again
  "$BACKMUX_TEST_BIN" send term1 -k C-Space -k T || return 1
  "$BACKMUX_TEST_BIN" wait term1 --match 'Terminal zones' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send term1 1 || return 1
  "$BACKMUX_TEST_BIN" wait term1 --match 'ZS1-UP' --timeout 5000 >/dev/null || { echo "the first terminal did not take zone 1 back" >&2; "$BACKMUX_TEST_BIN" peek term1 >&2; return 1; }
  "$BACKMUX_TEST_BIN" wait term2 --match 'ZS2-UP' --timeout 5000 >/dev/null || { echo "the second terminal did not go back to zone 2" >&2; "$BACKMUX_TEST_BIN" peek term2 >&2; return 1; }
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
  "$BACKMUX_TEST_BIN" send term1 -k C-Space -k T || return 1
  "$BACKMUX_TEST_BIN" wait term1 --match 'Terminal zones' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send term1 3 || return 1
  "$BACKMUX_TEST_BIN" wait term1 --match 'Windows panel · zone 3' --timeout 5000 >/dev/null || { echo "the first terminal did not show empty zone 3" >&2; "$BACKMUX_TEST_BIN" peek term1 >&2; return 1; }
  start_term term2 ez2 120 30 || return 1
  "$BACKMUX_TEST_BIN" send term2 -k C-Space -k Enter || return 1
  p2=$(wait_new_mux "$p1") || return 1
  "$BACKMUX_TEST_BIN" send term2 -k C-Space -k T || return 1
  "$BACKMUX_TEST_BIN" wait term2 --match 'Terminal zones' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send term2 1 || return 1
  "$BACKMUX_TEST_BIN" wait term2 --match 'EZ1-UP' --timeout 5000 >/dev/null || { echo "the second terminal did not show zone 1" >&2; "$BACKMUX_TEST_BIN" peek term2 >&2; return 1; }
  sleep 1
  kill -0 "$p1" 2>/dev/null || { echo "the first terminal exited when its last pane went to the second" >&2; return 1; }
  "$BACKMUX_TEST_BIN" ps -q | xargs -r "$BACKMUX_TEST_BIN" kill >/dev/null 2>&1 || true
}

register_zone_swap_tests() {
  run_test "zones: showing a zone another terminal shows takes it, and the two swap; its sizes and layout come with it" test_zone_swap_keeps_sizes_and_layout
  run_test "zones: a terminal showing an empty zone stays open when another takes its panes' zone" test_terminal_on_an_empty_zone_stays
}
