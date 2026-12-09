# Two workspaces and one zone (docs/linked-workspaces.md, section 5,
# rule 5): showing a zone that another workspace shows takes it, and the
# two swap zones. The zone's sizes and its layout come with it: they are
# the same in every workspace. Sourced by tests/test_backmux.sh, which
# calls register_zone_swap_tests; it uses test_bus.sh's helpers.

# The column of the first line between two panes on row 10 of a terminal.
divider_col() {
  "$BACKMUX_TEST_BIN" peek "$1" --json | python3 -c 'import json,sys; print(json.load(sys.stdin)["lines"][10].find("│"))'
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
  # in the first workspace: the line between its two panes 20 columns left,
  # and zone 1 saved as the layout zl
  "$BACKMUX_TEST_BIN" send term1 --text $'\033[<0;'$((c + 1))$';10M\033[<32;'$((c - 9))$';10M\033[<32;'$((c - 19))$';10M\033[<0;'$((c - 19))$';10m' || return 1
  for i in $(seq 1 50); do moved=$(divider_col term1); [ "$moved" -lt "$c" ] && break; sleep 0.1; done
  [ "$moved" -lt "$c" ] || { echo "the drag did not move the line" >&2; "$BACKMUX_TEST_BIN" peek term1 >&2; return 1; }
  "$BACKMUX_TEST_BIN" layout save zl >/dev/null 2>&1 || return 1
  start_term term2 zs2 120 30 || return 1
  "$BACKMUX_TEST_BIN" send term2 -k C-Space -k Enter || return 1
  p2=$(wait_new_mux "$p1") || return 1
  for i in $(seq 1 50); do [[ "$(mux_map_of "$p2")" == *" 21A:zs2 21D:"* ]] && break; sleep 0.1; done
  # the second workspace goes to zone 1: it takes it, and the first gets zone 2
  "$BACKMUX_TEST_BIN" send term2 -k C-Space -k T || return 1
  "$BACKMUX_TEST_BIN" wait term2 --match 'Terminal panel' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send term2 1 || return 1
  "$BACKMUX_TEST_BIN" wait term2 --match 'ZS1-UP' --timeout 5000 >/dev/null || { echo "the second workspace did not take zone 1" >&2; "$BACKMUX_TEST_BIN" peek term2 >&2; return 1; }
  "$BACKMUX_TEST_BIN" wait term1 --match 'ZS2-UP' --timeout 5000 >/dev/null || { echo "the first workspace did not go to zone 2" >&2; "$BACKMUX_TEST_BIN" peek term1 >&2; return 1; }
  "$BACKMUX_TEST_BIN" wait term1 --match 'took zone 1' --timeout 5000 >/dev/null || { echo "no notice in the first workspace" >&2; "$BACKMUX_TEST_BIN" peek term1 >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term2 -k Escape || return 1
  for i in $(seq 1 50); do [ "$(divider_col term2)" = "$moved" ] && break; sleep 0.1; done
  [ "$(divider_col term2)" = "$moved" ] || { echo "zone 1's sizes did not come with it: the line is at $(divider_col term2), not $moved" >&2; "$BACKMUX_TEST_BIN" peek term2 >&2; return 1; }
  # zone 1's layout, saved in the first workspace, is zl here too, unchanged
  layout_row_shows term2 'Zone 1: zl  ' zl || { echo "the second workspace does not know zone 1's layout" >&2; return 1; }
  # and back: the first workspace takes zone 1 again
  "$BACKMUX_TEST_BIN" send term1 -k C-Space -k T || return 1
  "$BACKMUX_TEST_BIN" wait term1 --match 'Terminal panel' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send term1 1 || return 1
  "$BACKMUX_TEST_BIN" wait term1 --match 'ZS1-UP' --timeout 5000 >/dev/null || { echo "the first workspace did not take zone 1 back" >&2; "$BACKMUX_TEST_BIN" peek term1 >&2; return 1; }
  "$BACKMUX_TEST_BIN" wait term2 --match 'ZS2-UP' --timeout 5000 >/dev/null || { echo "the second workspace did not go back to zone 2" >&2; "$BACKMUX_TEST_BIN" peek term2 >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term1 -k Escape || return 1
  "$BACKMUX_TEST_BIN" ps -q | xargs -r "$BACKMUX_TEST_BIN" kill >/dev/null 2>&1 || true
}

register_zone_swap_tests() {
  run_test "zones: showing a zone another workspace shows takes it, and the two swap; its sizes and layout come with it" test_zone_swap_keeps_sizes_and_layout
}
