# tests/test_pane_open.sh - backmux NAME typed in a pane that a terminal
# shows (runtime/pane_open.c, console/mux_open.c): NAME opens in a new pane,
# never the pane it was typed in, and that pane becomes the active one; when
# it ends, the focus goes back to the pane it was typed in. Sourced by
# test_backmux.sh; its helpers (mux_slots, record_path, wait_screen) are
# used here.

# A terminal whose one pane is the shell myshell.
start_shell_workspace() {
  local i
  "$BACKMUX_TEST_BIN" -dt --size 120 30 --name term -- "$BACKMUX_TEST_REAL_BIN" shell --name myshell /bin/sh </dev/null >/dev/null || return 1
  for i in $(seq 1 80); do mux_slots | grep -q myshell && break; sleep 0.1; done
  mux_slots | grep -q myshell || { echo "the terminal did not start" >&2; return 1; }
  wait_screen term '┤ myshell ├' || return 1
  put_chat_away term # chat covers the panes on the right
}

# Types backmux WORDS into the shell myshell.
type_backmux() {
  "$BACKMUX_TEST_BIN" send term --text "'$BACKMUX_TEST_REAL_BIN' $*" -k Enter
}

# The name of the one pane that is not myshell, once there is one.
other_pane() {
  local i n
  for i in $(seq 1 150); do
    n=$(mux_slots | tr ' ' '\n' | grep -v ':myshell$' | grep : | head -1 | cut -d: -f2)
    [ -n "$n" ] && { echo "$n"; return 0; }
    sleep 0.1
  done
  echo "no pane opened beside myshell: $(mux_slots)" >&2
  return 1
}

# A program, a running record and an ended record each open in a new pane,
# in the shell's folder; the shell keeps its own pane; each ends back on it.
test_pane_open_program_and_record() {
  local d="$TEST_ROOT/po dir" n
  mkdir -p "$d" || return 1
  "$BACKMUX_TEST_BIN" detach --name porec -- sh -c 'echo POREC-UP; exec cat' >/dev/null || return 1
  start_shell_workspace || return 1
  "$BACKMUX_TEST_BIN" send term --text "cd '$d'" -k Enter || return 1
  type_backmux "--name pw sh -c 'echo PW-UP; pwd; exec cat'" || return 1
  wait_screen term '┤ pw ├' || return 1
  wait_screen pw "$d" || { echo "pw did not start in the shell's folder" >&2; return 1; }
  mux_slots | grep -q '11A:myshell' || { echo "the shell lost its pane: $(mux_slots)" >&2; return 1; }
  "$BACKMUX_TEST_BIN" end pw >/dev/null || return 1
  wait_screen term '┤ myshell ├' || { echo "the focus did not go back to the shell" >&2; return 1; }
  # a running record: shown in a new pane
  type_backmux porec || return 1
  wait_screen term '┤ porec ├' || return 1
  wait_screen term 'POREC-UP' || return 1
  "$BACKMUX_TEST_BIN" end porec >/dev/null || return 1
  wait_screen term '┤ myshell ├' || return 1
  record_ended_soon "$("$BACKMUX_TEST_BIN" inspect --format '{{.Id}}' porec)" || return 1
  # an ended record: launched, then shown
  type_backmux porec || return 1
  wait_screen term '┤ porec ├' || return 1
  n=$("$BACKMUX_TEST_BIN" inspect --format '{{.State.Status}}' porec)
  [ "$n" = running ] || { echo "porec was not launched again: $n" >&2; return 1; }
  "$BACKMUX_TEST_BIN" end porec term myshell >/dev/null 2>&1 || true
}

