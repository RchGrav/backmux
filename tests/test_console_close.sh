# tests/test_console_close.sh - a program that closes its terminal and runs
# on: its console closes at once, and every client is let go with what
# happened. Sourced by test_backmux.sh, which registers these with run_test;
# it uses the helpers of test_backmux.sh. Why a file of its own: the 500-line
# rule (AGENTS.md).

# A program that closes its terminal but runs on: the console stops taking
# requests at once (no stall), screenshot shows the last screen and says the program
# still runs, send says why it cannot, and wait --exit still gets the code.
test_console_closed_terminal_is_reported() {
  # On macOS a running session leader keeps its controlling terminal (and
  # cannot drop it: TIOCNOTTY fails), so the terminal stays open until the
  # program exits; the condition only arises on Linux-like systems.
  [ "$(uname -s)" != Darwin ] || skip "a running macOS session leader keeps its terminal"
  local mode start
  for mode in socket fifo; do
    BACKMUX_CONSOLE_TRANSPORT=$mode "$BACKMUX_TEST_BIN" -dt --name "ct$mode" -- /bin/sh -c 'echo before-close; exec </dev/null >/dev/null 2>&1; sleep 3; exit 4' >/dev/null || return 1
    "$BACKMUX_TEST_BIN" wait "ct$mode" --match before-close --timeout 5000 || return 1
    sleep 0.3
    start=$SECONDS
    "$BACKMUX_TEST_BIN" screenshot "ct$mode" >"$TEST_ROOT/ct.out" 2>"$TEST_ROOT/ct.err" || { cat "$TEST_ROOT/ct.err" >&2; return 1; }
    [ $((SECONDS - start)) -le 1 ] || { echo "$mode: screenshot stalled $((SECONDS - start))s" >&2; return 1; }
    grep -qx before-close "$TEST_ROOT/ct.out" && grep -q 'still running' "$TEST_ROOT/ct.err" || { cat "$TEST_ROOT/ct.out" "$TEST_ROOT/ct.err" >&2; return 1; }
    set +e
    "$BACKMUX_TEST_BIN" send "ct$mode" x 2>"$TEST_ROOT/ct.err"; rc=$?
    set -e
    [ "$rc" -eq 8 ] && grep -q 'closed its terminal' "$TEST_ROOT/ct.err" || { cat "$TEST_ROOT/ct.err" >&2; echo "$mode: send rc $rc, want 8" >&2; return 1; }
    [ "$("$BACKMUX_TEST_BIN" wait "ct$mode" --exit --timeout 10000)" = 4 ] || { echo "$mode: wait --exit lost the code" >&2; return 1; }
  done
}

# A send --wait whose wait the console took before the program closed its
# terminal is let go when the console closes, and says so. The program runs
# on, so the answer cannot wait for its exit.
test_send_wait_lets_go_when_the_terminal_closes() {
  [ "$(uname -s)" != Darwin ] || skip "a running macOS session leader keeps its terminal"
  local mode rc start
  for mode in socket fifo; do
    BACKMUX_CONSOLE_TRANSPORT=$mode "$BACKMUX_TEST_BIN" -dt --name "cw$mode" -- sh -c 'echo cw-ready; read x; exec </dev/null >/dev/null 2>&1; exec sleep 30' >/dev/null || return 1
    "$BACKMUX_TEST_BIN" wait "cw$mode" --match cw-ready --timeout 5000 >/dev/null || return 1
    start=$SECONDS
    rc=0; "$BACKMUX_TEST_BIN" send "cw$mode" -k Enter --wait 300 --timeout 15000 2>"$TEST_ROOT/cw.err" || rc=$?
    [ "$rc" -eq 8 ] && grep -q "input sent; cw$mode then closed its terminal" "$TEST_ROOT/cw.err" || { cat "$TEST_ROOT/cw.err" >&2; echo "$mode: send --wait rc $rc, want 8" >&2; return 1; }
    [ $((SECONDS - start)) -le 5 ] || { echo "$mode: send --wait held $((SECONDS - start)) s" >&2; return 1; }
    "$BACKMUX_TEST_BIN" kill "cw$mode" >/dev/null 2>&1 || true
  done
}

