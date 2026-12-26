# purge all: ending a board of shells, and running inside one of them.
# Sourced by tests/test_terminal.sh; uses steady_s from there.

# purge all ends a board of shells at once: each is hung up, and all are
# asked before any is waited for (33 shells once took 3 minutes). Run inside
# one of them, it ends the others first, then its own shell from a session
# of its own, and still removes every record: it used to be hung up with its
# shell part way through, leaving processes running and records behind.
test_purge_all_waits_once() {
  local i start took
  for i in 1 2 3; do
    "$BACKMUX_TEST_BIN" -dt --name "pa$i" -- bash --norc </dev/null >/dev/null || return 1
  done
  "$BACKMUX_TEST_BIN" wait pa3 --idle 300 --timeout 3000 >/dev/null 2>&1 || true
  start=$(steady_s)
  "$BACKMUX_TEST_BIN" purge all </dev/null >/dev/null 2>"$TEST_ROOT/paw.err" || { cat "$TEST_ROOT/paw.err" >&2; return 1; }
  took=$(($(steady_s) - start))
  out_has 'Stopped 3 processes' cat "$TEST_ROOT/paw.err" || { echo "purge all did not say it stopped the three" >&2; cat "$TEST_ROOT/paw.err" >&2; return 1; }
  ! out_has ' pa[123]$' "$BACKMUX_TEST_BIN" list all || { echo "purge all left a shell" >&2; return 1; }
  [ "$took" -lt 4 ] || { echo "purge all took $took s for three shells" >&2; return 1; }

  for i in 1 2 3 4 5 6; do
    "$BACKMUX_TEST_BIN" -dt --name "pb$i" -- bash --norc </dev/null >/dev/null || return 1
  done
  # The delay lets the record show it running, as for a shell someone types in.
  "$BACKMUX_TEST_BIN" -dt --name inside -- sh -c "sleep 1; \"$BACKMUX_TEST_REAL_BIN\" purge all; sleep 30" </dev/null >/dev/null || return 1
  for i in $(seq 1 100); do
    [ "$("$BACKMUX_TEST_BIN" list all | tail -n +2 | wc -l)" -eq 0 ] && break
    sleep 0.1
  done
  [ "$("$BACKMUX_TEST_BIN" list all | tail -n +2 | wc -l)" -eq 0 ] ||
    { echo "purge all run inside a process left these" >&2; "$BACKMUX_TEST_BIN" list all >&2; return 1; }
}

test_purge_exited_shell_jobs() {
  local job file
  file="$(actor_dir)/job.pid" || return 1
  "$BACKMUX_TEST_BIN" -dt --name jobowner -- bash --norc >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send jobowner "trap '' HUP; sleep 600 </dev/null >/dev/null 2>&1 & echo \$! >'$file'; disown; exit 17" --enter || return 1
  [ "$("$BACKMUX_TEST_BIN" wait jobowner --exit --timeout 5000)" = 17 ] || return 1
  job=$(cat "$file") || return 1
  "$BACKMUX_TEST_BIN" purge || return 1
  kill -0 "$job" && out_has jobowner "$BACKMUX_TEST_BIN" ps || return 1
  "$BACKMUX_TEST_BIN" purge all || return 1
  ! ps -p "$job" -o stat= | grep -q '^[^Z]' || return 1
  ! out_has jobowner "$BACKMUX_TEST_BIN" ps -a
}

test_purge_detached_screens() {
  local dir="$HOME/.local/state/backmux" ext id
  ensure_user_fixture_store || return 1
  for id in aaaaaaaaaaaa bbbbbbbbbbbb cccccccccccc dddddddddddd eeeeeeeeeeee; do
    mkdir -p "$dir/$id.pinot/0000000000000000" || return 1
    echo chunk >"$dir/$id.pinot/0000000000000000/0_0" || return 1
    for ext in th6 th6.tail th6.closing; do
      echo legacy >"$dir/$id.$ext" || return 1
    done
  done
  echo archive >"$dir/bbbbbbbbbbbb.runs"
  echo '{"log_protected":false,"recording_protected":true}' >"$dir/cccccccccccc.history"
  echo '{"log_protected":false,"recording_protected":false}' >"$dir/dddddddddddd.history"
  touch "$dir/.eeeeeeeeeeee.reserve"
  actor_chown "$dir" || return 1
  "$BACKMUX_TEST_BIN" purge all </dev/null || return 1
  for id in cccccccccccc eeeeeeeeeeee; do
    [ -s "$dir/$id.pinot/0000000000000000/0_0" ] || return 1
    for ext in th6 th6.tail th6.closing; do
      [ -s "$dir/$id.$ext" ] || return 1
    done
  done
  for id in aaaaaaaaaaaa bbbbbbbbbbbb dddddddddddd; do
    [ ! -e "$dir/$id.pinot" ] || return 1
    for ext in th6 th6.tail th6.closing; do
      [ ! -e "$dir/$id.$ext" ] || return 1
    done
  done
  [ ! -e "$dir/bbbbbbbbbbbb.runs" ] && [ -s "$dir/cccccccccccc.history" ] && [ ! -e "$dir/dddddddddddd.history" ]
}
