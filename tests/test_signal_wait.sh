# tests/test_signal_wait.sh - backmux end waits for the program's exit on an
# event (the record folder, the program's pid), not on a timer. Sourced by
# test_backmux.sh, which registers these with run_test; it uses the helpers of
# test_backmux.sh. Why a file of its own: the 500-line rule (AGENTS.md).

# A program that takes 1.5 s to exit after the end signal: backmux end returns
# once it has exited and, while it waits, wakes only for events. A 50 ms timer
# made it switch at least 30 times; the count also bounds the time it took.
test_end_waits_on_events() {
  [ "$(uname -s)" = Linux ] || skip "voluntary context switches are counted from Linux getrusage"
  command -v python3 >/dev/null 2>&1 || skip "python3 is not installed"
  "$BACKMUX_TEST_BIN" -dt --name slowend -- sh -c 'trap "sleep 1.5; exit 0" HUP TERM; echo ready; while :; do sleep 1; done' >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait slowend --match ready --timeout 5000 >/dev/null || return 1
  python3 - "$BACKMUX_TEST_BIN" >"$TEST_ROOT/end.out" <<'PY' || { cat "$TEST_ROOT/end.out" >&2; return 1; }
import resource, subprocess, sys, time
before = resource.getrusage(resource.RUSAGE_CHILDREN).ru_nvcsw
start = time.monotonic()
rc = subprocess.run([sys.argv[1], "end", "slowend"], stdout=subprocess.DEVNULL).returncode
took = time.monotonic() - start
switches = resource.getrusage(resource.RUSAGE_CHILDREN).ru_nvcsw - before
print(f"rc={rc} took={took:.2f}s switches={switches}")
sys.exit(0 if rc == 0 and 1.0 <= took < 5 and switches <= 15 else 1)
PY
  [ "$("$BACKMUX_TEST_BIN" wait slowend --exit --timeout 2000)" = 0 ] || { echo "slowend did not exit with 0" >&2; return 1; }
}
