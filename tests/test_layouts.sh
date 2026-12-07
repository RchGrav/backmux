# tests/test_layouts.sh - named layouts in the workspace: save, load, the
# default that backmux shell opens with, and the layout rows of the Record
# Manager. Sourced by test_backmux.sh, which registers these with run_test;
# its helpers (start_term, pick_pane, arrange_panes, mux_slots, wait_gone,
# screen_pos) are used here. Why a file of its own: the 500-line rule
# (AGENTS.md) - new tests go in files by area.

# Opens the Record Manager on terminal $1, filtered to the layout named
# work, waits for the text $2, and closes it.
layout_row_shows() {
  "$BACKMUX_TEST_BIN" send "$1" -k C-Space -k r || return 1
  "$BACKMUX_TEST_BIN" wait "$1" --match 'Record Manager' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send "$1" '/work' -k Enter || return 1
  "$BACKMUX_TEST_BIN" wait "$1" --match "$2" --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" peek "$1" >&2; return 1; }
  # one Esc clears the filter and the next closes; sent together they would
  # arrive as one sequence
  "$BACKMUX_TEST_BIN" send "$1" -k Escape || return 1
  wait_gone "$1" 'filter work' || return 1
  "$BACKMUX_TEST_BIN" send "$1" -k Escape || return 1
  wait_gone "$1" 'Record Manager'
}

