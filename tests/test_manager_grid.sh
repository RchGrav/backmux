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
  "$BACKMUX_TEST_BIN" wait gridterm --match 'Record Manager · filter keep' --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" peek gridterm >&2; return 1; }
  ! out_has ' gridterm ' "$BACKMUX_TEST_BIN" peek gridterm || { echo "the filter shows a row it does not match" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send gridterm -k C-a || return 1
  "$BACKMUX_TEST_BIN" wait gridterm --match '3 tagged' --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" peek gridterm >&2; return 1; }
  "$BACKMUX_TEST_BIN" send gridterm -k Right -k Right ' ' || return 1
  "$BACKMUX_TEST_BIN" wait gridterm --match 'Changed 3 rows.' --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" peek gridterm >&2; return 1; }
  for n in keepa keepb keepc; do grid_log_kept "$n" || { echo "the log of $n is not kept" >&2; return 1; }; done
  "$BACKMUX_TEST_BIN" send gridterm ' ' || return 1
  for _ in $(seq 1 50); do grid_log_kept keepb || break; sleep 0.1; done
  for n in keepa keepb keepc; do
    ! grid_log_kept "$n" || { echo "the log of $n is still kept" >&2; return 1; }
    "$BACKMUX_TEST_BIN" logs "$n" | grep -qx "$n" || { echo "a toggle removed the log of $n" >&2; return 1; }
  done
  "$BACKMUX_TEST_BIN" send gridterm -k Left -k Left -k C-a || return 1
  for _ in $(seq 1 50); do out_has 'tagged' "$BACKMUX_TEST_BIN" peek gridterm || break; sleep 0.1; done
  ! out_has 'tagged' "$BACKMUX_TEST_BIN" peek gridterm || { echo "a second Ctrl-A did not untag the rows" >&2; return 1; }
  "$BACKMUX_TEST_BIN" send gridterm -k Up -k Up -k S-Down || return 1
  "$BACKMUX_TEST_BIN" wait gridterm --match '2 tagged' --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" peek gridterm >&2; return 1; }
  "$BACKMUX_TEST_BIN" send gridterm -k Escape || return 1
  "$BACKMUX_TEST_BIN" wait gridterm --regex '─ Record Manager ─' --timeout 5000 >/dev/null || { echo "Esc did not clear the filter" >&2; return 1; }
  # e opens the edit form: Multiple instances turns on with Space, and a
  # typed working folder pins the directory; Enter saves both
  "$BACKMUX_TEST_BIN" send gridterm / keepa -k Enter e || return 1
  "$BACKMUX_TEST_BIN" wait gridterm --match 'Edit keepa' --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" peek gridterm >&2; return 1; }
  dir=$(actor_dir) || return 1
  "$BACKMUX_TEST_BIN" send gridterm -k Down -k Down -k Down "$dir" -k Down -k Down ' ' -k Enter || return 1
  "$BACKMUX_TEST_BIN" wait gridterm --match 'Saved the launch settings.' --timeout 5000 >/dev/null || { "$BACKMUX_TEST_BIN" peek gridterm >&2; return 1; }
  out_has '^multi: *on' "$BACKMUX_TEST_BIN" info keepa || { "$BACKMUX_TEST_BIN" info keepa >&2; return 1; }
  out_has "^working: *$(cd "$dir" && pwd -P)\$" "$BACKMUX_TEST_BIN" info keepa || { "$BACKMUX_TEST_BIN" info keepa >&2; return 1; }
  "$BACKMUX_TEST_BIN" end gridterm >/dev/null 2>&1 || true
}
