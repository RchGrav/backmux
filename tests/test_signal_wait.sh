# tests/test_signal_wait.sh - backmux end and wait --exit wait for the program's exit on an
# event (the record folder, the program's pid), not on a timer. Sourced by
# test_backmux.sh, which calls register_signal_wait_tests; it uses the helpers of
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

# backmux wait --exit for a terminal process and for an --rm process (removed
# once its exit is stamped): it prints the exit code once the program exits,
# 2.5 s after it starts, and while it waits it wakes only for events. A 100 ms
# timer made it switch at least 25 times; events, 2 to 13 times (as root).
test_wait_exit_waits_on_events() {
  [ "$(uname -s)" = Linux ] || skip "voluntary context switches are counted from Linux getrusage"
  command -v python3 >/dev/null 2>&1 || skip "python3 is not installed"
  python3 - "$BACKMUX_TEST_BIN" >"$TEST_ROOT/wait-exit.out" <<'PY' || { cat "$TEST_ROOT/wait-exit.out" >&2; return 1; }
import resource, subprocess, sys, time
bm, bad = sys.argv[1], 0
for name, mode, want in (("slowexit", "-dt", "3"), ("slowrm", "-d", "4")):
    extra = ["--rm"] if name == "slowrm" else []
    subprocess.run([bm, mode, *extra, "--name", name, "--", "sh", "-c", f"sleep 2.5; exit {want}"],
                   stdout=subprocess.DEVNULL, check=True)
    before = resource.getrusage(resource.RUSAGE_CHILDREN).ru_nvcsw
    start = time.monotonic()
    p = subprocess.run([bm, "wait", name, "--exit", "--timeout", "8000"], capture_output=True, text=True)
    took = time.monotonic() - start
    switches = resource.getrusage(resource.RUSAGE_CHILDREN).ru_nvcsw - before
    print(f"{name}: printed={p.stdout.strip()!r} rc={p.returncode} took={took:.2f}s switches={switches} {p.stderr.strip()}")
    if p.stdout.strip() != want or p.returncode != 0 or not 1.5 <= took < 7 or switches > 18:
        bad = 1
sys.exit(bad)
PY
  if out_has slowrm "$BACKMUX_TEST_BIN" ps -a; then echo "the --rm process was not removed" >&2; return 1; fi
}

# inbox --wait sleeps on events: with nothing unread it wakes at its deadline,
# not on a timer, and a reply ends it at once. Every msg and inbox call runs
# from one python process, since the operator inbox name follows the sender.
test_inbox_wait_on_events() {
  cat > "$TEST_ROOT/inev.sh" <<SH
#!/bin/sh
echo ready
while IFS= read -r line; do
  who=\$(printf '%s' "\$line" | sed -n 's/^\[msg from \([a-z0-9_-]*\) to .*/\1/p')
  [ -n "\$who" ] && "$BACKMUX_TEST_REAL_BIN" msg "\$who" "pong" >/dev/null 2>&1
done
SH
  chmod 755 "$TEST_ROOT/inev.sh"
  "$BACKMUX_TEST_BIN" -dt --name inev -- "$TEST_ROOT/inev.sh" >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait inev --match ready --timeout 8000 >/dev/null || return 1
  python3 - "$BACKMUX_TEST_BIN" <<'PY' || { "$BACKMUX_TEST_BIN" end inev >/dev/null 2>&1; return 1; }
import os, resource, subprocess, sys, time
bm = sys.argv[1]
env = dict(os.environ, BACKMUX_ID="", BACKMUX_NAME="")
def run(*args, timeout=15):
    return subprocess.run([bm, *args], env=env, capture_output=True, text=True, timeout=timeout)
r = run("msg", "inev", "hello")
assert r.returncode == 0 and "outside any managed process" in r.stderr, r
import re
name = re.search(r"sender ([a-z0-9_-]+) is outside", r.stderr).group(1)
r = run("inbox", "--wait", "--timeout", "8000")
assert r.returncode == 0 and "pong" in r.stdout, r
before = resource.getrusage(resource.RUSAGE_CHILDREN).ru_nvcsw
t0 = time.monotonic()
r = run("inbox", "--wait", "--timeout", "5000")
took = time.monotonic() - t0
switches = resource.getrusage(resource.RUSAGE_CHILDREN).ru_nvcsw - before
assert r.returncode == 7, r
assert 4.5 <= took < 9, f"the empty wait took {took:.2f} s"
# events: a few switches; a 200 ms timer makes 25 in 5 s
assert switches <= 18, f"{switches} voluntary context switches in a 5 s wait with nothing to read"
p = subprocess.Popen([bm, "inbox", "--wait", "--timeout", "10000"], env=env, stdout=subprocess.PIPE, text=True)
t0 = time.monotonic()
assert run("msg", "inev", "again").returncode == 0
out, _ = p.communicate(timeout=15)
took = time.monotonic() - t0
assert p.returncode == 0 and "pong" in out, (p.returncode, out)
assert took < 3, f"the reply took {took:.2f} s to end the wait"
# Use the first printed line as a barrier before creating a credential.
import selectors
monitor = subprocess.Popen([bm, "monitor", "--timeout", "10000"], env=env,
                           stdout=subprocess.PIPE, text=True)
def read_line():
    with selectors.DefaultSelector() as ready:
        ready.register(monitor.stdout, selectors.EVENT_READ)
        assert ready.select(5), "monitor missed a message"
        return monitor.stdout.readline()
try:
    assert run("msg", name, "start monitoring").returncode == 0
    assert "start monitoring" in read_line()
    token = "inbox-example-value"
    subprocess.run([bm, "vault", "create", "inbox-test"], env=env, input=token, text=True, check=True)
    assert run("msg", name, "check " + token).returncode == 0
    for value in (read_line(), run("inbox").stdout):
        assert "[secret:inbox-test]" in value and token not in value
finally:
    monitor.terminate()
    monitor.wait(timeout=5)
    run("vault", "delete", "inbox-test")
PY
  "$BACKMUX_TEST_BIN" end inev >/dev/null 2>&1 || true
}

