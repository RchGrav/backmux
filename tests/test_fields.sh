# tests/test_fields.sh - text fields in the terminal: the keys every field
# takes (src/console/mux_field.c), in a pane's name, the Record Manager's
# edit form and filter, and a new layout's name. Sourced by test_backmux.sh,
# which registers these with run_test; its helpers (start_term, pick_pane,
# wait_gone, out_has) are used here. Why a file of its own: the 500-line
# rule (AGENTS.md).

# The terminal cursor's column on terminal $1.
cursor_col() {
  "$BACKMUX_TEST_BIN" screenshot "$1" --json | python3 -c 'import json, sys; print(json.load(sys.stdin)["cursor"]["col"])'
}

# Fields are edited in place: Home, End, Left, Ctrl-Left, Delete and
# Backspace move and delete at the cursor, text goes in at the cursor, and
# the terminal's cursor is drawn there.
test_fields_edit_in_place() {
  local i c0 c1
  for i in 1 2; do "$BACKMUX_TEST_BIN" detach --name "fld$i" -- sh -c "echo FLD$i-UP; exec cat" "mark-fld$i" >/dev/null || return 1; done
  start_term fterm fld1 100 24 || return 1
  pick_pane fterm mark-fld2 || return 1
  # fld2 is the active pane; its name shows as it is until a key edits it
  "$BACKMUX_TEST_BIN" send fterm -k C-Space -k n || return 1
  "$BACKMUX_TEST_BIN" wait fterm --regex ' Rename .*┥ fld2 ' --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" screenshot fterm >&2; return 1; }
  c1=$(cursor_col fterm) || return 1
  "$BACKMUX_TEST_BIN" send fterm -k Home || return 1
  for i in $(seq 1 30); do c0=$(cursor_col fterm) && [ "$c0" = $((c1 - 4)) ] && break; sleep 0.1; done
  [ "$c0" = $((c1 - 4)) ] || { echo "Home did not put the cursor at the start of the name: $c1 then $c0" >&2; "$BACKMUX_TEST_BIN" screenshot fterm >&2; return 1; }
  # Home kept the name: a then goes before it
  "$BACKMUX_TEST_BIN" send fterm --text a || return 1
  "$BACKMUX_TEST_BIN" wait fterm --match '┥ afld2 ' --timeout 5000 >/dev/null || { echo "text typed after Home did not go in at the start" >&2; "$BACKMUX_TEST_BIN" screenshot fterm >&2; return 1; }
  # afld2 -> End, Backspace: afld -> Left, Left, Delete: afd -> Ctrl-Left: the start -> z: zafd
  "$BACKMUX_TEST_BIN" send fterm -k End -k Backspace -k Left -k Left -k Delete -k C-Left --text z || return 1
  "$BACKMUX_TEST_BIN" wait fterm --match '┥ zafd ' --timeout 5000 >/dev/null || { echo "the name was not edited in place" >&2; "$BACKMUX_TEST_BIN" screenshot fterm >&2; return 1; }
  "$BACKMUX_TEST_BIN" send fterm -k Enter || return 1
  for i in $(seq 1 30); do out_has 'Running .* zafd$' "$BACKMUX_TEST_BIN" list && break; sleep 0.1; done
  out_has 'Running .* zafd$' "$BACKMUX_TEST_BIN" list || { echo "the edited name was not saved" >&2; "$BACKMUX_TEST_BIN" screenshot fterm >&2; return 1; }
  # the process record page, on the active pane's row: Esc closes it unsaved
  "$BACKMUX_TEST_BIN" send fterm -k C-Space -k r || return 1
  "$BACKMUX_TEST_BIN" wait fterm --match 'Record Manager' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send fterm --text e || return 1
  "$BACKMUX_TEST_BIN" wait fterm --match 'Edit process record: zafd' --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" screenshot fterm >&2; return 1; }
  "$BACKMUX_TEST_BIN" send fterm -k Home --text q || return 1
  "$BACKMUX_TEST_BIN" wait fterm --match 'qzafd' --timeout 5000 >/dev/null || { echo "the page's field was not edited in place" >&2; "$BACKMUX_TEST_BIN" screenshot fterm >&2; return 1; }
  "$BACKMUX_TEST_BIN" send fterm -k Escape || return 1
  wait_gone fterm 'Edit process record' || return 1
  # the filter: zd, Left, af -> zafd
  "$BACKMUX_TEST_BIN" send fterm --text /zd -k Left --text af || return 1
  "$BACKMUX_TEST_BIN" wait fterm --match 'filter zafd' --timeout 5000 >/dev/null || { echo "the filter was not edited in place" >&2; "$BACKMUX_TEST_BIN" screenshot fterm >&2; return 1; }
  "$BACKMUX_TEST_BIN" send fterm -k Escape || return 1
  wait_gone fterm 'filter zafd' || return 1
  "$BACKMUX_TEST_BIN" send fterm -k Escape || return 1
  wait_gone fterm 'Record Manager' || return 1
  # a new layout's name in the Record Manager
  "$BACKMUX_TEST_BIN" send fterm -k C-Space --text S || return 1
  "$BACKMUX_TEST_BIN" wait fterm --match 'Layout name' --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" screenshot fterm >&2; return 1; }
  "$BACKMUX_TEST_BIN" send fterm --text lay -k Home --text fld- -k End --text outx -k Backspace || return 1
  "$BACKMUX_TEST_BIN" wait fterm --match 'Layout name fld-layout' --timeout 5000 >/dev/null || { echo "the layout name was not edited in place" >&2; "$BACKMUX_TEST_BIN" screenshot fterm >&2; return 1; }
  "$BACKMUX_TEST_BIN" send fterm -k Enter || return 1
  for i in $(seq 1 30); do [ -f "$HOME/.config/backmux/layouts/fld-layout" ] && break; sleep 0.1; done
  [ -f "$HOME/.config/backmux/layouts/fld-layout" ] || { echo "the layout was not saved under the edited name" >&2; "$BACKMUX_TEST_BIN" screenshot fterm >&2; return 1; }
  "$BACKMUX_TEST_BIN" layout rm fld-layout >/dev/null 2>&1 || return 1
  "$BACKMUX_TEST_BIN" end fld1 zafd fterm >/dev/null 2>&1 || true
}
