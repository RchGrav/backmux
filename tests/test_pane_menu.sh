# tests/test_pane_menu.sh - the map panels' mouse actions (docs/map-spec.md,
# section 10): a double click on a window in Terminal zones opens the
# Window Panel, and a right click on a pane in the Window Panel opens its
# menu (Zoom, Info, Edit, Save, Detach, Kill). Sourced by test_backmux.sh;
# its helpers (start_term, add_pane, mux_slots, wait_gone, screen_pos,
# wait_mouse) and test_map.sh's (wait_slots, screen_pos_last, wait_zone_panel,
# zone_cell, open_windows_panel) are used here.

# A right click on NAME in the Window Panel, then until its menu shows.
pane_menu() {
  local c r
  read -r c r < <(screen_pos_last "$1" "$2") || { echo "$2 is not in the Window Panel" >&2; "$BACKMUX_TEST_BIN" screenshot "$1" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send "$1" --mouse "click,$c,$r,3" || return 1
  "$BACKMUX_TEST_BIN" wait "$1" --match '│ Detach' --timeout 5000 >/dev/null || { echo "no menu for $2" >&2; "$BACKMUX_TEST_BIN" screenshot "$1" >&2; return 1; }
}

# A double click opens the Window Panel without moving the window.
test_zone_panel_double_click() {
  local i x y zc zr
  "$BACKMUX_TEST_BIN" detach --name dc -- sh -c 'echo DC-UP; exec cat' >/dev/null || return 1
  start_term term dc 120 30 || return 1
  "$BACKMUX_TEST_BIN" send term -k C-Space -k Enter || return 1 # a second pane: the terminal reports the mouse
  for i in $(seq 1 50); do [ -n "$(slot_name 11D)" ] && break; sleep 0.1; done
  wait_mouse term || return 1
  "$BACKMUX_TEST_BIN" send term -k C-Space -k t || return 1
  read -r zc zr < <(wait_zone_panel term) || return 1
  read -r x y < <(zone_cell 1 3 "$zc" "$zr")
  "$BACKMUX_TEST_BIN" send term --mouse "click,$x,$y" || return 1
  sleep 0.6
  "$BACKMUX_TEST_BIN" send term --mouse "click,$x,$y" || return 1
  sleep 0.5
  ! out_has 'Window Panel' "$BACKMUX_TEST_BIN" screenshot term || { echo "two slow clicks opened the Window Panel" >&2; return 1; }
  read -r x y < <(zone_cell 1 2 "$zc" "$zr")
  "$BACKMUX_TEST_BIN" send term --mouse "click,$x,$y" --mouse "click,$x,$y" || return 1
  "$BACKMUX_TEST_BIN" wait term --match 'Window Panel' --timeout 5000 >/dev/null || { echo "a double click did not open the Window Panel" >&2; "$BACKMUX_TEST_BIN" screenshot term >&2; return 1; }
  [ "$(mux_viewport)" = "0 0" ] || { echo "double click moved the window" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term -k Enter || return 1
  "$BACKMUX_TEST_BIN" wait term --idle 150 --timeout 5000 || return 1
  [ "$(mux_viewport)" = "2 0" ] || return 1
  "$BACKMUX_TEST_BIN" end dc term "$(slot_name 11B)" >/dev/null 2>&1 || true
}

# The menu, for each item, on panes that are not the active one.
test_windows_panel_menu() {
  local i c r
  "$BACKMUX_TEST_BIN" detach --name pma -- sh -c 'echo PMA-UP; exec cat' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" detach --name pmb -- sh -c 'echo PMB-UP; exec cat' mark-pmb >/dev/null || return 1
  "$BACKMUX_TEST_BIN" detach --name pmc -- sh -c 'echo PMC-UP; exec cat' mark-pmc >/dev/null || return 1
  start_term term pma 120 30 || return 1
  add_pane term mark-pmb w1B || return 1
  add_pane term mark-pmc w1D || return 1
  wait_slots "11A:pma 11B:pmb 11D:pmc " || return 1
  "$BACKMUX_TEST_BIN" send term --mouse "click,10,3" || return 1 # pma active
  wait_mouse term || return 1
  open_windows_panel term 30 || return 1
  "$BACKMUX_TEST_BIN" wait term --match 'Window Panel' --timeout 5000 >/dev/null || return 1
  # Esc closes it; nothing changes
  pane_menu term pmb || return 1
  "$BACKMUX_TEST_BIN" send term -k Escape || return 1
  wait_gone term '│ Detach' || return 1
  # Zoom, clicked: pmb alone on the screen; on the zoomed pane, Zoom off
  pane_menu term pmb || return 1
  read -r c r < <(screen_pos term '│ Zoom') || return 1
  "$BACKMUX_TEST_BIN" send term --mouse "click,$((c + 3)),$r" || return 1
  "$BACKMUX_TEST_BIN" wait term --match ' ZOOM ' --timeout 5000 >/dev/null || { echo "Zoom did not zoom" >&2; "$BACKMUX_TEST_BIN" screenshot term >&2; return 1; }
  pane_menu term pmb || return 1
  out_has '│ Zoom off' "$BACKMUX_TEST_BIN" screenshot term || { echo "no Zoom off on the zoomed pane" >&2; "$BACKMUX_TEST_BIN" screenshot term >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term -k Enter || return 1
  wait_gone term ' ZOOM ' || return 1
  # Info: the Record Manager, on pmb's row; Edit: its form
  pane_menu term pmb || return 1
  "$BACKMUX_TEST_BIN" send term i || return 1
  "$BACKMUX_TEST_BIN" wait term --match 'Record Manager' --timeout 5000 >/dev/null || { echo "Info did not open the Record Manager" >&2; "$BACKMUX_TEST_BIN" screenshot term >&2; return 1; }
  "$BACKMUX_TEST_BIN" wait term --regex 'pmb.*PMB|mark-pmb' --timeout 5000 >/dev/null || { echo "the Record Manager is not on pmb" >&2; "$BACKMUX_TEST_BIN" screenshot term >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term -k Escape || return 1
  wait_gone term 'Record Manager' || return 1
  "$BACKMUX_TEST_BIN" wait term --match 'Window Panel' --timeout 5000 >/dev/null || return 1
  pane_menu term pmb || return 1
  "$BACKMUX_TEST_BIN" send term e || return 1
  "$BACKMUX_TEST_BIN" wait term --match 'Working folder' --timeout 5000 >/dev/null || { echo "Edit did not open the form" >&2; "$BACKMUX_TEST_BIN" screenshot term >&2; return 1; }
  "$BACKMUX_TEST_BIN" wait term --match 'mark-pmb' --timeout 5000 >/dev/null || { echo "the form is not pmb's" >&2; "$BACKMUX_TEST_BIN" screenshot term >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term -k Escape || return 1
  sleep 0.3
  "$BACKMUX_TEST_BIN" send term -k Escape || return 1
  wait_gone term 'Record Manager' || return 1
  "$BACKMUX_TEST_BIN" wait term --match 'Window Panel' --timeout 5000 >/dev/null || return 1
  # Save: the name is asked on pmb's name bar
  pane_menu term pmb || return 1
  "$BACKMUX_TEST_BIN" send term s || return 1
  "$BACKMUX_TEST_BIN" wait term --match ' Save as ' --timeout 5000 >/dev/null || { echo "Save did not ask for a name" >&2; "$BACKMUX_TEST_BIN" screenshot term >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term -k Escape || return 1
  wait_gone term ' Save as ' || return 1
  # Kill: pmc leaves and is killed at once; Detach: pmb leaves and runs on
  pane_menu term pmc || return 1
  "$BACKMUX_TEST_BIN" send term k || return 1
  wait_slots "11A:pma 11B:pmb " || return 1
  for i in $(seq 1 30); do "$BACKMUX_TEST_BIN" ps -a 2>/dev/null | grep -q 'Exited (137).*pmc' && break; sleep 0.1; done
  "$BACKMUX_TEST_BIN" ps -a 2>/dev/null | grep -q 'Exited (137).*pmc' || { echo "Kill did not kill pmc" >&2; "$BACKMUX_TEST_BIN" ps -a >&2; return 1; }
  pane_menu term pmb || return 1
  "$BACKMUX_TEST_BIN" send term d || return 1
  wait_slots "11A:pma " || return 1
  "$BACKMUX_TEST_BIN" ps 2>/dev/null | grep -q 'Up .*pmb' || { echo "Detach ended pmb" >&2; "$BACKMUX_TEST_BIN" ps -a >&2; return 1; }
  "$BACKMUX_TEST_BIN" end pma pmb term >/dev/null 2>&1 || true
}

register_pane_menu_tests() {
  run_test "Terminal zones: a double click opens the Window Panel without panning" test_zone_panel_double_click
  run_test "the Window Panel: a right click on a pane opens its menu: Zoom, Info, Edit, Save, Detach, Kill" test_windows_panel_menu
}

if [ "${BASH_SOURCE[0]}" = "$0" ]; then
  BACKMUX_TEST_ONLY='^(test_zone_panel_double_click|test_windows_panel_menu) ' exec bash "$(dirname "$0")/test_backmux.sh" "$@"
fi
