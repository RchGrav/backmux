# tests/test_end.sh - ending a pane's process from the workspace (the
# prefix then k, or the x at the right end of its name bar): a shell waiting
# at its prompt ends at once; anything else asks "End NAME? y/n" first.
# Sourced by test_backmux.sh, which registers these with run_test; it uses
# the helpers of test_backmux.sh (start_term, mux_slots, out_has,
# wait_gone) and test_map.sh (slot_name, wait_slots). Why a file of its
# own: the 500-line rule (AGENTS.md).

# The x of the first pane in the top row: its column, counted from 0.
first_close_col() {
  "$BACKMUX_TEST_BIN" peek "$1" | head -1 | python3 -c 'import sys; print(sys.stdin.read().index("×"))'
}

test_end_a_pane() {
  local i shell c
  "$BACKMUX_TEST_BIN" detach --name ena -- sh -c 'echo ENA-UP; exec sleep 300' >/dev/null || return 1
  start_term term ena 120 30 || return 1
  "$BACKMUX_TEST_BIN" send term -k C-Space -k Enter || return 1
  for i in $(seq 1 50); do [ -n "$(slot_name 11D)" ] && break; sleep 0.1; done
  shell=$(slot_name 11D)
  [ -n "$shell" ] || { echo "Ctrl-Space Enter opened no terminal: $(mux_slots)" >&2; return 1; }
  "$BACKMUX_TEST_BIN" wait term --idle 300 --timeout 3000 >/dev/null 2>&1 || true
  # the new terminal's shell, waiting at its prompt: ended at once
  "$BACKMUX_TEST_BIN" send term -k C-Space -k k || return 1
  wait_slots "11A:ena " || { echo "Ctrl-Space k did not end the idle shell's pane" >&2; return 1; }
  for i in $(seq 1 50); do out_has "Running .* $shell\$" "$BACKMUX_TEST_BIN" list || break; sleep 0.1; done
  if out_has "Running .* $shell\$" "$BACKMUX_TEST_BIN" list; then echo "the idle shell still runs" >&2; return 1; fi
  # ena runs sleep: asked first, and n keeps it
  "$BACKMUX_TEST_BIN" send term -k C-Space -k k || return 1
  "$BACKMUX_TEST_BIN" wait term --match 'End ena? y/n' --timeout 5000 >/dev/null || { echo "ending a busy pane did not ask" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term n || return 1
  wait_gone term 'End ena? y/n' || return 1
  out_has 'Running .* ena$' "$BACKMUX_TEST_BIN" list || { echo "n ended ena" >&2; return 1; }
  # its x asks too, and a second click on it ends the process
  "$BACKMUX_TEST_BIN" send term -k C-Space -k Enter || return 1
  for i in $(seq 1 50); do [ -n "$(slot_name 11D)" ] && break; sleep 0.1; done
  shell=$(slot_name 11D)
  "$BACKMUX_TEST_BIN" wait term --idle 300 --timeout 3000 >/dev/null 2>&1 || true
  c=$(first_close_col term) || { echo "ena's name bar has no x" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term --mouse "click,$c,0" || return 1
  "$BACKMUX_TEST_BIN" wait term --match 'End ena? y/n' --timeout 5000 >/dev/null || { echo "the x did not ask before ending a busy pane" >&2; "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term --mouse "click,$c,0" || return 1
  wait_slots "11D:$shell " || { echo "a second click on the x did not end ena's pane" >&2; return 1; }
  for i in $(seq 1 80); do out_has 'Running .* ena$' "$BACKMUX_TEST_BIN" list || break; sleep 0.1; done
  if out_has 'Running .* ena$' "$BACKMUX_TEST_BIN" list; then echo "ena still runs after the x" >&2; return 1; fi
  "$BACKMUX_TEST_BIN" end term "$shell" >/dev/null 2>&1 || true
}
