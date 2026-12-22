# The Record Manager's grid: the filter, tags, and a toggle on every tagged
# row. Sourced by tests/test_backmux.sh, which registers it with run_test.

# Whether the log of process $1 is kept, as the manager reports it.
grid_log_kept() { "$BACKMUX_TEST_BIN" manager --json show "$1" | grep -q '"log_protected":true'; }

# / filters the rows by name; Ctrl-A tags every row shown; Space on the Logs
# cell of a tagged row sets every tagged row's log to the opposite of that
# row's; a second Ctrl-A untags them; Shift-Down tags a range. A toggle
# changes what purge keeps and deletes nothing.
test_manager_grid_tags_and_toggles() {
  local n dir
  for n in keepa keepb keepc; do
    "$BACKMUX_TEST_BIN" -dw --name "$n" -- sh -c "echo $n" >/dev/null || return 1
    "$BACKMUX_TEST_BIN" wait "$n" --exit --timeout 5000 >/dev/null || return 1
  done
  "$BACKMUX_TEST_BIN" detach --size 100 22 --name gridterm -- "$BACKMUX_TEST_REAL_BIN" manager >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait gridterm --match 'Record Manager' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send gridterm / keep -k Enter || return 1
  "$BACKMUX_TEST_BIN" wait gridterm --match 'Record Manager · filter keep' --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" screenshot gridterm >&2; return 1; }
  ! out_has ' gridterm ' "$BACKMUX_TEST_BIN" screenshot gridterm || { echo "the filter shows a row it does not match" >&2; return 1; }
  # the ended keep rows are on Ended: Tab until it shows them
  for _ in 1 2 3; do out_has '□ keepa ' "$BACKMUX_TEST_BIN" screenshot gridterm && break; "$BACKMUX_TEST_BIN" send gridterm -k Tab; sleep 0.3; done
  out_has '□ keepa ' "$BACKMUX_TEST_BIN" screenshot gridterm || { "$BACKMUX_TEST_BIN" screenshot gridterm >&2; return 1; }
  "$BACKMUX_TEST_BIN" send gridterm -k C-a || return 1
  "$BACKMUX_TEST_BIN" wait gridterm --match '3 tagged' --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" screenshot gridterm >&2; return 1; }
  "$BACKMUX_TEST_BIN" send gridterm -k Right -k Right ' ' || return 1
  "$BACKMUX_TEST_BIN" wait gridterm --match 'Changed 3 rows.' --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" screenshot gridterm >&2; return 1; }
  for n in keepa keepb keepc; do grid_log_kept "$n" || { echo "the log of $n is not kept" >&2; return 1; }; done
  "$BACKMUX_TEST_BIN" send gridterm ' ' || return 1
  for _ in $(seq 1 50); do grid_log_kept keepa || grid_log_kept keepb || grid_log_kept keepc || break; sleep 0.1; done # the rows change one at a time
  for n in keepa keepb keepc; do
    ! grid_log_kept "$n" || { echo "the log of $n is still kept" >&2; return 1; }
    out_has "^$n\$" "$BACKMUX_TEST_BIN" logs "$n" || { echo "a toggle removed the log of $n" >&2; return 1; }
  done
  "$BACKMUX_TEST_BIN" send gridterm -k Left -k Left -k C-a || return 1
  for _ in $(seq 1 50); do out_has 'tagged' "$BACKMUX_TEST_BIN" screenshot gridterm || break; sleep 0.1; done
  ! out_has 'tagged' "$BACKMUX_TEST_BIN" screenshot gridterm || { echo "a second Ctrl-A did not untag the rows" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send gridterm -k Up -k Up -k S-Down || return 1
  "$BACKMUX_TEST_BIN" wait gridterm --match '2 tagged' --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" screenshot gridterm >&2; return 1; }
  "$BACKMUX_TEST_BIN" send gridterm -k Escape || return 1
  "$BACKMUX_TEST_BIN" wait gridterm --regex '─ Record Manager ─' --timeout 5000 >/dev/null || { echo "Esc did not clear the filter" >&2; return 1; }
  # e opens the process record page: Shell and Multiple instances change with Space,
  # and a typed working folder pins the directory; Enter saves them
  "$BACKMUX_TEST_BIN" send gridterm / keepa -k Enter e || return 1
  "$BACKMUX_TEST_BIN" wait gridterm --match 'Edit process record: keepa' --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" screenshot gridterm >&2; return 1; }
  dir=$(actor_dir) || return 1
  "$BACKMUX_TEST_BIN" send gridterm -k Down ' ' -k Down -k Down -k Down "$dir" -k Down -k Down ' ' -k Enter || return 1
  "$BACKMUX_TEST_BIN" wait gridterm --match 'Saved the launch settings.' --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" screenshot gridterm >&2; return 1; }
  out_has '^multi: *on' "$BACKMUX_TEST_BIN" info keepa || { "$BACKMUX_TEST_BIN" info keepa >&2; return 1; }
  out_has "^working: *$(cd "$dir" && pwd -P)\$" "$BACKMUX_TEST_BIN" info keepa || { "$BACKMUX_TEST_BIN" info keepa >&2; return 1; }
  out_has '^shell: */.* (the program is typed into it)$' "$BACKMUX_TEST_BIN" info keepa || { "$BACKMUX_TEST_BIN" info keepa >&2; return 1; }
  "$BACKMUX_TEST_BIN" end gridterm >/dev/null 2>&1 || true
}

# The tabs: Ctrl-Space r opens on Running, the tab that holds the active
# pane's row. A saved ended process shows in Ended and in Saved, a running
# one in Running. Tab and Shift-Tab switch tabs and wrap around; a click on
# a tab opens it. Rows are matched by their tag box, as a pane's name bar
# outside the window also shows its name.
test_manager_tabs() {
  local c r first
  "$BACKMUX_TEST_BIN" -dw --name tabgone -- sh -c 'echo gone' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait tabgone --exit --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" save tabgone >/dev/null || return 1
  "$BACKMUX_TEST_BIN" detach --name tabrun -- sh -c 'echo TABRUN-UP; exec cat' >/dev/null || return 1
  start_term tabterm tabrun 120 30 || return 1
  "$BACKMUX_TEST_BIN" send tabterm -k C-Space -k r || return 1
  "$BACKMUX_TEST_BIN" wait tabterm --regex 'Running [0-9]+ +Ended [0-9]+ +Saved [0-9]+ +Layouts [0-9]+' --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" screenshot tabterm >&2; return 1; }
  "$BACKMUX_TEST_BIN" wait tabterm --match '□ tabrun ' --timeout 5000 >/dev/null || { echo "Running does not show tabrun" >&2; "$BACKMUX_TEST_BIN" screenshot tabterm >&2; return 1; }
  ! out_has '□ tabgone ' "$BACKMUX_TEST_BIN" screenshot tabterm || { echo "Running shows the ended tabgone" >&2; return 1; }
  # the wheel steps through the rows, as Up and Down do: the first row's
  # launch line, then the last row's
  wait_mouse tabterm || return 1
  for _ in 1 2 3; do "$BACKMUX_TEST_BIN" send tabterm --mouse 'scroll-up,60,15' || return 1; done
  "$BACKMUX_TEST_BIN" wait tabterm --idle 200 --timeout 3000 >/dev/null 2>&1 || true
  first=$("$BACKMUX_TEST_BIN" screenshot tabterm | awk '/recorded run/{print prev; exit} {prev=$0}')
  for _ in 1 2 3; do "$BACKMUX_TEST_BIN" send tabterm --mouse 'scroll-down,60,15' || return 1; done
  "$BACKMUX_TEST_BIN" wait tabterm --idle 200 --timeout 3000 >/dev/null 2>&1 || true
  [ -n "$first" ] && [ "$first" != "$("$BACKMUX_TEST_BIN" screenshot tabterm | awk '/recorded run/{print prev; exit} {prev=$0}')" ] || { echo "the wheel did not step through the rows" >&2; "$BACKMUX_TEST_BIN" screenshot tabterm >&2; return 1; }
  "$BACKMUX_TEST_BIN" send tabterm -k Tab || return 1
  "$BACKMUX_TEST_BIN" wait tabterm --match '□ tabgone ' --timeout 5000 >/dev/null || { echo "Tab did not open Ended" >&2; "$BACKMUX_TEST_BIN" screenshot tabterm >&2; return 1; }
  ! out_has '□ tabrun ' "$BACKMUX_TEST_BIN" screenshot tabterm || { echo "Ended shows the running tabrun" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send tabterm -k Tab || return 1
  "$BACKMUX_TEST_BIN" wait tabterm --match 'Enter Launch' --timeout 5000 >/dev/null || { echo "Saved does not show tabgone" >&2; "$BACKMUX_TEST_BIN" screenshot tabterm >&2; return 1; }
  { out_has '□ tabgone ' "$BACKMUX_TEST_BIN" screenshot tabterm && ! out_has '□ tabrun ' "$BACKMUX_TEST_BIN" screenshot tabterm; } || { echo "Saved shows the wrong rows" >&2; "$BACKMUX_TEST_BIN" screenshot tabterm >&2; return 1; }
  "$BACKMUX_TEST_BIN" send tabterm -k Tab || return 1
  "$BACKMUX_TEST_BIN" wait tabterm --match 'No named layouts.' --timeout 5000 >/dev/null || { echo "Tab did not open Layouts" >&2; "$BACKMUX_TEST_BIN" screenshot tabterm >&2; return 1; }
  "$BACKMUX_TEST_BIN" send tabterm -k Tab || return 1
  "$BACKMUX_TEST_BIN" wait tabterm --match 'No remote machines. n adds one.' --timeout 5000 >/dev/null || { echo "Tab did not open Remotes" >&2; "$BACKMUX_TEST_BIN" screenshot tabterm >&2; return 1; }
  "$BACKMUX_TEST_BIN" send tabterm -k Tab || return 1
  "$BACKMUX_TEST_BIN" wait tabterm --match '□ tabrun ' --timeout 5000 >/dev/null || { echo "Tab did not wrap around to Running" >&2; "$BACKMUX_TEST_BIN" screenshot tabterm >&2; return 1; }
  "$BACKMUX_TEST_BIN" send tabterm -k S-Tab || return 1
  "$BACKMUX_TEST_BIN" wait tabterm --match 'No remote machines. n adds one.' --timeout 5000 >/dev/null || { echo "Shift-Tab did not wrap around to Remotes" >&2; "$BACKMUX_TEST_BIN" screenshot tabterm >&2; return 1; }
  read -r c r < <(screen_pos tabterm ' Ended ') || { "$BACKMUX_TEST_BIN" screenshot tabterm >&2; return 1; }
  "$BACKMUX_TEST_BIN" send tabterm --mouse "click,$((c + 2)),$r" || return 1
  "$BACKMUX_TEST_BIN" wait tabterm --match '□ tabgone ' --timeout 5000 >/dev/null || { echo "a click on Ended did not open it" >&2; "$BACKMUX_TEST_BIN" screenshot tabterm >&2; return 1; }
  "$BACKMUX_TEST_BIN" send tabterm -k Escape || return 1
  wait_gone tabterm 'Record Manager' || return 1
  "$BACKMUX_TEST_BIN" kill tabrun tabterm >/dev/null 2>&1 || true
}

# Over the Record Manager, Ctrl-Space x leaves the terminal, as it does
# anywhere. It once reached the Record Manager as x, which opened an export
# of the selected recording on a paused playback bar.
test_manager_prefix_leaves() {
  "$BACKMUX_TEST_BIN" config set bar-layout "L:windows,zones;R:records" >/dev/null || return 1
  "$BACKMUX_TEST_BIN" detach --size 120 30 --name mgrx -- "$BACKMUX_TEST_REAL_BIN" shell --name mgrsh /bin/sh >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait mgrx --match 'Records' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send mgrx -k C-Space -k r || return 1
  "$BACKMUX_TEST_BIN" wait mgrx --match 'Record Manager' --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" screenshot mgrx >&2; return 1; }
  "$BACKMUX_TEST_BIN" send mgrx -k C-Space -k x || return 1
  "$BACKMUX_TEST_BIN" wait mgrx --exit --timeout 5000 >/dev/null || { echo "Ctrl-Space x over the Record Manager did not leave" >&2; "$BACKMUX_TEST_BIN" screenshot mgrx >&2; return 1; }
  if "$BACKMUX_TEST_BIN" screenshot mgrx 2>/dev/null | grep -q 'PAUSED'; then echo "Ctrl-Space x opened playback" >&2; return 1; fi
  if "$BACKMUX_TEST_BIN" screenshot mgrx 2>/dev/null | grep -q '^backmux: detached'; then echo "leaving the TUI printed a CLI detach notice" >&2; "$BACKMUX_TEST_BIN" screenshot mgrx >&2; return 1; fi
  [ "$("$BACKMUX_TEST_BIN" inspect --format '{{.State.Status}}' mgrsh)" = running ] || { echo "the shell did not keep running" >&2; return 1; }
  "$BACKMUX_TEST_BIN" kill mgrsh >/dev/null 2>&1 || true
}

test_manager_delete() {
  local n
  for n in zapone zaptwo zapthree zapfour zapfive; do
    "$BACKMUX_TEST_BIN" detach --name "$n" -- sh -c 'echo HELLO; exec cat' >/dev/null || return 1
    "$BACKMUX_TEST_BIN" wait "$n" --match HELLO --timeout 5000 || return 1
  done
  "$BACKMUX_TEST_BIN" manager protect zaptwo session || return 1
  "$BACKMUX_TEST_BIN" manager protect zapthree log || return 1
  "$BACKMUX_TEST_BIN" manager protect zapfour recording || return 1
  "$BACKMUX_TEST_BIN" save zapfive || return 1
  "$BACKMUX_TEST_BIN" detach --size 100 22 --name grid -- "$BACKMUX_TEST_REAL_BIN" manager >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait grid --match 'Record Manager' --timeout 5000 || return 1
  "$BACKMUX_TEST_BIN" send grid / zap -k Enter -k C-a -k Delete || return 1
  "$BACKMUX_TEST_BIN" wait grid --match 'Del again' --timeout 5000 || return 1
  "$BACKMUX_TEST_BIN" send grid -k Escape || return 1
  "$BACKMUX_TEST_BIN" wait grid --match '5 tagged' --timeout 5000 || return 1
  "$BACKMUX_TEST_BIN" send grid -k Delete -k Delete || return 1
  "$BACKMUX_TEST_BIN" wait grid --match 'Deleted 1. Skipped 4. Failed 0.' --timeout 8000 || return 1
  ! "$BACKMUX_TEST_BIN" manager show zapone >/dev/null 2>&1 || return 1
  for n in zaptwo zapthree zapfour zapfive; do
    [ "$("$BACKMUX_TEST_BIN" inspect --format '{{.State.Status}}' "$n")" = running ] || return 1
  done
  "$BACKMUX_TEST_BIN" send grid -k Right -k Space -k Delete -k Delete || return 1
  "$BACKMUX_TEST_BIN" wait grid --match 'Deleted 1. Skipped 3. Failed 0.' --timeout 8000 || return 1
  ! "$BACKMUX_TEST_BIN" manager show zapfive >/dev/null 2>&1 || return 1
  "$BACKMUX_TEST_BIN" rm -f grid zaptwo zapthree zapfour >/dev/null || return 1
}

test_manager_delete_own_shell_exits_quietly() {
  "$BACKMUX_TEST_BIN" config set bar-layout "L:windows,zones;R:records" >/dev/null || return 1
  "$BACKMUX_TEST_BIN" detach --size 120 30 --name delhost -- sh -c '"$1" shell --name delself /bin/sh; echo "EXIT=$?"' _ "$BACKMUX_TEST_REAL_BIN" >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait delhost --match 'Records' --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" screenshot delhost >&2; return 1; }
  "$BACKMUX_TEST_BIN" send delhost -k C-Space -k r || return 1
  "$BACKMUX_TEST_BIN" wait delhost --match 'Record Manager' --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" screenshot delhost >&2; return 1; }
  "$BACKMUX_TEST_BIN" send delhost / delself -k Enter -k Delete -k Delete || return 1
  "$BACKMUX_TEST_BIN" wait delhost --match 'Deleted 1. Skipped 0. Failed 0.' --timeout 8000 >/dev/null || { "$BACKMUX_TEST_BIN" screenshot delhost >&2; return 1; }
  "$BACKMUX_TEST_BIN" send delhost -k q || return 1
  "$BACKMUX_TEST_BIN" wait delhost --match 'No terminals are attached here' --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" screenshot delhost >&2; return 1; }
  "$BACKMUX_TEST_BIN" send delhost -k C-Space x || return 1
  "$BACKMUX_TEST_BIN" wait delhost --match 'EXIT=0' --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" screenshot delhost >&2; return 1; }
  if "$BACKMUX_TEST_BIN" screenshot delhost 2>/dev/null | grep -Eq 'cannot reach|process state is unknown|backmux: detached'; then
    echo "erasing own shell in Record Manager printed a post-exit CLI notice" >&2
    "$BACKMUX_TEST_BIN" screenshot delhost >&2
    return 1
  fi
  ! "$BACKMUX_TEST_BIN" manager show delself >/dev/null 2>&1 || return 1
  "$BACKMUX_TEST_BIN" rm -f delhost >/dev/null 2>&1 || true
}

register_manager_grid_tests() {
  run_test "Delete skips protected rows until their boxes are cleared" test_manager_delete
  run_test "Delete of the terminal's own shell in Record Manager exits quietly" test_manager_delete_own_shell_exits_quietly
  run_test "the Record Manager's grid: filter, tag all, toggle tagged rows, tag a range" test_manager_grid_tags_and_toggles
  run_test "the Record Manager's tabs: Running, Ended, Saved, Layouts and Remotes; Tab, Shift-Tab and a click switch them" test_manager_tabs
  run_test "the Record Manager: Ctrl-Space x leaves the terminal and opens no playback" test_manager_prefix_leaves
}
