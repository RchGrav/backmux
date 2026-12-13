# tests/test_attach.sh - where an attach or launch from the Record Manager
# puts its pane (docs/map-spec.md, section 8): the active pane's place, the
# rest of several tagged rows where a new pane goes, and with no pane
# on screen the window on screen. Sourced by test_backmux.sh, which
# registers these with run_test; it uses the helpers of test_backmux.sh
# (start_term, pick_pane, add_pane, mux_slots, wait_mouse), test_screen.sh
# (mux_viewport) and test_map.sh (slot_name, wait_slots, panel_rows,
# open_windows_panel, screen_pos_last). Why a file of its own: the 500-line
# rule (AGENTS.md).

# An attach takes the active pane's place: a shell waiting at its prompt
# there is ended (its record stays), a running pane is detached and runs
# on, and a process already on the screen trades places with the pane.
test_attach_takes_the_active_pane_place() {
  local shell n i
  for n in ta tb tc; do "$BACKMUX_TEST_BIN" detach --name "$n" -- sh -c "echo $n-UP; exec cat" "mark-$n" >/dev/null || return 1; done
  start_term term ta 120 30 || return 1
  "$BACKMUX_TEST_BIN" send term -k C-Space -k Enter || return 1
  for i in $(seq 1 50); do [ -n "$(slot_name 11D)" ] && break; sleep 0.1; done
  shell=$(slot_name 11D)
  [ -n "$shell" ] || { echo "Ctrl-Space Enter opened no terminal: $(mux_slots)" >&2; return 1; }
  "$BACKMUX_TEST_BIN" wait term --idle 300 --timeout 3000 >/dev/null 2>&1 || true
  # into the new pane's shell: ended, and its record kept
  pick_pane term mark-tb || return 1
  wait_slots "11A:ta 11D:tb " || return 1
  for i in $(seq 1 30); do out_has "Running .* $shell\$" "$BACKMUX_TEST_BIN" list || break; sleep 0.1; done
  if out_has "Running .* $shell\$" "$BACKMUX_TEST_BIN" list; then echo "the shell taken over still runs" >&2; return 1; fi
  "$BACKMUX_TEST_BIN" inspect "$shell" >/dev/null 2>&1 || { echo "the shell's record is gone" >&2; return 1; }
  # onto a running pane: it is detached and runs on
  pick_pane term mark-tc || return 1
  wait_slots "11A:ta 11D:tc " || return 1
  out_has 'Running .* tb$' "$BACKMUX_TEST_BIN" list || { echo "the detached pane's process stopped" >&2; return 1; }
  # a process already on the screen: the two trade places
  pick_pane term mark-ta || return 1
  wait_slots "11A:tc 11D:ta " || return 1
  out_has 'Running .* tc$' "$BACKMUX_TEST_BIN" list || return 1
  "$BACKMUX_TEST_BIN" end ta tb tc term "$shell" >/dev/null 2>&1 || true
}