# end on several gives processes that ignore SIGTERM their 5 seconds without
# waking on a timer: it sleeps until one of them ends or the time is up.
test_end_several_waits_on_events() {
  [ "$(uname -s)" = Linux ] || skip "voluntary context switches are counted from Linux getrusage"
  command -v python3 >/dev/null 2>&1 || skip "python3 is not installed"
  local i
  for i in 1 2; do
    "$BACKMUX_TEST_BIN" -dw --name "evstub$i" -- /bin/sh -c 'trap "" TERM HUP; while :; do sleep 30; done' >/dev/null || return 1
  done
  python3 - "$BACKMUX_TEST_BIN" <<'PY' || return 1
import resource, subprocess, sys, time
before = resource.getrusage(resource.RUSAGE_CHILDREN).ru_nvcsw
start = time.monotonic()
p = subprocess.run([sys.argv[1], "end", "evstub1", "evstub2"], capture_output=True, text=True)
took = time.monotonic() - start
switches = resource.getrusage(resource.RUSAGE_CHILDREN).ru_nvcsw - before
print(f"end: rc={p.returncode} took={took:.2f}s switches={switches} {p.stderr.strip()}")
sys.exit(0 if p.returncode == 0 and 4 <= took < 10 and switches <= 40 else 1)
PY
  "$BACKMUX_TEST_BIN" delete evstub1 evstub2 >/dev/null 2>&1 || true
}

# end on several, where each program dies at the signal and another process
# of its group exits 1 s later: end returns once both groups are gone, not
# at the 5 s limit.
test_end_several_waits_for_groups() {
  local i
  for i in 1 2; do
    "$BACKMUX_TEST_BIN" -d --name "evgrp$i" -- /bin/sh -c '(trap "sleep 1; exit 0" TERM; sleep 30 & wait) & exec sleep 30' >/dev/null || return 1
  done
  sleep 0.3 # each group's subshell has set its trap
  python3 - "$BACKMUX_TEST_BIN" <<'PY' || return 1
import subprocess, sys, time
start = time.monotonic()
p = subprocess.run([sys.argv[1], "end", "evgrp1", "evgrp2"], capture_output=True, text=True)
took = time.monotonic() - start
print(f"end: rc={p.returncode} took={took:.2f}s {p.stderr.strip()}")
sys.exit(0 if p.returncode == 0 and 0.8 <= took < 3.5 else 1)
PY
  "$BACKMUX_TEST_BIN" delete evgrp1 evgrp2 >/dev/null 2>&1 || true
}

