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

register_bus_tests() {
  run_test "the bus: the first workspace holds it, a later one connects, and takes it when the first exits" test_bus_primary_and_succession
}
