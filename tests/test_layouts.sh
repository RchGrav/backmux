# tests/test_layouts.sh - layouts: one zone's panes by name, saved and
# loaded into the zone in view, explicit defaults for the first terminal,
# and the layout rows of the Record Manager. Sourced by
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
  "$BACKMUX_TEST_BIN" wait "$1" --match "$2" --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" screenshot "$1" >&2; return 1; }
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

# A layout keeps the zone in view: each pane's name and process ID, and
# for an unsaved process its whole process record (a record line); a saved
# process's record stays in the store. backmux save takes the record line
# out, and backmux manager unsave puts it back. Loading replaces only
# that zone: a running process is taken, a saved one that ended starts
# again, an unsaved one that ended starts again under its ID (from the
# layout's record line after purge removed its record), and a name with no
# process becomes a new shell. Loading again starts nothing.
test_layouts_one_zone_by_name() {
  local i f out ush uc fresh count
  for i in 1 2 3; do "$BACKMUX_TEST_BIN" detach --name "y$i" -- sh -c "echo Y$i-UP; exec cat" "mark-y$i" >/dev/null && "$BACKMUX_TEST_BIN" save "y$i" >/dev/null || return 1; done
  ush=$("$BACKMUX_TEST_BIN" detach --name ush -- /bin/sh -i) || return 1
  uc=$("$BACKMUX_TEST_BIN" detach --name uc -- sh -c 'echo UC-UP; exec cat') || return 1
  # the panes, placed by a layout of names (the terminal's own shell detaches)
  f="$HOME/.config/backmux/layouts/work"
  mkdir -p "${f%/*}" && printf '# Backmux layout 7\nview 0 0\npane 1A y1\npane 1B y2\npane 1C y3\npane 1D ush\npane 2A uc\n' >"$f" && actor_chown "$HOME/.config" || return 1
  "$BACKMUX_TEST_BIN" -dt --size 120 30 --name term -- "$BACKMUX_TEST_REAL_BIN" shell --name myshell /bin/sh </dev/null >/dev/null || return 1
  for i in $(seq 1 80); do mux_slots | grep -q myshell && break; sleep 0.1; done
  "$BACKMUX_TEST_BIN" layout load work >/dev/null 2>&1 || return 1
  wait_slots "11A:y1 11B:y2 11C:y3 11D:ush 12A:uc " || return 1
  "$BACKMUX_TEST_BIN" layout save work 2>/dev/null || return 1
  [ "$(head -1 "$f")" = '# Backmux layout 7' ] || { echo "the layout is not format 7" >&2; cat "$f" >&2; return 1; }
  grep -Eq '^pane 1A y1 [0-9a-f]{12}$' "$f" && grep -q "^pane 1D ush $ush\$" "$f" && grep -q "^pane 2A uc $uc\$" "$f" || { echo "the layout does not hold each pane's ID" >&2; cat "$f" >&2; return 1; }
  # saving the layout saved every pane's launch record: no record lines
  ! grep -q '^record ' "$f" || { echo "the layout holds record lines" >&2; cat "$f" >&2; return 1; }
  grep -q '"saved": true' "$(record_path "$ush")" && grep -q '"saved": true' "$(record_path "$uc")" || { echo "saving the layout did not save every pane's launch record" >&2; return 1; }
  # unsaved since, a process goes back into the layout with its whole record
  "$BACKMUX_TEST_BIN" manager unsave uc >/dev/null 2>&1 && "$BACKMUX_TEST_BIN" manager unsave ush >/dev/null 2>&1 || return 1
  [ "$(grep -c '^record ' "$f")" = 2 ] && grep -q "^record $ush {" "$f" && grep -q "^record $uc {.*UC-UP" "$f" || { echo "unsave did not put the record lines in the layout" >&2; cat "$f" >&2; return 1; }
  out_has '^ *2 *5 .* - *work$' "$BACKMUX_TEST_BIN" layout list || { "$BACKMUX_TEST_BIN" layout list >&2; return 1; }
  printf 'pane 2B fresh1\n' >>"$f" || return 1
  layout_row_shows term 'Zone 1: work  ' || { echo "the zone is not shown as its layout, unchanged" >&2; return 1; }
  "$BACKMUX_TEST_BIN" swap y1 y3 2>/dev/null || return 1
  layout_row_shows term 'Zone 1: work, changed since it was saved' || return 1
  # a pane in zone 2 is not the layout's
  "$BACKMUX_TEST_BIN" detach --name extra -- sh -c 'echo EXTRA-UP; exec cat' mark-extra >/dev/null || return 1
  add_pane term mark-extra || return 1
  local before_zone_change
  before_zone_change=$(mux_viewport)
  "$BACKMUX_TEST_BIN" swap extra w1Az2 2>/dev/null || return 1
  # the view followed extra: Terminal zones (Ctrl-Space t), then 1, goes
  # back and opens a temporary Window Panel; Esc closes that, and
  # Ctrl-Space t Terminal zones
  "$BACKMUX_TEST_BIN" send term -k C-Space -k t || return 1
  sleep 0.3
  "$BACKMUX_TEST_BIN" send term 1 || return 1
  "$BACKMUX_TEST_BIN" wait term --match 'Window Panel · zone 1' --timeout 5000 || return 1
  [ "$(mux_viewport)" = "$before_zone_change" ] || { echo "zone 1 lost its window position" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term -k Escape || return 1
  wait_gone term 'Window Panel' || return 1
  "$BACKMUX_TEST_BIN" send term -k C-Space -k t || return 1
  wait_gone term 'Terminal zones' || return 1
  "$BACKMUX_TEST_BIN" end y2 ush uc >/dev/null || { echo "end failed" >&2; return 1; }
  for i in $(seq 1 30); do mux_slots | grep -q 'y2\|ush\|uc' || break; sleep 0.1; done
  record_ended_soon "$ush" && record_ended_soon "$uc" || return 1
  "$BACKMUX_TEST_BIN" purge >/dev/null 2>&1 || return 1
  ! "$BACKMUX_TEST_BIN" inspect ush >/dev/null 2>&1 && ! "$BACKMUX_TEST_BIN" inspect uc >/dev/null 2>&1 || { echo "purge kept the ended unsaved records" >&2; return 1; }
  out=$("$BACKMUX_TEST_BIN" layout load work 2>&1) || { echo "$out" >&2; return 1; }
  [[ "$out" == *'into zone 1. Taken 2, attached 0, started 3, new 1, detached 0, failed 0.'* ]] || { echo "$out" >&2; return 1; }
  wait_slots "11A:y1 11B:y2 11C:y3 11D:ush 12A:uc 12B:fresh1 21A:extra " || return 1
  [ "$("$BACKMUX_TEST_BIN" inspect --format '{{.Id}} {{.State.Status}}' ush)" = "$ush running" ] || { echo "the shell did not start again under its own ID" >&2; return 1; }
  [ "$("$BACKMUX_TEST_BIN" inspect --format '{{.Id}} {{.State.Status}}' uc)" = "$uc running" ] || { echo "the unsaved program did not start again under its own ID" >&2; return 1; }
  out_has 'Running .* y2$' "$BACKMUX_TEST_BIN" list || { echo "the saved process that ended was not started again" >&2; return 1; }
  count=$("$BACKMUX_TEST_BIN" ps -q | wc -l)
  out=$("$BACKMUX_TEST_BIN" layout load work 2>&1) || { echo "$out" >&2; return 1; }
  [[ "$out" == *'Taken 6, attached 0, started 0, new 0, detached 0, failed 0.'* ]] || { echo "$out" >&2; return 1; }
  [ "$("$BACKMUX_TEST_BIN" ps -q | wc -l)" = "$count" ] || { echo "loading again started processes" >&2; "$BACKMUX_TEST_BIN" ps >&2; return 1; }
  layout_row_shows term 'Zone 1: work  ' || { echo "the zone is shown changed right after it was loaded" >&2; return 1; }
  # the prefix then s saves the zone over its layout: fresh1 now with its ID, saved
  "$BACKMUX_TEST_BIN" send term -k C-Space -k s || return 1
  "$BACKMUX_TEST_BIN" wait term --match 'saved layout' --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" screenshot term >&2; return 1; }
  fresh=$("$BACKMUX_TEST_BIN" inspect --format '{{.Id}}' fresh1) || return 1
  grep -q "^pane 2B fresh1 $fresh\$" "$f" && ! grep -q '^record ' "$f" && grep -q '"saved": true' "$(record_path "$fresh")" || { echo "s did not save the zone over work" >&2; cat "$f" >&2; return 1; }
  printf '# Backmux layout 4\nview 0 0\n' >"$HOME/.config/backmux/layouts/old" && actor_chown "$HOME/.config/backmux/layouts/old" || return 1
  out=$("$BACKMUX_TEST_BIN" layout load old 2>&1) && return 1
  [[ "$out" == *'old is not a layout file'* ]] || { echo "$out" >&2; return 1; }
  "$BACKMUX_TEST_BIN" layout rm work 2>/dev/null && [ ! -e "$f" ] || return 1
  "$BACKMUX_TEST_BIN" ps -q | xargs -r "$BACKMUX_TEST_BIN" kill >/dev/null 2>&1 || true
}

# A saved process whose multi setting is on, shown in another zone: a load
# starts a new process from its launch recipe, named with a number after
# it, and a load again takes that one. A launch from the Record Manager
# names the next copy the same way. (A plain attach shows panes once it has
# two: m0 is the second.)
test_layouts_multi_copies() {
  local m1 out f
  m1=$("$BACKMUX_TEST_BIN" detach --name m1 -- sh -c 'echo M1-UP; exec cat' mark-m1) || return 1
  "$BACKMUX_TEST_BIN" save m1 >/dev/null && "$BACKMUX_TEST_BIN" set m1 multi=on >/dev/null || return 1
  f="$HOME/.config/backmux/layouts/two"
  mkdir -p "${f%/*}" && printf '# Backmux layout 7\nview 0 0\npane 1A m1 %s\n' "$m1" >"$f" && actor_chown "$HOME/.config" || return 1
  "$BACKMUX_TEST_BIN" detach --name m0 -- sh -c 'echo M0-UP; exec cat' mark-m0 >/dev/null || return 1
  start_term term m1 120 30 || return 1
  add_pane term mark-m0 || return 1
  "$BACKMUX_TEST_BIN" swap m1 w1Az2 2>/dev/null || return 1
  "$BACKMUX_TEST_BIN" send term -k C-Space -k t || return 1
  sleep 0.3
  "$BACKMUX_TEST_BIN" send term 1 || return 1
  for i in $(seq 1 30); do [ "$(mux_viewport)" = "0 0" ] && break; sleep 0.1; done
  "$BACKMUX_TEST_BIN" send term -k Escape || return 1
  wait_gone term 'Window Panel' || return 1
  "$BACKMUX_TEST_BIN" send term -k C-Space -k t || return 1
  wait_gone term 'Terminal zones' || return 1
  out=$("$BACKMUX_TEST_BIN" layout load two 2>&1) || { echo "$out" >&2; return 1; }
  [[ "$out" == *'Taken 0, attached 0, started 1, new 0, detached 1, failed 0.'* ]] || { echo "$out" >&2; return 1; }
  wait_slots "11A:m1-2 21A:m1 " || return 1
  out=$("$BACKMUX_TEST_BIN" layout load two 2>&1) || { echo "$out" >&2; return 1; }
  [[ "$out" == *'Taken 1, attached 0, started 0, new 0, detached 0, failed 0.'* ]] || { echo "$out" >&2; return 1; }
  wait_slots "11A:m1-2 21A:m1 " || return 1
  out=$("$BACKMUX_TEST_BIN" manager launch m1 2>/dev/null) || return 1
  [ "$("$BACKMUX_TEST_BIN" inspect --format '{{.Name}}' "$out")" = m1-3 ] || { echo "the Record Manager's copy is not m1-3" >&2; "$BACKMUX_TEST_BIN" ps >&2; return 1; }
  "$BACKMUX_TEST_BIN" ps -q | xargs -r "$BACKMUX_TEST_BIN" kill >/dev/null 2>&1 || true
}

# An older terminal wrote autoload-1 even when the user only saved a layout.
test_layouts_clean_start() {
  local d="$HOME/.config/backmux" f
  mkdir -p "$d/layouts" || return 1
  printf 'autoload-1 old\n' >>"$d/config" || return 1
  printf '# Backmux layout 7\nview 0 0\npane 1A unwanted\n' >"$d/layouts/old" && actor_chown "$d" || return 1
  "$BACKMUX_TEST_BIN" -dt --size 100 28 --name host -- "$BACKMUX_TEST_REAL_BIN" shell --name clean /bin/sh >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait host --match Records --timeout 5000 || return 1
  wait_slots '11A:clean ' || return 1
  "$BACKMUX_TEST_BIN" layout save Demo >/dev/null || return 1
  f="$d/layouts/Demo"
  cp "$f" "$TEST_ROOT/saved" || return 1
  out_has ' - *Demo$' "$BACKMUX_TEST_BIN" layout list || return 1
  "$BACKMUX_TEST_BIN" send host -k C-Space x || return 1
  "$BACKMUX_TEST_BIN" wait host --timeout 5000 || return 1
  "$BACKMUX_TEST_BIN" -dt --size 100 28 --name again -- "$BACKMUX_TEST_REAL_BIN" shell --name fresh /bin/sh >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait again --match Records --timeout 5000 || return 1
  wait_slots '11A:fresh ' || return 1
  for value in 10 -1 0 abc; do
    if "$BACKMUX_TEST_BIN" layout default Demo "$value" 2>/dev/null; then return 1; fi
  done
  if "$BACKMUX_TEST_BIN" layout default missing 1 2>/dev/null; then return 1; fi
  "$BACKMUX_TEST_BIN" layout default Demo 9 || return 1
  out_has 'zone 9 *Demo$' "$BACKMUX_TEST_BIN" layout list || return 1
  "$BACKMUX_TEST_BIN" layout default Demo 2 || return 1
  out_has 'zone 2 *Demo$' "$BACKMUX_TEST_BIN" layout list || return 1
  "$BACKMUX_TEST_BIN" layout default Demo off || return 1
  ! grep -q '^layout-default-' "$d/config" && cmp "$f" "$TEST_ROOT/saved" || return 1
  wait_slots '11A:fresh '
}

# Only the first terminal loads defaults. Replacing or deleting a default
# leaves other zones alone.
test_layouts_autoload() {
  local a1 layouts count i
  layouts="$HOME/.config/backmux/layouts"
  mkdir -p "$layouts" || return 1
  a1=$("$BACKMUX_TEST_BIN" detach --name a1 -- sh -c 'echo A1-UP; exec cat') && "$BACKMUX_TEST_BIN" save a1 >/dev/null || return 1
  printf '# Backmux layout 7\nview 0 0\npane 1A a1 %s\npane 1B fresh2\n' "$a1" >"$layouts/auto1" || return 1
  printf '# Backmux layout 7\nview 0 0\npane 1A z3a\n' >"$layouts/auto3" && actor_chown "$HOME/.config" || return 1
  "$BACKMUX_TEST_BIN" -dt --size 120 30 --name sterm -- "$BACKMUX_TEST_REAL_BIN" shell --name myshell /bin/sh </dev/null >/dev/null || return 1
  for i in $(seq 1 80); do mux_slots | grep -q myshell && break; sleep 0.1; done
  ! "$BACKMUX_TEST_BIN" layout list | grep -q 'zone ' || { echo "a layout loads at start before any was loaded" >&2; "$BACKMUX_TEST_BIN" layout list >&2; return 1; }
  "$BACKMUX_TEST_BIN" layout default auto3 1 || return 1
  "$BACKMUX_TEST_BIN" layout load auto3 >/dev/null 2>&1 || return 1
  out_has 'zone 1 *auto3$' "$BACKMUX_TEST_BIN" layout list || { "$BACKMUX_TEST_BIN" layout list >&2; return 1; }
  "$BACKMUX_TEST_BIN" layout load auto1 >/dev/null 2>&1 || return 1
  "$BACKMUX_TEST_BIN" layout save snapshot >/dev/null 2>&1 || return 1
  out_has 'zone 1 *auto3$' "$BACKMUX_TEST_BIN" layout list || return 1
  "$BACKMUX_TEST_BIN" layout default auto1 1 || return 1
  out_has 'zone 1 *auto1$' "$BACKMUX_TEST_BIN" layout list && out_has ' - *auto3$' "$BACKMUX_TEST_BIN" layout list || { echo "zone 1 did not move from auto3 to auto1" >&2; "$BACKMUX_TEST_BIN" layout list >&2; return 1; }
  layout_row_shows sterm 'Saved layout, default for zone 1' auto1 || return 1
  # the next first terminal loads it into zone 1
  "$BACKMUX_TEST_BIN" end sterm >/dev/null 2>&1 || return 1
  for i in $(seq 1 80); do mux_slots | grep -q . || break; sleep 0.1; done
  "$BACKMUX_TEST_BIN" -dt --size 120 30 --name sterm2 -- "$BACKMUX_TEST_REAL_BIN" shell --name myshell2 /bin/sh </dev/null >/dev/null || return 1
  for i in $(seq 1 80); do mux_slots | grep -q 'fresh2' && mux_slots | grep -q myshell2 && break; sleep 0.1; done
  mux_slots | grep -Eq '^11A:a1 11B:fresh2 ' || { echo "the first terminal did not load zone 1's layout: $(mux_slots)" >&2; "$BACKMUX_TEST_BIN" screenshot sterm2 >&2; return 1; }
  # a later terminal starts its own shell and loads nothing
  count=$("$BACKMUX_TEST_BIN" ps -q | wc -l)
  "$BACKMUX_TEST_BIN" -dt --size 120 30 --name sterm3 -- "$BACKMUX_TEST_REAL_BIN" shell --name myshell3 /bin/sh </dev/null >/dev/null || return 1
  for i in $(seq 1 80); do mux_slots | grep -q myshell3 && break; sleep 0.1; done
  sleep 1
  [ "$("$BACKMUX_TEST_BIN" ps -q | wc -l)" = $((count + 2)) ] || { echo "a later terminal started more than its own shell" >&2; "$BACKMUX_TEST_BIN" ps >&2; return 1; }
  "$BACKMUX_TEST_BIN" layout rm auto1 2>/dev/null || return 1
  ! "$BACKMUX_TEST_BIN" layout list | grep -q 'zone ' || { echo "a zone kept a deleted layout" >&2; "$BACKMUX_TEST_BIN" layout list >&2; return 1; }
  "$BACKMUX_TEST_BIN" ps -q | xargs -r "$BACKMUX_TEST_BIN" kill >/dev/null 2>&1 || true
}

# rm and delete take a process out of every layout: its pane lines and the
# copy of its record a layout holds. The layouts' other panes stay, and
# stderr names the layouts it left.
test_layouts_rm_everywhere() {
  local a b out d="$HOME/.config/backmux/layouts"
  a=$("$BACKMUX_TEST_BIN" detach --name ra -- sh -c 'exec cat') && "$BACKMUX_TEST_BIN" save ra >/dev/null 2>&1 || return 1
  b=$("$BACKMUX_TEST_BIN" detach --name rb -- sh -c 'exec cat') || return 1
  mkdir -p "$d" || return 1
  printf '# Backmux layout 7\nview 0 0 2 2\npane 1A ra %s\npane 1B rb %s\nrecord %s {}\n' "$a" "$b" "$b" >"$d/one" || return 1
  printf '# Backmux layout 7\nview 0 0 2 2\npane 2A ra %s\npane 2B keep\n' "$a" >"$d/two" && actor_chown "$HOME/.config" || return 1
  out=$("$BACKMUX_TEST_BIN" rm -f ra 2>&1 >/dev/null) || return 1
  [[ "$out" == *'ra left layouts one, two.'* ]] || { echo "rm did not say which layouts it left: $out" >&2; return 1; }
  ! grep -q "$a" "$d/one" "$d/two" || { echo "rm left ra in a layout" >&2; cat "$d/one" "$d/two" >&2; return 1; }
  grep -qx "pane 1B rb $b" "$d/one" && grep -qx 'pane 2B keep' "$d/two" || { echo "rm took other panes out" >&2; cat "$d/one" "$d/two" >&2; return 1; }
  "$BACKMUX_TEST_BIN" end rb >/dev/null 2>&1 && record_ended_soon "$b" || return 1
  out=$("$BACKMUX_TEST_BIN" delete rb 2>&1) || { echo "$out" >&2; return 1; }
  [[ "$out" == *'rb left layout one.'* ]] || { echo "delete did not say which layout it left: $out" >&2; return 1; }
  ! grep -q "$b" "$d/one" || { echo "delete left rb's pane or record line in the layout" >&2; cat "$d/one" >&2; return 1; }
}

# On the Layouts tab, d or Delete asks, and a second d or Delete deletes
# the layout as backmux layout rm does; Esc between them keeps it.
test_layouts_delete_key() {
  local d="$HOME/.config/backmux/layouts"
  "$BACKMUX_TEST_BIN" -dt --size 120 30 --name term -- "$BACKMUX_TEST_REAL_BIN" shell --name myshell /bin/sh </dev/null >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait term --match myshell --timeout 5000 >/dev/null || return 1
  # Clear the welcome text, which also contains "Record Manager".
  "$BACKMUX_TEST_BIN" send myshell 'printf "\033[2J\033[Hready\n"' --enter || return 1
  "$BACKMUX_TEST_BIN" wait term --regex '^ready$' --timeout 5000 || return 1
  "$BACKMUX_TEST_BIN" layout save gone1 >/dev/null 2>&1 && "$BACKMUX_TEST_BIN" layout save gone2 >/dev/null 2>&1 || return 1
  layout_row_shows term 'gone1' gone1 open || return 1
  "$BACKMUX_TEST_BIN" send term -k d || return 1
  "$BACKMUX_TEST_BIN" wait term --match 'Press d or Delete again to delete layout gone1' --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" screenshot term >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term -k Delete || return 1
  "$BACKMUX_TEST_BIN" wait term --match 'Deleted layout gone1' --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" screenshot term >&2; return 1; }
  [ ! -e "$d/gone1" ] && [ -e "$d/gone2" ] || { echo "d then Delete did not delete only gone1" >&2; ls "$d" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term -k Escape || return 1
  wait_gone term 'filter gone1' || return 1
  "$BACKMUX_TEST_BIN" send term -k Escape || return 1
  wait_gone term 'Record Manager' || return 1
  layout_row_shows term 'gone2' gone2 open || return 1
  "$BACKMUX_TEST_BIN" send term -k Delete || return 1
  "$BACKMUX_TEST_BIN" wait term --match 'Press d or Delete again' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send term -k Escape || return 1
  wait_gone term 'Press d or Delete again' || return 1
  "$BACKMUX_TEST_BIN" send term -k d || return 1
  "$BACKMUX_TEST_BIN" wait term --match 'Press d or Delete again to delete layout gone2' --timeout 5000 >/dev/null || return 1
  [ -e "$d/gone2" ] || { echo "Esc did not keep gone2" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send term -k d || return 1
  "$BACKMUX_TEST_BIN" wait term --match 'Deleted layout gone2' --timeout 5000 >/dev/null || return 1
  [ ! -e "$d/gone2" ] || { echo "d d did not delete gone2" >&2; return 1; }
}

register_layout_tests() {
  run_test "layouts: one zone by ID; saving it saves every pane, an unsaved one goes back in whole; a load takes what runs, starts what ended, never a second copy" test_layouts_one_zone_by_name
  run_test "layouts: a record with multi on, shown in another zone, loads as a numbered copy" test_layouts_multi_copies
  run_test "layouts: rm and delete take a process out of every layout, its panes and its record copy" test_layouts_rm_everywhere
  run_test "layouts: d or Delete twice on the Layouts tab deletes a layout; Esc between keeps it" test_layouts_delete_key
  run_test "layouts: the first terminal starts clean after saving a layout or upgrading" test_layouts_clean_start
  run_test "layouts: only the first terminal loads explicitly selected defaults" test_layouts_autoload
}
