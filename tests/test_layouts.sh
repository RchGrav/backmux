# tests/test_layouts.sh - layouts: one zone's panes by name, saved and
# loaded into the zone in view; autoload into a zone when the machine's
# first workspace starts; the layout rows of the Record Manager. Sourced by
# test_backmux.sh, which calls register_layout_tests; its helpers
# (start_term, add_pane, arrange_panes, mux_slots, wait_gone) are used here.
# Why a file of its own: the 500-line rule (AGENTS.md).

# Opens the Record Manager on terminal $1, filtered to the layout $3 (work
# when not given), on the Layouts tab (Shift-Tab twice from Running, past
# Remotes), and waits
# for the text $2. With $4 set it stays open; otherwise it closes.
layout_row_shows() {
  "$BACKMUX_TEST_BIN" send "$1" -k C-Space -k r || return 1
  "$BACKMUX_TEST_BIN" wait "$1" --match 'Record Manager' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send "$1" "/${3:-work}" -k Enter -k S-Tab -k S-Tab || return 1
  "$BACKMUX_TEST_BIN" wait "$1" --match "$2" --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" peek "$1" >&2; return 1; }
  [ -z "${4:-}" ] || return 0
  # one Esc clears the filter and the next closes; sent together they would
  # arrive as one sequence
  "$BACKMUX_TEST_BIN" send "$1" -k Escape || return 1
  wait_gone "$1" "filter ${3:-work}" || return 1
  "$BACKMUX_TEST_BIN" send "$1" -k Escape || return 1
  wait_gone "$1" 'Record Manager'
}

wait_slots() {
  local i
  for i in $(seq 1 80); do [ "$(mux_slots)" = "$1" ] && return 0; sleep 0.1; done
  echo "the map is not \"$1\": \"$(mux_slots)\"" >&2
  return 1
}