# A restart reuses the process's console path, and the previous run's broker
# removes that path after it records the exit. The new run's console is not
# removed with it: with the old broker held there 300 ms (a test build's
# hook), each restarted process still takes requests, in both console modes.
test_restart_keeps_its_console() {
  local mode i
  for mode in socket fifo; do
    export BACKMUX_CONSOLE_TRANSPORT=$mode BACKMUX_TEST_CONSOLE_CLOSE_DELAY_MS=300
    "$BACKMUX_TEST_BIN" -dt --name "rc$mode" -- sh -c 'echo "UP $$"; exec cat' >/dev/null || return 1
    "$BACKMUX_TEST_BIN" wait "rc$mode" --match UP --timeout 5000 >/dev/null || return 1
    for i in 1 2 3; do
      "$BACKMUX_TEST_BIN" restart "rc$mode" >/dev/null || return 1
      sleep 0.6 # past the old broker's hold: without the wait, it has now removed the new console
      "$BACKMUX_TEST_BIN" send "rc$mode" --text "again-$i" -k Enter >/dev/null 2>"$TEST_ROOT/rc.err" ||
        { echo "$mode: restart $i lost its console" >&2; cat "$TEST_ROOT/rc.err" >&2; return 1; }
      "$BACKMUX_TEST_BIN" wait "rc$mode" --match "again-$i" --timeout 5000 >/dev/null || return 1
    done
    "$BACKMUX_TEST_BIN" end "rc$mode" >/dev/null || return 1
  done
}

# Hold the broker while the program exits. An exit notification can
# arrive before the broker reads the last PTY output.
test_wait_final_screen() {
  [ "$(uname -s)" = Linux ] || skip_tool "this test observes exit with a Linux pidfd"
  python3 -c 'import os; os.close(os.pidfd_open(os.getpid()))' 2>/dev/null || skip_tool "pidfd_open unavailable"
  local gate
  gate="$(actor_dir)/gate" || return 1
  as_user mkfifo "$gate" || return 1
  python3 - "$BACKMUX_TEST_BIN" "$gate" <<'PY'
import json, os, select, signal, subprocess, sys
from pathlib import Path

binary, gate = sys.argv[1:]

def run(*args, expect=0):
    p = subprocess.run([binary, *args], text=True, capture_output=True, timeout=8)
    assert p.returncode == expect, (args, p.returncode, p.stdout, p.stderr)
    return p.stdout.strip()

target = run("detach", "--name", "lastframe", "--", "sh", "-c",
             'echo BEGIN; read word <"$1"; echo "END-$word"; exit 19', "sh", gate)
for word in ("first", "second"):
    if word == "second":
        run("recall", target)
    run("wait", target, "--match", "BEGIN", "--timeout", "5s")
    current = json.loads(run("info", "--json", target))
    broker = current["broker_pid"]
    pidfd = os.pidfd_open(current["pid"])
    os.kill(broker, signal.SIGSTOP)
    try:
        Path(gate).write_text(word + "\n")
        assert select.select([pidfd], [], [], 5)[0], "The program did not exit."
        run("wait", target, "--match", "END-first", "--timeout", "150", expect=7)
    finally:
        os.kill(broker, signal.SIGCONT)
        os.close(pidfd)
    run("wait", target, "--regex", "^END-" + word + "$", "--timeout", "5s")
    assert run("wait", target, "--exit", "--timeout", "5s") == "19"
    frame = json.loads(run("screenshot", target, "--json"))
    seq = frame["output_seq"]
    run("wait", target, "--match", "END-" + word, "--since", str(seq - 1))
    run("wait", target, "--match", "END-" + word, "--since", str(seq), expect=8)
    run("wait", target, "--match", "OTHER", "--exit")
    if word == "second":
        assert "END-first" not in frame["lines"]
PY
}