# Layouts: save keeps the base by name; after panes move, load puts them
# back. Loading never ends anything: a pane not in the layout is let go and
# runs on, and an ended member is started again. The layout's row in the
# Record Manager says the screen changed once panes moved. backmux shell
# opens with the default layout, its own shell joining it.
test_layouts_save_load_default() {
  local i f c r
  for i in 1 2 3; do "$BACKMUX_TEST_BIN" detach --name "y$i" -- sh -c "echo Y$i-UP; exec cat" "mark-y$i" >/dev/null && "$BACKMUX_TEST_BIN" save "y$i" >/dev/null || return 1; done
  start_term term y1 120 30 || return 1
  add_pane term mark-y2 Enter || return 1
  add_pane term mark-y3 Enter || return 1
  arrange_panes term y2 w1B y3 w1C || return 1
  "$BACKMUX_TEST_BIN" layout save work 2>/dev/null || return 1
  f="$HOME/.config/backmux/layouts/work"
  grep -Eq '^session 11A [0-9a-f]{12} y1$' "$f" || { echo "the layout does not hold y1 at 1A" >&2; cat "$f" >&2; return 1; }
  out_has '^ *1 *3 .* work$' "$BACKMUX_TEST_BIN" layout list || return 1
  # the prefix then s saves the screen into the slot, what backmux opens
  # with; the layout's row in the Record Manager says whether the screen
  # has changed since the layout was saved or loaded
  "$BACKMUX_TEST_BIN" send term -k C-Space -k s || return 1
  for i in $(seq 1 50); do [ -f "$HOME/.config/backmux/slot" ] && break; sleep 0.1; done
  [ -f "$HOME/.config/backmux/slot" ] || { echo "s did not write the slot" >&2; return 1; }
  layout_row_shows term 'On screen: work  ' || { echo "the layout is not shown on screen and unchanged after it was saved" >&2; return 1; }
  "$BACKMUX_TEST_BIN" swap y1 y3 2>/dev/null || return 1
  layout_row_shows term 'On screen: work, changed since it was saved' || { echo "the layout is not shown changed after panes moved" >&2; return 1; }
  # a pane not in the layout, and a member that ends
  "$BACKMUX_TEST_BIN" detach --name extra -- sh -c 'echo EXTRA-UP; exec cat' mark-extra >/dev/null || return 1
  add_pane term mark-extra Enter || return 1
  "$BACKMUX_TEST_BIN" end y2 >/dev/null 2>&1 || return 1
  for i in $(seq 1 30); do mux_slots | grep -q 'y2' || break; sleep 0.1; done
  "$BACKMUX_TEST_BIN" layout load work 2>/dev/null || { echo "load failed" >&2; return 1; }
  for i in $(seq 1 50); do [ "$(mux_slots)" = "11A:y1 11B:y2 11C:y3 " ] && break; sleep 0.1; done
  [ "$(mux_slots)" = "11A:y1 11B:y2 11C:y3 " ] || { echo "load did not put the panes back: $(mux_slots)" >&2; return 1; }
  out_has 'Running .* extra$' "$BACKMUX_TEST_BIN" list || { echo "the pane not in the layout stopped" >&2; return 1; }
  out_has 'Running .* y2$' "$BACKMUX_TEST_BIN" list || { echo "the ended member was not started again" >&2; return 1; }
  layout_row_shows term 'On screen: work  ' || { echo "the layout is shown changed right after it was loaded" >&2; return 1; }
  # the default, and backmux shell opening with it
  "$BACKMUX_TEST_BIN" layout default work 2>/dev/null || return 1
  [ "$("$BACKMUX_TEST_BIN" layout default)" = work ] || return 1
  "$BACKMUX_TEST_BIN" end term >/dev/null 2>&1 || true
  for i in $(seq 1 30); do [ -z "$(mux_slots)" ] && break; sleep 0.1; done
  "$BACKMUX_TEST_BIN" -dt --size 120 30 --name sterm -- "$BACKMUX_TEST_REAL_BIN" shell --name myshell /bin/sh </dev/null >/dev/null || return 1
  for i in $(seq 1 50); do mux_slots | grep -q 'myshell' && break; sleep 0.1; done
  mux_slots | grep -Eq '^11A:y1 11B:y2 11C:y3 12A:myshell $' || { echo "the shell did not open with its layout: $(mux_slots)" >&2; "$BACKMUX_TEST_BIN" peek sterm >&2; return 1; }
  # Records on the bar opens the Record Manager; the wheel steps down to the
  # layout, after the records; a second click on Records closes it
  read -r c r < <(screen_pos sterm ' Records ') || { "$BACKMUX_TEST_BIN" peek sterm >&2; return 1; }
  "$BACKMUX_TEST_BIN" send sterm --mouse "click,$((c + 2)),$r" || return 1
  "$BACKMUX_TEST_BIN" wait sterm --match 'Record Manager' --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" peek sterm >&2; return 1; }
  for i in $(seq 1 12); do "$BACKMUX_TEST_BIN" send sterm --mouse 'scroll-down,60,12' || return 1; done
  "$BACKMUX_TEST_BIN" wait sterm --match 'Saved layout, opens with backmux shell' --timeout 5000 >/dev/null || { echo "the wheel did not reach the layout" >&2; "$BACKMUX_TEST_BIN" peek sterm >&2; return 1; }
  "$BACKMUX_TEST_BIN" send sterm --mouse "click,$((c + 2)),$r" || return 1
  wait_gone sterm 'Record Manager' || { echo "a second click on Records did not close the Record Manager" >&2; return 1; }
  # a press outside the Record Manager (100 columns wide, centered) closes it
  "$BACKMUX_TEST_BIN" send sterm --mouse "click,$((c + 2)),$r" || return 1
  "$BACKMUX_TEST_BIN" wait sterm --match 'Record Manager' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send sterm --mouse 'click,3,5' || return 1
  wait_gone sterm 'Record Manager' || { echo "a press outside did not close the Record Manager" >&2; return 1; }
  # the prefix then s saves this screen (myshell too) as what backmux shell
  # opens with: work no longer does, and nothing says it does
  "$BACKMUX_TEST_BIN" send sterm -k C-Space -k s || return 1
  for i in $(seq 1 50); do grep -q myshell "$HOME/.config/backmux/slot" && break; sleep 0.1; done
  ! "$BACKMUX_TEST_BIN" layout default >/dev/null || { echo "layout default still names work after s" >&2; return 1; }
  out_has '^ *1 *3 .* No  *work$' "$BACKMUX_TEST_BIN" layout list || { echo "layout list still marks work the default after s" >&2; "$BACKMUX_TEST_BIN" layout list >&2; return 1; }
  layout_row_shows sterm 'Saved layout   ' || { echo "work's row still says it opens with backmux shell after s" >&2; return 1; }
  "$BACKMUX_TEST_BIN" layout rm work 2>/dev/null || return 1
  [ ! -e "$f" ] || return 1
  "$BACKMUX_TEST_BIN" end y1 y2 y3 extra myshell sterm >/dev/null 2>&1 || true
}