# A layout keeps the zone in view by name, with a saved process's ID.
# Loading replaces only that zone: a running process is taken, a saved one
# that ended starts again, an unsaved shell that ended starts again as a
# shell, a name with no process becomes a new shell, and an unsaved
# program that ended is not started. Loading again starts nothing.
test_layouts_one_zone_by_name() {
  local i f out ush count
  for i in 1 2 3; do "$BACKMUX_TEST_BIN" detach --name "y$i" -- sh -c "echo Y$i-UP; exec cat" "mark-y$i" >/dev/null && "$BACKMUX_TEST_BIN" save "y$i" >/dev/null || return 1; done
  ush=$("$BACKMUX_TEST_BIN" detach --name ush -- /bin/sh -i) || return 1
  "$BACKMUX_TEST_BIN" detach --name uc -- sh -c 'echo UC-UP; exec cat' >/dev/null || return 1
  start_term term y1 120 30 || return 1
  add_pane term mark-y2 Enter || return 1
  add_pane term mark-y3 Enter || return 1
  arrange_panes term y2 w1B y3 w1C || return 1
  "$BACKMUX_TEST_BIN" layout save work 2>/dev/null || return 1
  f="$HOME/.config/backmux/layouts/work"
  [ "$(head -1 "$f")" = '# Backmux layout 4' ] || { echo "the layout is not format 4" >&2; cat "$f" >&2; return 1; }
  grep -Eq '^pane 1A y1 [0-9a-f]{12}$' "$f" || { echo "the layout does not hold y1 and its ID at 1A" >&2; cat "$f" >&2; return 1; }
  out_has '^ *1 *3 .* -  *work$' "$BACKMUX_TEST_BIN" layout list || { "$BACKMUX_TEST_BIN" layout list >&2; return 1; }
  printf 'pane 1D ush\npane 2A fresh1\npane 2B uc\n' >>"$f" || return 1
  layout_row_shows term 'Zone 1: work  ' || { echo "the zone is not shown as its layout, unchanged" >&2; return 1; }
  "$BACKMUX_TEST_BIN" swap y1 y3 2>/dev/null || return 1
  layout_row_shows term 'Zone 1: work, changed since it was saved' || return 1
  # a pane in zone 2 is not the layout's
  "$BACKMUX_TEST_BIN" detach --name extra -- sh -c 'echo EXTRA-UP; exec cat' mark-extra >/dev/null || return 1
  add_pane term mark-extra Enter || return 1
  "$BACKMUX_TEST_BIN" swap extra w1Az2 2>/dev/null || return 1
  # the view followed extra: the zone panel (Ctrl-Space 0), then 1, goes
  # back, and Esc closes the panel
  "$BACKMUX_TEST_BIN" send term -k C-Space -k 0 || return 1
  sleep 0.3
  "$BACKMUX_TEST_BIN" send term 1 || return 1
  for i in $(seq 1 30); do [ "$(mux_viewport)" = "0 0" ] && break; sleep 0.1; done
  [ "$(mux_viewport)" = "0 0" ] || { echo "the view did not go back to zone 1: $(mux_viewport)" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term -k Escape || return 1
  wait_gone term 'Zone panel' || return 1
  "$BACKMUX_TEST_BIN" end y2 ush uc >/dev/null || { echo "end failed" >&2; return 1; }
  for i in $(seq 1 30); do mux_slots | grep -q 'y2' || break; sleep 0.1; done
  out=$("$BACKMUX_TEST_BIN" layout load work 2>&1) && { echo "a load with a missing pane succeeded" >&2; return 1; }
  [[ "$out" == *'into zone 1 with missing panes. Taken 2, attached 0, started 2, new 1, detached 0, failed 1. uc (it ended'* ]] || { echo "$out" >&2; return 1; }
  wait_slots "11A:y1 11B:y2 11C:y3 11D:ush 12A:fresh1 21A:extra " || return 1
  [ "$("$BACKMUX_TEST_BIN" inspect --format '{{.Id}} {{.State.Status}}' ush)" = "$ush running" ] || { echo "the shell did not start again under its own ID" >&2; return 1; }
  out_has 'Running .* y2$' "$BACKMUX_TEST_BIN" list || { echo "the saved process that ended was not started again" >&2; return 1; }
  count=$("$BACKMUX_TEST_BIN" ps -q | wc -l)
  out=$("$BACKMUX_TEST_BIN" layout load work 2>&1) || true
  [[ "$out" == *'Taken 5, attached 0, started 0, new 0, detached 0, failed 1.'* ]] || { echo "$out" >&2; return 1; }
  [ "$("$BACKMUX_TEST_BIN" ps -q | wc -l)" = "$count" ] || { echo "loading again started processes" >&2; "$BACKMUX_TEST_BIN" ps >&2; return 1; }
  layout_row_shows term 'Zone 1: work  ' || { echo "the zone is shown changed right after it was loaded" >&2; return 1; }
  # the prefix then s saves the zone over its layout: uc, not shown, leaves it
  "$BACKMUX_TEST_BIN" send term -k C-Space -k s || return 1
  "$BACKMUX_TEST_BIN" wait term --match 'saved layout' --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" peek term >&2; return 1; }
  ! grep -q ' uc' "$f" && grep -q '^pane 2A fresh1$' "$f" || { echo "s did not save the zone over work" >&2; cat "$f" >&2; return 1; }
  printf '# Backmux layout 3\nview 0 0\n' >"$HOME/.config/backmux/layouts/old" || return 1
  out=$("$BACKMUX_TEST_BIN" layout load old 2>&1) && return 1
  [[ "$out" == *'saved by an older backmux'* ]] || { echo "$out" >&2; return 1; }
  "$BACKMUX_TEST_BIN" layout rm work 2>/dev/null && [ ! -e "$f" ] || return 1
  "$BACKMUX_TEST_BIN" ps -q | xargs -r "$BACKMUX_TEST_BIN" kill >/dev/null 2>&1 || true
}

# A layout autoloads into the zone it is marked for, only when the
# machine's first workspace starts; its shell joins the layout of its zone.
# A workspace that starts later loads nothing. The Record Manager marks a
# layout with a, then the zone.
test_layouts_autoload() {
  local a1 layouts count
  layouts="$HOME/.config/backmux/layouts"
  mkdir -p "$layouts" || return 1
  a1=$("$BACKMUX_TEST_BIN" detach --name a1 -- sh -c 'echo A1-UP; exec cat') && "$BACKMUX_TEST_BIN" save a1 >/dev/null || return 1
  printf '# Backmux layout 4\nview 0 0\npane 1A a1 %s\npane 1B fresh2\n' "$a1" >"$layouts/auto1" || return 1
  printf '# Backmux layout 4\nview 0 0\npane 1A z3a\n' >"$layouts/auto3" || return 1
  "$BACKMUX_TEST_BIN" layout autoload auto1 1 >/dev/null && "$BACKMUX_TEST_BIN" layout autoload auto3 1 >/dev/null || return 1
  [ "$("$BACKMUX_TEST_BIN" layout autoload)" = 'zone 1 auto3' ] || { echo "a zone kept two layouts" >&2; "$BACKMUX_TEST_BIN" layout autoload >&2; return 1; }
  "$BACKMUX_TEST_BIN" layout autoload auto1 1 >/dev/null && "$BACKMUX_TEST_BIN" layout autoload auto3 3 >/dev/null || return 1
  [ "$("$BACKMUX_TEST_BIN" layout autoload | tr '\n' ' ')" = 'zone 1 auto1 zone 3 auto3 ' ] || { "$BACKMUX_TEST_BIN" layout autoload >&2; return 1; }
  out_has '^ *1 *2 .* zone 1 *auto1$' "$BACKMUX_TEST_BIN" layout list || { "$BACKMUX_TEST_BIN" layout list >&2; return 1; }
  "$BACKMUX_TEST_BIN" layout autoload nothing 2 2>/dev/null && return 1
  "$BACKMUX_TEST_BIN" -dt --size 120 30 --name sterm -- "$BACKMUX_TEST_REAL_BIN" shell --name myshell /bin/sh </dev/null >/dev/null || return 1
  for i in $(seq 1 80); do mux_slots | grep -q 'z3a' && mux_slots | grep -q myshell && break; sleep 0.1; done
  mux_slots | grep -Eq '^11A:a1 11B:fresh2 .*myshell.* 31A:z3a $' || { echo "the first workspace did not autoload: $(mux_slots)" >&2; "$BACKMUX_TEST_BIN" peek sterm >&2; return 1; }
  mux_slots | grep -Eq '^11A:a1 11B:fresh2 1[1-9][A-D]:myshell 31A:z3a $' || { echo "the shell did not join zone 1: $(mux_slots)" >&2; return 1; }
  # a later workspace starts its own shell and loads nothing
  count=$("$BACKMUX_TEST_BIN" ps -q | wc -l)
  "$BACKMUX_TEST_BIN" -dt --size 120 30 --name sterm2 -- "$BACKMUX_TEST_REAL_BIN" shell --name myshell2 /bin/sh </dev/null >/dev/null || return 1
  for i in $(seq 1 80); do mux_slots | grep -q myshell2 && break; sleep 0.1; done
  sleep 1
  [ "$("$BACKMUX_TEST_BIN" ps -q | wc -l)" = $((count + 2)) ] || { echo "a later workspace started more than its own shell" >&2; "$BACKMUX_TEST_BIN" ps >&2; return 1; }
  layout_row_shows sterm 'Saved layout, loaded in zone 3, autoloads into zone 3' auto3 open || return 1
  "$BACKMUX_TEST_BIN" send sterm a || return 1
  "$BACKMUX_TEST_BIN" wait sterm --match 'Autoload auto3 into zone: 1-9, or 0 for none' --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" peek sterm >&2; return 1; }
  "$BACKMUX_TEST_BIN" send sterm 5 || return 1
  "$BACKMUX_TEST_BIN" wait sterm --match 'auto3 autoloads into zone 5' --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" peek sterm >&2; return 1; }
  [ "$("$BACKMUX_TEST_BIN" layout autoload | tr '\n' ' ')" = 'zone 1 auto1 zone 5 auto3 ' ] || { "$BACKMUX_TEST_BIN" layout autoload >&2; return 1; }
  "$BACKMUX_TEST_BIN" layout autoload auto3 0 >/dev/null && "$BACKMUX_TEST_BIN" layout rm auto1 2>/dev/null || return 1
  [ -z "$("$BACKMUX_TEST_BIN" layout autoload)" ] || { echo "a mark outlived its layout" >&2; "$BACKMUX_TEST_BIN" layout autoload >&2; return 1; }
  "$BACKMUX_TEST_BIN" ps -q | xargs -r "$BACKMUX_TEST_BIN" kill >/dev/null 2>&1 || true
}

register_layout_tests() {
  run_test "layouts: one zone by name; a load takes what runs, starts what ended, never a second copy" test_layouts_one_zone_by_name
  run_test "layouts: autoload into a zone when the machine's first workspace starts; the Record Manager marks the zone" test_layouts_autoload
}
