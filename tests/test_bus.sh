# The machine's bus (docs/linked-workspaces.md, section 4): the first
# workspace takes the bus lock and makes the socket; a later workspace
# connects to it; when the first exits, the later one takes the lock.
# Sourced by tests/test_backmux.sh, which calls register_bus_tests.

bus_dir() { printf '%s/.local/state/backmux/bus' "$HOME"; }
# The pid of the copy that holds the bus, as its lock file says.
bus_holder() { awk '{print $1; exit}' "$(bus_dir)/lock" 2>/dev/null; }
# The workspaces' pids, from their pane lists (chat/mux.PID).
mux_pids() {
  local f
  for f in "$HOME"/.local/state/backmux/chat/mux.*; do
    [ -f "$f" ] || continue
    case "${f##*/}" in mux.*.*) ;; mux.*) printf '%s\n' "${f##*/mux.}" ;; esac
  done
}
wait_bus_holder() {
  local i
  for i in $(seq 1 50); do [ "$(bus_holder)" = "$1" ] && return 0; sleep 0.1; done
  return 1
}
# The pid of a workspace other than $1, once its pane list is there.
wait_new_mux() {
  local i p
  for i in $(seq 1 50); do
    p=$(mux_pids | grep -vx "${1:-none}" | head -1)
    [ -n "$p" ] && { printf '%s' "$p"; return 0; }
    sleep 0.1
  done
  return 1
}

test_bus_primary_and_succession() {
  local p1 p2
  "$BACKMUX_TEST_BIN" detach --name bp1 -- sh -c 'echo BP1-UP; exec cat' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" detach --name bp2 -- sh -c 'echo BP2-UP; exec cat' >/dev/null || return 1
  start_term term1 bp1 100 24 || return 1
  "$BACKMUX_TEST_BIN" send term1 -k C-Space -k Enter || return 1
  p1=$(wait_new_mux) || { echo "the first workspace wrote no pane list" >&2; return 1; }
  wait_bus_holder "$p1" || { echo "the first workspace does not hold the bus: $(bus_holder), not $p1" >&2; return 1; }
  [ -S "$(bus_dir)/sock" ] || { echo "the primary made no bus socket" >&2; return 1; }
  start_term term2 bp2 100 24 || return 1
  "$BACKMUX_TEST_BIN" send term2 -k C-Space -k Enter || return 1
  p2=$(wait_new_mux "$p1") || { echo "the second workspace wrote no pane list" >&2; return 1; }
  sleep 0.3
  [ "$(bus_holder)" = "$p1" ] || { echo "the second workspace took the bus from the first: $(bus_holder)" >&2; return 1; }
  "$BACKMUX_TEST_BIN" kill term1 >/dev/null || return 1
  wait_bus_holder "$p2" || { echo "the second workspace did not take the bus when the first exited: $(bus_holder), not $p2" >&2; return 1; }
  [ -S "$(bus_dir)/sock" ] || { echo "the new primary made no bus socket" >&2; return 1; }
  "$BACKMUX_TEST_BIN" ps -q | xargs -r "$BACKMUX_TEST_BIN" kill >/dev/null 2>&1 || true
}

# A workspace's map as its pane list gives it: PLACE:NAME, in place order.
mux_map_of() { grep -v '^view\|^viewport\|^shown' "$HOME/.local/state/backmux/chat/mux.$1" 2>/dev/null | awk '{print $1":"$3}' | sort | tr '\n' ' '; }
wait_map_of() {
  local i
  for i in $(seq 1 50); do [ "$(mux_map_of "$1")" = "$2" ] && return 0; sleep 0.1; done
  echo "the map of workspace $1 is not \"$2\": \"$(mux_map_of "$1")\"" >&2
  return 1
}