# A machine by the start of its name: a terminal there, in a new pane. A
# program wins over a machine of its name: cat runs here.
test_pane_open_machine() {
  local there="$TEST_ROOT/box-home" n id
  mkdir -p "$there" || return 1
  "$BACKMUX_TEST_BIN" remote add box -- env HOME="$there" PATH=/usr/bin:/bin sh -c >/dev/null || return 1
  "$BACKMUX_TEST_BIN" remote add cat -- env HOME="$there" PATH=/usr/bin:/bin sh -c >/dev/null || return 1
  start_shell_workspace || return 1
  type_backmux bo || return 1
  n=$(other_pane) || return 1
  id=$("$BACKMUX_TEST_BIN" inspect --format '{{.Id}}' "$n") || return 1
  grep -q '"host": "box"' "$(record_path "$id")" || { echo "$n does not run on box" >&2; cat "$(record_path "$id")" >&2; return 1; }
  wait_screen term "┤ $n ├" || return 1
  "$BACKMUX_TEST_BIN" end "$n" >/dev/null || return 1
  wait_screen term '┤ myshell ├' || return 1
  type_backmux cat || return 1
  n=$(other_pane) || return 1
  id=$("$BACKMUX_TEST_BIN" inspect --format '{{.Id}}' "$n") || return 1
  ! grep -q '"host"' "$(record_path "$id")" || { echo "cat went to the machine named cat" >&2; return 1; }
  "$BACKMUX_TEST_BIN" end "$n" term myshell >/dev/null 2>&1 || true
}

# Typed in a pane of a linked machine's process that the terminal here
# shows: a lone name of a process there, and a program, start on that
# machine (the program in that pane's folder) and open in new panes here;
# the pane typed in keeps its place. A linked process typed here opens in
# a new pane too, once its stream is up. The link helpers are
# test_link.sh's.
pane_open_linked_steps() {
  local d="$TEST_ROOT/there/po dir"
  mkdir -p "$d" || return 1
  actor_chown "$d"
  link_there -dt --name farsh -- /bin/sh >/dev/null || return 1
  link_there -dt --name porec2 -- sh -c 'echo POREC2-UP; exec cat' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" remote link there >/dev/null || return 1
  link_wait_file "$(link_store_here)/there.list" " porec2 " || return 1
  start_shell_workspace || return 1
  type_backmux farsh || return 1
  wait_screen term '┤ farsh@there ├' || return 1
  mux_slots | grep -q '11A:myshell' || { echo "farsh took the shell's pane: $(mux_slots)" >&2; return 1; }
  # in farsh, on the other machine
  "$BACKMUX_TEST_BIN" send term --text "cd '$d'" -k Enter || return 1
  "$BACKMUX_TEST_BIN" send term --text "'$BACKMUX_TEST_REAL_BIN' porec2" -k Enter || return 1
  wait_screen term '┤ porec2@there ├' || return 1
  wait_screen term 'POREC2-UP' || return 1
  link_there end porec2 >/dev/null || return 1
  for _ in $(seq 1 100); do mux_slots | grep -q ':porec2' || break; sleep 0.1; done
  ! mux_slots | grep -q ':porec2' || { echo "porec2's pane stayed: $(mux_slots)" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term --text "'$BACKMUX_TEST_REAL_BIN' --name po2 sh -c 'echo PO2-UP; pwd; exec cat'" -k Enter || return 1
  wait_screen term '┤ po2@there ├' || return 1
  wait_screen term "$d" || { echo "po2 did not start in farsh's folder" >&2; return 1; }
  mux_slots | grep -q ':farsh' || { echo "farsh lost its pane: $(mux_slots)" >&2; return 1; }
  link_there end po2 >/dev/null || return 1
}

test_pane_open_linked() {
  unix_sockets_only || return $?
  link_setup || return 1
  local rc=0
  pane_open_linked_steps || rc=$?
  "$BACKMUX_TEST_BIN" end term myshell >/dev/null 2>&1 || true
  link_cleanup
  return $rc
}

register_pane_open_tests() {
  run_test "backmux NAME in a pane: a program, a running and an ended record open in a new pane in the shell's folder; the focus goes back when it ends" test_pane_open_program_and_record
  run_test "backmux NAME in a pane: the start of a machine's name opens a terminal there; a program of a machine's name runs here" test_pane_open_machine
  run_test "backmux NAME in a pane of a linked machine's process: it starts on that machine, in that pane's folder, and opens in a new pane here" test_pane_open_linked
}