# An --rm process whose program exits while another process of its group
# runs on to 2 s: the watcher keeps the record, sleeps while only that
# process runs (Linux: counted), and removes the record once it has ended.
# That process writes to /dev/null, not the log, so its exit closes nothing
# in the record folder; and nothing else may remove the record here
# (backmux wait --exit would). Two cases: the program exits after the
# watcher starts (0.3 s), and before (at once; Linux then reports the pid
# as invalid, not gone, while its group lives).
rm_group_case() {
  local out id json
  out=$("$BACKMUX_TEST_BIN" -d --rm --name rmgrp -- /bin/sh -c "sleep 2 >/dev/null 2>&1 & $1 exit 0" 2>&1) ||
    { printf '%s\n' "$out" >&2; return 1; }
  id=$(printf '%s\n' "$out" | extract_id)
  json=$(record_path "$id" "$HOME/.local/state/backmux") || { printf '%s\n' "$out" >&2; return 1; }
  sleep 0.8
  [ -f "$json" ] || { echo "--rm removed the record while its group still ran" >&2; return 1; }
  if [ -d /proc/self ] && command -v python3 >/dev/null 2>&1; then
    python3 - <<'PY' || return 1
import os, sys, time
def switches():
    found = {}
    for pid in filter(str.isdigit, os.listdir("/proc")):
        try:
            if b"rmgrp" not in open(f"/proc/{pid}/cmdline", "rb").read().split(b"\0"):
                continue
            for line in open(f"/proc/{pid}/status"):
                if line.startswith("voluntary_ctxt_switches:"):
                    found[pid] = int(line.split()[1])
        except OSError:
            pass
    return found
a = switches()
time.sleep(0.8)
b = switches()
woke = {p: b[p] - a[p] for p in a if p in b}
print(f"watcher wakeups in 0.8 s with only the leftover process running: {woke}")
sys.exit(0 if woke and max(woke.values()) <= 1 else 1)
PY
  else
    sleep 0.8
  fi
  sleep 0.6 # the group's sleep 2 has ended
  path_absent_soon "$json" || { echo "--rm did not remove $json after its group ended" >&2; return 1; }
}

test_rm_watcher_waits_for_the_group() {
  rm_group_case 'sleep 0.3;' || { echo "(program exits after the watcher starts)" >&2; return 1; }
  rm_group_case '' || { echo "(program exits before the watcher starts)" >&2; return 1; }
}

# The watcher that removes a detached --rm process when it ends sleeps until
# then: no Backmux process of it wakes on a timer while it runs.
test_rm_watcher_waits_on_events() {
  [ "$(uname -s)" = Linux ] || skip "voluntary context switches are read from Linux /proc"
  command -v python3 >/dev/null 2>&1 || skip "python3 is not installed"
  "$BACKMUX_TEST_BIN" -d --rm --name rmwatch -- sleep 4 >/dev/null || return 1
  python3 - <<'PY' || return 1
import os, sys, time
def switches():
    found = {}
    for pid in filter(str.isdigit, os.listdir("/proc")):
        try:
            if b"rmwatch" not in open(f"/proc/{pid}/cmdline", "rb").read().split(b"\0"):
                continue
            for line in open(f"/proc/{pid}/status"):
                if line.startswith("voluntary_ctxt_switches:"):
                    found[pid] = int(line.split()[1])
        except OSError:
            pass
    return found
a = switches()
time.sleep(1.5)
b = switches()
woke = {p: b[p] - a[p] for p in a if p in b}
print(f"wakeups in 1.5 s per Backmux process of rmwatch: {woke}")
sys.exit(0 if woke and max(woke.values()) <= 1 else 1)
PY
  "$BACKMUX_TEST_BIN" wait rmwatch --exit --timeout 8000 >/dev/null || return 1
}

