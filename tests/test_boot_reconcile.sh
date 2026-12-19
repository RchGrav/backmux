# Prior-boot reconciliation of local unstamped records.
# Sourced by tests/test_backmux.sh, which registers it with run_test.

file_stamp() {
  python3 -c 'import os,sys; s=os.stat(sys.argv[1]); print(f"{s.st_ino}:{s.st_mtime_ns}")' "$1"
}

kill_record_hard() {
  local rec="$1" pid broker
  pid=$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1])).get("pid",""))' "$rec")
  broker=$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1])).get("broker_pid",""))' "$rec")
  [ -n "$broker" ] && kill -KILL "$broker" 2>/dev/null || true
  [ -n "$pid" ] && kill -KILL "$pid" 2>/dev/null || true
  sleep 0.2
}

# A local unstamped running terminal record from a prior boot with a dead
# console/<id>.sock is stamped state="lost" (exit_code null, no fabricated exit)
# and its dead console socket is unlinked on the new boot; inspect reports
# state="lost" and exit_code=null cleanly; repeated commands do not rewrite the
# already-stamped record; and the Record Manager lists it under Ended as Lost.
test_prior_boot_reconciles_local_record_and_manager() {
  local bootfile store id rec sock stamp1 stamp2
  bootfile="$TEST_ROOT/reconcile_boot_id"
  store="$HOME/.local/state/backmux"
  printf 'boot-old\n' >"$bootfile" || return 1

  id=$(BACKMUX_BOOT_ID_PATH="$bootfile" "$BACKMUX_TEST_BIN" -dt --name oldterm -- sh -c 'echo OLDTERM-UP; exec cat' </dev/null 2>&1 | extract_id) || return 1
  [ -n "$id" ] || return 1
  BACKMUX_BOOT_ID_PATH="$bootfile" "$BACKMUX_TEST_BIN" wait oldterm --match 'OLDTERM-UP' --timeout 5000 >/dev/null || return 1

  rec="$store/$id.json"
  sock="$store/console/$id.sock"
  [ -f "$rec" ] && [ -e "$sock" ] || { echo "missing record or console socket before simulated reboot" >&2; return 1; }

  # Simulate sudden reboot: kill broker and target without exit stamp or socket cleanup.
  kill_record_hard "$rec"
  python3 -c 'import json,sys
d=json.load(open(sys.argv[1]))
assert d.get("state") == "running", d
assert "exit_code" not in d, d' "$rec" || return 1
  [ -e "$sock" ] || { echo "socket disappeared before boot switch" >&2; return 1; }

  # Switch to a new boot and trigger reconciliation via plain list.
  printf 'boot-new\n' >"$bootfile" || return 1
  BACKMUX_BOOT_ID_PATH="$bootfile" "$BACKMUX_TEST_BIN" list >/dev/null || return 1

  # Record JSON must be stamped "lost" with no exit_code/term_signal, and socket unlinked.
  python3 -c 'import json,sys
d=json.load(open(sys.argv[1]))
assert d.get("state") == "lost", ("expected state=lost", d.get("state"))
assert "exit_code" not in d, ("unexpected exit_code", d.get("exit_code"))
assert "term_signal" not in d, ("unexpected term_signal", d.get("term_signal"))
assert d.get("boot_id") == "boot-old", d' "$rec" || return 1
  [ ! -e "$sock" ] && [ ! -L "$sock" ] || { echo "dead console socket was not unlinked: $sock" >&2; return 1; }

  # backmux inspect must report state="lost", exit_code=null, and no stale recorded_state.
  BACKMUX_BOOT_ID_PATH="$bootfile" "$BACKMUX_TEST_BIN" inspect oldterm >"$TEST_ROOT/oldterm.inspect.json" || return 1
  python3 -c 'import json,sys
arr=json.load(open(sys.argv[1]))
assert len(arr) == 1, arr
d=arr[0]
assert d["state"] == "lost", d
assert d["exit_code"] is None, d
assert "recorded_state" not in d, d
assert d["State"]["Status"] == "lost", d["State"]
assert d["State"]["Running"] is False, d["State"]
assert d["State"]["ExitCode"] is None, d["State"]' "$TEST_ROOT/oldterm.inspect.json" || { cat "$TEST_ROOT/oldterm.inspect.json" >&2; return 1; }

  # Idempotency: subsequent list, inspect, info, and purge must not rewrite the stamped record.
  stamp1=$(file_stamp "$rec") || return 1
  sleep 0.05
  BACKMUX_BOOT_ID_PATH="$bootfile" "$BACKMUX_TEST_BIN" list all >/dev/null || return 1
  BACKMUX_BOOT_ID_PATH="$bootfile" "$BACKMUX_TEST_BIN" inspect oldterm >/dev/null || return 1
  BACKMUX_BOOT_ID_PATH="$bootfile" "$BACKMUX_TEST_BIN" info oldterm >/dev/null || return 1
  BACKMUX_BOOT_ID_PATH="$bootfile" "$BACKMUX_TEST_BIN" purge >/dev/null 2>&1 || return 1
  stamp2=$(file_stamp "$rec") || return 1
  [ "$stamp1" = "$stamp2" ] || { echo "already-stamped record was rewritten: $stamp1 -> $stamp2" >&2; return 1; }

  # Record Manager must show oldterm under Ended (Running 0, Ended 1) with state Lost.
  BACKMUX_BOOT_ID_PATH="$bootfile" "$BACKMUX_TEST_BIN" detach --size 100 22 --name mgrboot -- "$BACKMUX_TEST_REAL_BIN" manager >/dev/null || return 1
  BACKMUX_BOOT_ID_PATH="$bootfile" "$BACKMUX_TEST_BIN" wait mgrboot --match 'Record Manager' --timeout 5000 >/dev/null || { BACKMUX_BOOT_ID_PATH="$bootfile" "$BACKMUX_TEST_BIN" screenshot mgrboot >&2; return 1; }
  BACKMUX_BOOT_ID_PATH="$bootfile" "$BACKMUX_TEST_BIN" send mgrboot / oldterm -k Enter || return 1
  BACKMUX_BOOT_ID_PATH="$bootfile" "$BACKMUX_TEST_BIN" wait mgrboot --match 'Record Manager · filter oldterm' --timeout 5000 >/dev/null || { BACKMUX_BOOT_ID_PATH="$bootfile" "$BACKMUX_TEST_BIN" screenshot mgrboot >&2; return 1; }
  # Filtered counts must be Running 0 and Ended 1.
  out_has 'Running 0 .*Ended 1' env BACKMUX_BOOT_ID_PATH="$bootfile" "$BACKMUX_TEST_BIN" screenshot mgrboot || { echo "expected Running 0 and Ended 1 for lost record" >&2; BACKMUX_BOOT_ID_PATH="$bootfile" "$BACKMUX_TEST_BIN" screenshot mgrboot >&2; return 1; }
  # Ensure we are on Ended tab and verify oldterm displays Lost (not Running or a fake exit code).
  for _ in 1 2 3; do out_has '□ oldterm ' env BACKMUX_BOOT_ID_PATH="$bootfile" "$BACKMUX_TEST_BIN" screenshot mgrboot && break; BACKMUX_BOOT_ID_PATH="$bootfile" "$BACKMUX_TEST_BIN" send mgrboot -k Tab; sleep 0.2; done
  out_has '□ oldterm .*Lost' env BACKMUX_BOOT_ID_PATH="$bootfile" "$BACKMUX_TEST_BIN" screenshot mgrboot || { echo "Ended tab did not display Lost state for oldterm" >&2; BACKMUX_BOOT_ID_PATH="$bootfile" "$BACKMUX_TEST_BIN" screenshot mgrboot >&2; return 1; }
  BACKMUX_BOOT_ID_PATH="$bootfile" "$BACKMUX_TEST_BIN" end mgrboot >/dev/null 2>&1 || true
  BACKMUX_BOOT_ID_PATH="$bootfile" "$BACKMUX_TEST_BIN" purge lost >/dev/null 2>&1 || true
}