# Two workspaces have one map. The second one's panes go to a zone of its
# own; it cannot show the zone the first one shows. When the first exits,
# the second takes the bus, keeps the whole map, and can show that zone,
# connecting to its panes.
test_bus_one_map() {
  local p1 p2 map
  "$BACKMUX_TEST_BIN" detach --name om1 -- sh -c 'echo OM1-UP; exec cat' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" detach --name om2 -- sh -c 'echo OM2-UP; exec cat' >/dev/null || return 1
  start_term term1 om1 120 30 || return 1
  "$BACKMUX_TEST_BIN" send term1 -k C-Space -k '|' || return 1
  p1=$(wait_new_mux) || { echo "the first workspace wrote no pane list" >&2; return 1; }
  wait_bus_holder "$p1" || return 1
  start_term term2 om2 120 30 || return 1
  "$BACKMUX_TEST_BIN" send term2 -k C-Space -k '|' || return 1
  p2=$(wait_new_mux "$p1") || { echo "the second workspace wrote no pane list" >&2; return 1; }
  for _ in $(seq 1 50); do map=$(mux_map_of "$p1"); [ "$(wc -w <<<"$map")" = 4 ] && break; sleep 0.1; done
  [[ "$map" == "11A:om1 11B:"*" 21A:om2 21B:"* ]] || { echo "the second workspace's panes are not in zone 2 of one map: $map" >&2; return 1; }
  wait_map_of "$p2" "$map" || return 1
  out_has '┤ om1 ├' "$BACKMUX_TEST_BIN" peek term1 || { echo "the first workspace does not show om1" >&2; return 1; }
  out_has '┤ om2 ├' "$BACKMUX_TEST_BIN" peek term2 || { echo "the second workspace does not show om2" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term2 -k C-Space -k 0 || return 1
  sleep 0.3
  "$BACKMUX_TEST_BIN" send term2 1 || return 1
  "$BACKMUX_TEST_BIN" wait term2 --match 'zone 1 is shown' --timeout 5000 >/dev/null || { echo "the second workspace went into the zone the first shows" >&2; "$BACKMUX_TEST_BIN" peek term2 >&2; return 1; }
  out_has 'OM1-UP' "$BACKMUX_TEST_BIN" peek term1 || { echo "the first workspace lost om1" >&2; "$BACKMUX_TEST_BIN" peek term1 >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term2 -k Escape || return 1
  "$BACKMUX_TEST_BIN" kill term1 >/dev/null || return 1
  wait_bus_holder "$p2" || { echo "the second workspace did not take the bus" >&2; return 1; }
  wait_map_of "$p2" "$map" || return 1
  "$BACKMUX_TEST_BIN" send term2 -k C-Space -k 0 || return 1
  sleep 0.3
  "$BACKMUX_TEST_BIN" send term2 1 || return 1
  "$BACKMUX_TEST_BIN" wait term2 --match 'OM1-UP' --timeout 5000 >/dev/null || { echo "the second workspace did not connect to om1 in zone 1" >&2; "$BACKMUX_TEST_BIN" peek term2 >&2; return 1; }
  "$BACKMUX_TEST_BIN" ps -q | xargs -r "$BACKMUX_TEST_BIN" kill >/dev/null 2>&1 || true
}

# backmux swap from outside both workspaces asks the primary; the swap
# changes the one map, and each process moves to the workspace that shows
# its new zone.
test_bus_swap_across_workspaces() {
  local p1 p2
  "$BACKMUX_TEST_BIN" detach --name sw1 -- sh -c 'echo SW1-UP; exec cat' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" detach --name sw2 -- sh -c 'echo SW2-UP; exec cat' >/dev/null || return 1
  start_term term1 sw1 120 30 || return 1
  "$BACKMUX_TEST_BIN" send term1 -k C-Space -k '|' || return 1
  p1=$(wait_new_mux) || return 1
  wait_bus_holder "$p1" || return 1
  start_term term2 sw2 120 30 || return 1
  "$BACKMUX_TEST_BIN" send term2 -k C-Space -k '|' || return 1
  p2=$(wait_new_mux "$p1") || return 1
  for _ in $(seq 1 50); do [[ "$(mux_map_of "$p2")" == "11A:sw1 "*" 21A:sw2 "* ]] && break; sleep 0.1; done
  env -u BACKMUX_ID "$BACKMUX_TEST_BIN" swap sw1 sw2 >/dev/null || { echo "backmux swap from outside did not reach the primary" >&2; return 1; }
  for _ in $(seq 1 50); do [[ "$(mux_map_of "$p2")" == "11A:sw2 "*" 21A:sw1 "* ]] && break; sleep 0.1; done
  [[ "$(mux_map_of "$p1")" == "11A:sw2 "*" 21A:sw1 "* ]] || { echo "the swap is not on the first workspace's map: $(mux_map_of "$p1")" >&2; return 1; }
  [[ "$(mux_map_of "$p2")" == "11A:sw2 "*" 21A:sw1 "* ]] || { echo "the swap is not on the second workspace's map: $(mux_map_of "$p2")" >&2; return 1; }
  "$BACKMUX_TEST_BIN" wait term1 --match 'SW2-UP' --timeout 5000 >/dev/null || { echo "the first workspace does not show sw2 after the swap" >&2; "$BACKMUX_TEST_BIN" peek term1 >&2; return 1; }
  "$BACKMUX_TEST_BIN" wait term2 --match 'SW1-UP' --timeout 5000 >/dev/null || { echo "the second workspace does not show sw1 after the swap" >&2; "$BACKMUX_TEST_BIN" peek term2 >&2; return 1; }
  "$BACKMUX_TEST_BIN" ps -q | xargs -r "$BACKMUX_TEST_BIN" kill >/dev/null 2>&1 || true
}

# With a pane in every zone, a new workspace finds no zone of its own: it
# keeps a map of its own, says so, and the first workspace's map is
# unchanged. (The bus closed inside its own callback once, and the new
# workspace crashed.)
test_bus_every_zone_in_use() {
  local p1 p2 layouts line z
  "$BACKMUX_TEST_BIN" detach --name fz1 -- sh -c 'echo FZ1-UP; exec cat' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" detach --name fz2 -- sh -c 'echo FZ2-UP; exec cat' >/dev/null || return 1
  start_term term1 fz1 120 30 || return 1
  "$BACKMUX_TEST_BIN" send term1 -k C-Space -k '|' || return 1
  p1=$(wait_new_mux) || return 1
  wait_bus_holder "$p1" || return 1
  for _ in $(seq 1 50); do [ "$(mux_map_of "$p1" | wc -w)" = 2 ] && break; sleep 0.1; done
  "$BACKMUX_TEST_BIN" layout save base >/dev/null || return 1
  layouts="$HOME/.config/backmux/layouts"
  line=$(grep '^recipe 11A' "$layouts/base") || { echo "the saved layout has no recipe at 11A" >&2; return 1; }
  { echo "# Backmux layout 3"; echo "view 0 0"
    for z in 1 2 3 4 5 6 7 8 9; do printf '%s\n' "${line/recipe 11A/recipe ${z}1A}"; done; } >"$layouts/nine" || return 1
  "$BACKMUX_TEST_BIN" layout load nine >/dev/null || return 1
  for _ in $(seq 1 50); do [ "$(mux_map_of "$p1" | wc -w)" = 9 ] && break; sleep 0.1; done
  [ "$(mux_map_of "$p1" | wc -w)" = 9 ] || { echo "the layout did not fill every zone: $(mux_map_of "$p1")" >&2; return 1; }
  start_term term2 fz2 120 30 || return 1
  "$BACKMUX_TEST_BIN" send term2 -k C-Space -k '|' || return 1
  p2=$(wait_new_mux "$p1") || { echo "the second workspace wrote no pane list" >&2; "$BACKMUX_TEST_BIN" peek term2 >&2; return 1; }
  "$BACKMUX_TEST_BIN" wait term2 --match 'every zone' --timeout 5000 >/dev/null || { echo "the second workspace did not say that every zone is in use" >&2; "$BACKMUX_TEST_BIN" peek term2 >&2; return 1; }
  for _ in $(seq 1 50); do [[ "$(mux_map_of "$p2")" == "11A:fz2 11B:"* ]] && break; sleep 0.1; done
  [[ "$(mux_map_of "$p2")" == "11A:fz2 11B:"* ]] || { echo "the second workspace's map is not its own: $(mux_map_of "$p2")" >&2; return 1; }
  [ "$(mux_map_of "$p1" | wc -w)" = 9 ] || { echo "the first workspace's map changed: $(mux_map_of "$p1")" >&2; return 1; }
  out_has 'FZ2-UP' "$BACKMUX_TEST_BIN" peek term2 || { echo "the second workspace does not show fz2" >&2; return 1; }
  "$BACKMUX_TEST_BIN" ps -q | xargs -r "$BACKMUX_TEST_BIN" kill >/dev/null 2>&1 || true
}

register_bus_tests() {
  run_test "the bus: the first workspace holds it, a later one connects, and takes it when the first exits" test_bus_primary_and_succession
  run_test "one map: a second workspace's panes go to a zone of its own; it cannot show the first one's zone; after a handover it shows it and connects" test_bus_one_map
  run_test "one map: backmux swap from outside asks the primary; each process moves to the workspace that shows its new zone" test_bus_swap_across_workspaces
  run_test "one map: with a pane in every zone, a new workspace keeps a map of its own" test_bus_every_zone_in_use
}