# Killing an interactive shell pane sends SIGKILL across the managed session,
# including job-control children that bash placed in their own process group,
# without a spurious escaped-process-group warning.
test_kill_kills_interactive_shell_job_control_children() {
  command -v bash >/dev/null 2>&1 || skip "bash is not installed"
  local pidfile child_pid err_out
  pidfile="$(actor_dir)/sleep.pid" || return 1
  "$BACKMUX_TEST_BIN" detach --name killsh -- bash --norc --noprofile -i >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait killsh --idle 150 --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send killsh "sh -c 'echo \$\$ > \"$pidfile\"; echo CHILD_READY; exec sleep 60'" --enter >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait killsh --regex '^CHILD_READY$' --timeout 5000 >/dev/null || return 1
  child_pid=$(cat "$pidfile" 2>/dev/null || true)
  [ -n "$child_pid" ] && kill -0 "$child_pid" 2>/dev/null || { echo "child sleep did not start (pid='$child_pid')" >&2; return 1; }
  err_out=$("$BACKMUX_TEST_BIN" kill killsh 2>&1 >/dev/null) || { echo "backmux kill failed: $err_out" >&2; kill -9 "$child_pid" 2>/dev/null || true; return 1; }
  if printf '%s\n' "$err_out" | grep -q 'escaped process-group'; then
    echo "unexpected escaped process-group warning: $err_out" >&2
    kill -9 "$child_pid" 2>/dev/null || true
    return 1
  fi
  if kill -0 "$child_pid" 2>/dev/null; then
    echo "job-control child pid $child_pid survived backmux kill" >&2
    kill -9 "$child_pid" 2>/dev/null || true
    return 1
  fi
}

# Ending an interactive shell pane signals the whole managed session,
# terminating job-control children in their own process group without warnings.
test_end_kills_interactive_shell_job_control_children() {
  command -v bash >/dev/null 2>&1 || skip "bash is not installed"
  local pidfile child_pid err_out
  pidfile="$(actor_dir)/end-sleep.pid" || return 1
  "$BACKMUX_TEST_BIN" detach --name endsh -- bash --norc --noprofile -i >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait endsh --idle 150 --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send endsh "sh -c 'echo \$\$ > \"$pidfile\"; echo END_READY; exec sleep 60'" --enter >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait endsh --regex '^END_READY$' --timeout 5000 >/dev/null || return 1
  child_pid=$(cat "$pidfile" 2>/dev/null || true)
  [ -n "$child_pid" ] && kill -0 "$child_pid" 2>/dev/null || { echo "child sleep did not start (pid='$child_pid')" >&2; return 1; }
  err_out=$("$BACKMUX_TEST_BIN" end endsh 2>&1 >/dev/null) || { echo "backmux end failed: $err_out" >&2; kill -9 "$child_pid" 2>/dev/null || true; return 1; }
  if printf '%s\n' "$err_out" | grep -q 'escaped process-group'; then
    echo "unexpected escaped process-group warning: $err_out" >&2
    kill -9 "$child_pid" 2>/dev/null || true
    return 1
  fi
  if kill -0 "$child_pid" 2>/dev/null; then
    echo "job-control child pid $child_pid survived backmux end" >&2
    kill -9 "$child_pid" 2>/dev/null || true
    return 1
  fi
}

# Ending an interactive shell pane whose job-control child ignores SIGHUP
# escalates to SIGKILL across the managed session even after the shell exits.
test_end_escalates_for_hup_ignoring_session_child() {
  command -v bash >/dev/null 2>&1 || skip "bash is not installed"
  local pidfile child_pid err_out
  pidfile="$(actor_dir)/hup-sleep.pid" || return 1
  "$BACKMUX_TEST_BIN" detach --name hupsh -- bash --norc --noprofile -i >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait hupsh --idle 150 --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send hupsh "sh -c 'trap \"\" HUP; echo \$\$ > \"$pidfile\"; echo HUP_READY; exec sleep 60'" --enter >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait hupsh --regex '^HUP_READY$' --timeout 5000 >/dev/null || return 1
  child_pid=$(cat "$pidfile" 2>/dev/null || true)
  [ -n "$child_pid" ] && kill -0 "$child_pid" 2>/dev/null || { echo "hup-ignoring child did not start (pid='$child_pid')" >&2; return 1; }
  err_out=$("$BACKMUX_TEST_BIN" end hupsh 2>&1 >/dev/null) || { echo "backmux end failed: $err_out" >&2; kill -9 "$child_pid" 2>/dev/null || true; return 1; }
  if printf '%s\n' "$err_out" | grep -q 'escaped process-group'; then
    echo "unexpected escaped process-group warning: $err_out" >&2
    kill -9 "$child_pid" 2>/dev/null || true
    return 1
  fi
  if kill -0 "$child_pid" 2>/dev/null; then
    echo "hup-ignoring session child pid $child_pid survived backmux end" >&2
    kill -9 "$child_pid" 2>/dev/null || true
    return 1
  fi
}

