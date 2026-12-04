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