# Enter on several tagged rows: the first takes the active pane's place,
# the rest go where a new pane goes, so none detaches another.
test_tagged_rows_open_beside_each_other() {
  local i n
  for n in ua ub uc; do "$BACKMUX_TEST_BIN" detach --name "$n" -- sh -c "echo $n-UP; exec cat" "mark-$n" >/dev/null || return 1; done
  start_term term ua 120 30 || return 1
  "$BACKMUX_TEST_BIN" send term -k C-Space -k Enter || return 1
  for i in $(seq 1 50); do [ -n "$(slot_name 11D)" ] && break; sleep 0.1; done
  "$BACKMUX_TEST_BIN" wait term --idle 300 --timeout 3000 >/dev/null 2>&1 || true
  "$BACKMUX_TEST_BIN" send term -k C-Space -k r || return 1
  "$BACKMUX_TEST_BIN" wait term --match 'Record Manager' --timeout 5000 >/dev/null || return 1
  for n in ub uc; do
    "$BACKMUX_TEST_BIN" send term -k Up -k Up -k Up -k Up -k Up -k Up -k Up -k Up -k Up -k Up -k Up -k Up || return 1
    for i in $(seq 1 24); do
      "$BACKMUX_TEST_BIN" wait term --idle 200 --timeout 2000 >/dev/null 2>&1 || true
      "$BACKMUX_TEST_BIN" peek term | grep -q "mark-$n" && break
      "$BACKMUX_TEST_BIN" send term -k Down || return 1
    done
    "$BACKMUX_TEST_BIN" peek term | grep -q "mark-$n" || { echo "the Record Manager never showed mark-$n" >&2; return 1; }
    "$BACKMUX_TEST_BIN" send term ' ' || return 1
  done
  "$BACKMUX_TEST_BIN" wait term --match '2 tagged' --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term -k Enter || return 1
  wait_gone term 'Record Manager' || return 1
  for i in $(seq 1 50); do mux_slots | grep -Eq '^11A:ua 11B:u[bc] 11D:u[bc] $' && break; sleep 0.1; done
  mux_slots | grep -Eq '^11A:ua 11B:u[bc] 11D:u[bc] $' || { echo "tagged rows: $(mux_slots)" >&2; return 1; }
  [ "$(slot_name 11B)" != "$(slot_name 11D)" ] || return 1
  "$BACKMUX_TEST_BIN" end ua ub uc term >/dev/null 2>&1 || true
}

# With no pane on screen (an empty window shown from the windows panel), an
# attach goes into that window, and the active pane, out of sight, stays.
test_attach_into_the_window_on_screen() {
  local i ac ar shell
  "$BACKMUX_TEST_BIN" detach --name ewone -- sh -c 'echo EWONE-UP; exec cat' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" detach --name ewtwo -- sh -c 'echo EWTWO-UP; exec cat' mark-ewtwo >/dev/null || return 1
  start_term term ewone 120 30 || return 1
  "$BACKMUX_TEST_BIN" send term -k C-Space -k Enter || return 1 # the terminal starts with a second pane
  for i in $(seq 1 50); do [ -n "$(slot_name 11D)" ] && break; sleep 0.1; done
  shell=$(slot_name 11D)
  wait_mouse term || return 1
  open_windows_panel term 30 || return 1
  for i in $(seq 1 30); do panel_rows term | grep -q ewone && break; sleep 0.1; done
  read -r ac ar < <(screen_pos_last term ewone) || { echo "the windows panel did not open" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  # window 2, 16 columns right of window 1's quad A
  "$BACKMUX_TEST_BIN" send term --mouse "click,$((ac + 16)),$((ar - 1))" || return 1
  [ "$(mux_viewport)" = "0 0" ] || return 1
  "$BACKMUX_TEST_BIN" send term -k Enter || return 1
  for i in $(seq 1 30); do [ "$(mux_viewport)" = "2 0" ] && break; sleep 0.1; done
  [ "$(mux_viewport)" = "2 0" ] || { echo "Enter on empty window 2 did not show it: $(mux_viewport)" >&2; return 1; }
  pick_pane term mark-ewtwo || return 1
  wait_slots "11A:ewone 11D:$shell 12A:ewtwo " || { echo "the attach did not go into window 2 on screen" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  [ "$(mux_viewport)" = "2 0" ] || { echo "the screen left window 2: $(mux_viewport)" >&2; return 1; }
  "$BACKMUX_TEST_BIN" end ewone ewtwo term "$shell" >/dev/null 2>&1 || true
}

# Attaching repaints the live screen rather than replaying bytes.
test_attach_repaints_live_screen() {
  "$BACKMUX_TEST_BIN" -dt --name painted -- /bin/sh -c 'printf "first\nsecond\033[1;1Hover"; sleep 30' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait painted --match over --timeout 5000 || return 1
  ( sleep 1.5; "$BACKMUX_TEST_BIN" end painted >/dev/null 2>&1 ) &
  "$BACKMUX_TEST_BIN" attach painted </dev/null >"$TEST_ROOT/attach.out" 2>&1 || true
  wait
  grep -a -q 'overt' "$TEST_ROOT/attach.out" || { od -c "$TEST_ROOT/attach.out" | head -20 >&2; return 1; }
  "$BACKMUX_TEST_BIN" end painted >/dev/null 2>&1 || true
}