# Remote records (host set) from a different boot_id must NEVER be stamped or
# have their sockets unlinked by local prior-boot reconciliation, and symlinks
# in console/ must NEVER be followed or unlinked.
test_prior_boot_skips_remote_and_symlinks() {
  local bootfile store rid lid rrec rsock lrec lsock sentinel rstamp1 rstamp2
  bootfile="$TEST_ROOT/reconcile_boot_remote"
  store="$HOME/.local/state/backmux"
  printf 'boot-old\n' >"$bootfile" || return 1

  rid=$(BACKMUX_BOOT_ID_PATH="$bootfile" "$BACKMUX_TEST_BIN" -dt --name remrec -- sh -c 'echo REM-UP; exec cat' </dev/null 2>&1 | extract_id) || return 1
  BACKMUX_BOOT_ID_PATH="$bootfile" "$BACKMUX_TEST_BIN" wait remrec --match 'REM-UP' --timeout 5000 >/dev/null || return 1
  lid=$(BACKMUX_BOOT_ID_PATH="$bootfile" "$BACKMUX_TEST_BIN" -dt --name symrec -- sh -c 'echo SYM-UP; exec cat' </dev/null 2>&1 | extract_id) || return 1
  BACKMUX_BOOT_ID_PATH="$bootfile" "$BACKMUX_TEST_BIN" wait symrec --match 'SYM-UP' --timeout 5000 >/dev/null || return 1

  rrec="$store/$rid.json"
  rsock="$store/console/$rid.sock"
  lrec="$store/$lid.json"
  lsock="$store/console/$lid.sock"
  kill_record_hard "$rrec"
  kill_record_hard "$lrec"

  # Mark rid as a remote record (host set) from boot-old.
  python3 -c 'import json,sys
p=sys.argv[1]
d=json.load(open(p))
d["host"]="remotebox"
with open(p,"w") as f: json.dump(d,f,indent=2)' "$rrec" || return 1

  # Replace lid's console socket with a symlink pointing to an external sentinel file.
  sentinel="$TEST_ROOT/sentinel_must_stay"
  printf 'keep\n' >"$sentinel" || return 1
  rm -f "$lsock" && ln -s "$sentinel" "$lsock" || return 1

  rstamp1=$(file_stamp "$rrec") || return 1
  sleep 0.05

  # Switch to boot-new and run list all + inspect + purge.
  printf 'boot-new\n' >"$bootfile" || return 1
  BACKMUX_BOOT_ID_PATH="$bootfile" "$BACKMUX_TEST_BIN" list all >/dev/null || return 1
  BACKMUX_BOOT_ID_PATH="$bootfile" "$BACKMUX_TEST_BIN" inspect remrec >/dev/null || return 1
  BACKMUX_BOOT_ID_PATH="$bootfile" "$BACKMUX_TEST_BIN" purge >/dev/null 2>&1 || return 1

  # Remote record must remain unstamped and untouched on disk, with its socket intact.
  rstamp2=$(file_stamp "$rrec") || return 1
  [ "$rstamp1" = "$rstamp2" ] || { echo "remote record was modified by local boot reconciliation" >&2; return 1; }
  python3 -c 'import json,sys
d=json.load(open(sys.argv[1]))
assert d.get("state") == "running", ("remote record was stamped", d.get("state"))
assert d.get("host") == "remotebox", d' "$rrec" || return 1
  [ -e "$rsock" ] || { echo "remote record console socket was unlinked" >&2; return 1; }

  # Local record was stamped lost, while the symlink and its sentinel target stay untouched.
  python3 -c 'import json,sys
d=json.load(open(sys.argv[1]))
assert d.get("state") == "lost", d
assert "exit_code" not in d, d' "$lrec" || return 1
  [ -L "$lsock" ] || { echo "symlink in console dir was unlinked" >&2; return 1; }
  [ -f "$sentinel" ] && [ "$(cat "$sentinel")" = "keep" ] || { echo "symlink target was affected" >&2; return 1; }
}

register_boot_reconcile_tests() {
  run_test "prior-boot local unstamped records are stamped lost, sockets unlinked, idempotent, and shown under Ended/Lost" test_prior_boot_reconciles_local_record_and_manager
  run_test "prior-boot reconciliation never touches remote records or follows console symlinks" test_prior_boot_skips_remote_and_symlinks
}