# Ending several interactive shell panes together kills all job-control
# children across each managed session without escapee warnings.
test_end_several_kills_session_children() {
  command -v bash >/dev/null 2>&1 || skip "bash is not installed"
  local dir p1 p2 pid1 pid2 err_out
  dir=$(actor_dir) || return 1
  p1="$dir/endm1.pid"
  p2="$dir/endm2.pid"
  "$BACKMUX_TEST_BIN" detach --name endm1 -- bash --norc --noprofile -i >/dev/null || return 1
  "$BACKMUX_TEST_BIN" detach --name endm2 -- bash --norc --noprofile -i >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait endm1 --idle 150 --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait endm2 --idle 150 --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send endm1 "sh -c 'echo \$\$ > \"$p1\"; echo M1_READY; exec sleep 60'" --enter >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send endm2 "sh -c 'trap \"\" HUP; echo \$\$ > \"$p2\"; echo M2_READY; exec sleep 60'" --enter >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait endm1 --regex '^M1_READY$' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait endm2 --regex '^M2_READY$' --timeout 5000 >/dev/null || return 1
  pid1=$(cat "$p1" 2>/dev/null || true)
  pid2=$(cat "$p2" 2>/dev/null || true)
  [ -n "$pid1" ] && kill -0 "$pid1" 2>/dev/null || { echo "endm1 child did not start" >&2; kill -9 "$pid2" 2>/dev/null || true; return 1; }
  [ -n "$pid2" ] && kill -0 "$pid2" 2>/dev/null || { echo "endm2 child did not start" >&2; kill -9 "$pid1" 2>/dev/null || true; return 1; }
  err_out=$("$BACKMUX_TEST_BIN" end endm1 endm2 2>&1 >/dev/null) || { echo "backmux end failed: $err_out" >&2; kill -9 "$pid1" "$pid2" 2>/dev/null || true; return 1; }
  if printf '%s\n' "$err_out" | grep -q 'escaped process-group'; then
    echo "unexpected escaped process-group warning: $err_out" >&2
    kill -9 "$pid1" "$pid2" 2>/dev/null || true
    return 1
  fi
  if kill -0 "$pid1" 2>/dev/null || kill -0 "$pid2" 2>/dev/null; then
    echo "session child survived multi-target backmux end (pid1=$pid1 pid2=$pid2)" >&2
    kill -9 "$pid1" "$pid2" 2>/dev/null || true
    return 1
  fi
}

register_signal_wait_tests() {
  run_test "end waits for the program's exit on events, not a timer" test_end_waits_on_events
  run_test "wait --exit waits for the exit on events, not a timer, and removes an --rm process" test_wait_exit_waits_on_events
  run_test "end on several waits on events, not a timer, for processes that ignore SIGTERM" test_end_several_waits_on_events
  run_test "the watcher of a detached --rm process waits on events, not a timer" test_rm_watcher_waits_on_events
  run_test "end on several returns once each target's process group is gone, not at the time limit" test_end_several_waits_for_groups
  run_test "the watcher of a detached --rm process removes it once its whole process group has ended" test_rm_watcher_waits_for_the_group
  run_test "inbox --wait waits on events: no timer wakes with nothing unread, and a reply ends it at once" test_inbox_wait_on_events
  run_test "kill kills job-control children in an interactive shell's session without escapee warnings" test_kill_kills_interactive_shell_job_control_children
  run_test "end kills job-control children in an interactive shell's session without escapee warnings" test_end_kills_interactive_shell_job_control_children
  run_test "end escalates to SIGKILL for HUP-ignoring children in an interactive shell's session" test_end_escalates_for_hup_ignoring_session_child
  run_test "end on several kills job-control children across each managed session" test_end_several_kills_session_children
}
