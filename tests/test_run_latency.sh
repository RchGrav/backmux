#!/usr/bin/env bash
# Event-driven foreground run latency, output-drain integrity, and inotify/kqueue wakeup tests.
set -euo pipefail

ROOT="$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)"
BIN="${BACKMUX_TEST_BIN:-$ROOT/backmux-test}"

if [ ! -x "$BIN" ]; then
    echo "test_run_latency: $BIN not found; run 'make backmux-test' first" >&2
    exit 1
fi
BIN="$(CDPATH= cd -- "$(dirname -- "$BIN")" && pwd)/$(basename -- "$BIN")"

TEST_ROOT="$(mktemp -d "${TMPDIR:-/tmp}/backmux-run-latency.XXXXXX")"
BG_PID_FILE="$TEST_ROOT/bg.pid"
cleanup() {
    if [ -f "$BG_PID_FILE" ]; then
        bg_pid="$(cat "$BG_PID_FILE" 2>/dev/null || true)"
        if [ -n "$bg_pid" ]; then
            kill "$bg_pid" 2>/dev/null || true
        fi
    fi
    rm -rf "$TEST_ROOT"
}
trap cleanup EXIT

export HOME="$TEST_ROOT/home"
export XDG_CONFIG_HOME="$HOME/.config"
export XDG_STATE_HOME="$HOME/.local/state"
export BACKMUX_TEST_SYSTEM_STATE_DIR="$TEST_ROOT/sys"
mkdir -p "$HOME" "$XDG_CONFIG_HOME" "$XDG_STATE_HOME" "$BACKMUX_TEST_SYSTEM_STATE_DIR"

PASS=0
FAIL=0
pass() { PASS=$((PASS + 1)); printf '  PASS: %s\n' "$1"; }
fail() { FAIL=$((FAIL + 1)); printf '  FAIL: %s\n' "$1" >&2; }

echo "=== test_run_latency.sh ==="

# 1. Median of 7 runs of `backmux run -- true` is < 150 ms.
if python3 - "$BIN" <<'PY'
import statistics, subprocess, sys, time

bin_path = sys.argv[1]
times = []
for _ in range(7):
    t0 = time.monotonic()
    r = subprocess.run([bin_path, "run", "--", "true"],
                       stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    dt_ms = (time.monotonic() - t0) * 1000.0
    if r.returncode != 0:
        sys.stderr.write(f"run -- true failed: rc={r.returncode} stderr={r.stderr!r}\n")
        sys.exit(1)
    times.append(dt_ms)

med = statistics.median(times)
print(f"  INFO: 7 runs of 'run -- true' (ms): {[round(x, 2) for x in times]}, median={med:.2f} ms")
if med >= 150.0:
    sys.stderr.write(f"median {med:.2f} ms >= 150 ms\n")
    sys.exit(1)
PY
then
    pass "median of 7 runs of 'backmux run -- true' is under 150 ms"
else
    fail "median of 7 runs of 'backmux run -- true' exceeded 150 ms"
fi

# 2. 5,000,000-byte output completes without truncation 30 times in a row.
if python3 - "$BIN" <<'PY'
import subprocess, sys

bin_path = sys.argv[1]
expected = b"x" * 5000000
for i in range(30):
    r = subprocess.run(
        [bin_path, "run", "--", "sh", "-c", 'head -c 5000000 /dev/zero | tr "\\0" x'],
        stdout=subprocess.PIPE, stderr=subprocess.PIPE,
    )
    if r.returncode != 0:
        sys.stderr.write(f"iter {i}: rc={r.returncode} stderr={r.stderr!r}\n")
        sys.exit(1)
    if len(r.stdout) != 5000000 or r.stdout != expected:
        sys.stderr.write(f"iter {i}: got {len(r.stdout)} bytes (expected 5000000)\n")
        sys.exit(1)
PY
then
    pass "5,000,000-byte output drained completely 30/30 times"
else
    fail "5,000,000-byte output drain failed"
fi

# 3. Exact output for `backmux run -- echo hi`.
out="$("$BIN" run -- echo hi)"
if [ "$out" = "hi" ]; then
    pass "run -- echo hi prints exact 'hi'"
else
    fail "run -- echo hi printed '$out' (expected 'hi')"
fi

# 4. Exit codes 0, 3, and SIGTERM (128 + 15 = 143).
rc0=0
"$BIN" run -- true || rc0=$?
rc3=0
"$BIN" run -- sh -c 'exit 3' || rc3=$?
rc_term=0
"$BIN" run -- sh -c 'kill -TERM $$' || rc_term=$?
if [ "$rc0" -eq 0 ] && [ "$rc3" -eq 3 ] && [ "$rc_term" -eq 143 ]; then
    pass "exit codes 0, 3, and SIGTERM (143) propagated accurately"
else
    fail "unexpected exit codes: true=$rc0 exit3=$rc3 sigterm=$rc_term (expected 0, 3, 143)"
fi

# 5. Background child left running returns promptly once main process exits.
if python3 - "$BIN" "$BG_PID_FILE" <<'PY'
import subprocess, sys, time

bin_path, pid_file = sys.argv[1], sys.argv[2]
t0 = time.monotonic()
r = subprocess.run(
    [bin_path, "run", "--", "sh", "-c",
     'sleep 30 </dev/null >/dev/null 2>&1 & printf "%s\\n" "$!" > "$1"; echo x; exit 0',
     "_", pid_file],
    stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, timeout=10,
)
dt_ms = (time.monotonic() - t0) * 1000.0
if r.returncode != 0 or r.stdout != "x\n" or dt_ms >= 2000.0:
    sys.stderr.write(f"rc={r.returncode} stdout={r.stdout!r} stderr={r.stderr!r} dt={dt_ms:.1f}ms\n")
    sys.exit(1)
print(f"  INFO: background-child run returned in {dt_ms:.2f} ms")
PY
then
    pass "background child does not hold waiter done pipe open (< 2 s)"
else
    fail "background child delayed or broke foreground run"
fi

# 6. Sandboxed run returns promptly without leaking done_pipe/record_ready into sandbox.
if [ "$(id -u)" -eq 0 ]; then
    printf '  SKIP: --sandbox refuses to run as root\n'
elif [ "$(uname -s)" = "Linux" ] && unshare -Umr true 2>/dev/null; then
    if python3 - "$BIN" <<'PY'
import subprocess, sys, time

bin_path = sys.argv[1]
t0 = time.monotonic()
r = subprocess.run(
    [bin_path, "run", "--sandbox", "--network", "none", "--", "/bin/sh", "-c",
     'for p in /proc/self/fd/*; do [ -e "$p" ] && printf "%s\\n" "${p##*/}"; done; true'],
    stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, timeout=10,
)
dt_ms = (time.monotonic() - t0) * 1000.0
fds = sorted(int(line) for line in r.stdout.splitlines() if line.strip().isdigit())
if r.returncode != 0 or dt_ms >= 2000.0 or any(fd > 2 for fd in fds):
    sys.stderr.write(f"sandbox rc={r.returncode} fds={fds} stderr={r.stderr!r} dt={dt_ms:.1f}ms\n")
    sys.exit(1)
print(f"  INFO: sandbox run returned in {dt_ms:.2f} ms with open fds={fds}")
PY
    then
        pass "sandboxed run --network none returned cleanly (< 2 s) with no leaked fds"
    else
        fail "sandboxed run --network none failed, hung, or leaked fds"
    fi
else
    printf '  SKIP: unprivileged user namespaces unavailable for sandbox test\n'
fi

# 7. Event-driven wakeup latency: each timestamped line printed every 50 ms arrives within 20 ms.
if python3 - "$BIN" "$TEST_ROOT" <<'PY'
import os, subprocess, sys, time

bin_path, test_root = sys.argv[1], sys.argv[2]

# 7a. Foreground `backmux run` streaming latency. The program prints READY
# and waits on a FIFO until READY has come through, so the first timestamp
# measures a wakeup, not the time backmux run takes to start.
run_go = os.path.join(test_root, "run-go.fifo")
os.mkfifo(run_go)
run_prog = (
    "import sys, time\n"
    "sys.stdout.write('READY\\n')\n"
    "sys.stdout.flush()\n"
    "with open(sys.argv[1], 'r') as f:\n"
    "    f.read(1)\n"
    "for i in range(10):\n"
    "    time.sleep(0.05)\n"
    "    sys.stdout.write(f'{time.monotonic_ns()}\\n')\n"
    "    sys.stdout.flush()\n"
)
p = subprocess.Popen(
    [bin_path, "run", "--", sys.executable, "-u", "-c", run_prog, run_go],
    stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, bufsize=1,
)
ready = p.stdout.readline().strip()
if ready != "READY":
    p.kill()
    sys.stderr.write(f"expected READY from run, got {ready!r} stderr={p.stderr.read()!r}\n")
    sys.exit(1)
with open(run_go, "w") as f:
    f.write("g")
    f.flush()
run_deltas = []
for line in p.stdout:
    recv_ns = time.monotonic_ns()
    sent_ns = int(line.strip())
    run_deltas.append((recv_ns - sent_ns) / 1e6)
p.wait(timeout=10)
if p.returncode != 0 or len(run_deltas) != 10:
    sys.stderr.write(f"run stream rc={p.returncode} count={len(run_deltas)} stderr={p.stderr.read()!r}\n")
    sys.exit(1)
print(f"  INFO: run event latencies (ms): {[round(d, 2) for d in run_deltas]} (max={max(run_deltas):.2f} ms)")
if max(run_deltas) >= 20.0:
    sys.stderr.write(f"run event latency exceeded 20 ms: {run_deltas}\n")
    sys.exit(1)

# 7b. Detached process followed by `backmux logs -f` (inotify + pidfd/record_dir watch).
go_fifo = os.path.join(test_root, "go.fifo")
os.mkfifo(go_fifo)
logs_prog = (
    "import sys, time\n"
    "sys.stdout.write('READY\\n')\n"
    "sys.stdout.flush()\n"
    "with open(sys.argv[1], 'r') as f:\n"
    "    f.read(1)\n"
    "for i in range(10):\n"
    "    time.sleep(0.05)\n"
    "    sys.stdout.write(f'{time.monotonic_ns()}\\n')\n"
    "    sys.stdout.flush()\n"
)
start = subprocess.run(
    [bin_path, "run", "-d", "--name", "evlat-logs", "--", sys.executable, "-u", "-c", logs_prog, go_fifo],
    stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True,
)
if start.returncode != 0:
    sys.stderr.write(f"failed to start detached producer: {start.stderr!r}\n")
    sys.exit(1)

follower = subprocess.Popen(
    [bin_path, "logs", "-f", "evlat-logs"],
    stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, bufsize=1,
)
ready = follower.stdout.readline().strip()
if ready != "READY":
    follower.kill()
    sys.stderr.write(f"expected READY from logs -f, got {ready!r} stderr={follower.stderr.read()!r}\n")
    sys.exit(1)
# Unblock the producer now that logs -f has armed watches and drained READY.
with open(go_fifo, "w") as f:
    f.write("g")
    f.flush()

logs_deltas = []
for line in follower.stdout:
    recv_ns = time.monotonic_ns()
    sent_ns = int(line.strip())
    logs_deltas.append((recv_ns - sent_ns) / 1e6)
t_eof = time.monotonic()
follower.wait(timeout=10)
exit_ms = (time.monotonic() - t_eof) * 1000.0
if follower.returncode != 0 or len(logs_deltas) != 10:
    sys.stderr.write(f"logs -f rc={follower.returncode} count={len(logs_deltas)} stderr={follower.stderr.read()!r}\n")
    sys.exit(1)
print(f"  INFO: logs -f event latencies (ms): {[round(d, 2) for d in logs_deltas]} (max={max(logs_deltas):.2f} ms, exit={exit_ms:.2f} ms)")
if max(logs_deltas) >= 20.0:
    sys.stderr.write(f"logs -f event latency exceeded 20 ms: {logs_deltas}\n")
    sys.exit(1)
PY
then
    pass "event-driven wakeup delivers all 10 timestamped lines within 20 ms (run and logs -f)"
else
    fail "event-driven wakeup latency exceeded 20 ms"
fi

# 8. Dead waiter (SIGKILLed while program runs) falls back to waiting for program and exits 1 with unknown status.
if [ "$(uname -s)" = "Linux" ]; then
    if python3 - "$BIN" "$TEST_ROOT" <<'PY'
import os, signal, subprocess, sys, time

bin_path, test_root = sys.argv[1], sys.argv[2]
ppid_file = os.path.join(test_root, "waiter.pid")
p = subprocess.Popen(
    [bin_path, "run", "--", "/bin/sh", "-c",
     'awk "{print \\$4}" /proc/$$/stat > "$1.tmp" && mv "$1.tmp" "$1"; sleep 1.2',
     "_", ppid_file],
    stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True,
)
deadline = time.monotonic() + 5.0
while not os.path.exists(ppid_file) and time.monotonic() < deadline:
    time.sleep(0.01)
if not os.path.exists(ppid_file):
    p.kill()
    sys.stderr.write("waiter pid file never appeared\n")
    sys.exit(1)
waiter_pid = int(open(ppid_file).read().strip())
t_kill = time.monotonic()
os.kill(waiter_pid, signal.SIGKILL)
out, err = p.communicate(timeout=15)
elapsed = time.monotonic() - t_kill
if elapsed < 0.8 or p.returncode != 1 or "exit status unknown" not in err:
    sys.stderr.write(f"dead waiter: rc={p.returncode} elapsed={elapsed:.2f}s out={out!r} err={err!r}\n")
    sys.exit(1)
print(f"  INFO: dead-waiter run waited {elapsed:.2f} s, rc={p.returncode}, stderr={err.strip()!r}")
PY
    then
        pass "dead waiter (SIGKILL) waits for running program and reports unknown exit status (rc 1)"
    else
        fail "dead waiter (SIGKILL) returned early or wrong exit status"
    fi
fi

# 9. SIGINT and SIGTERM wake logs -f and tail immediately (< 500 ms) on a silent running service.
if python3 - "$BIN" <<'PY'
import signal, subprocess, sys, time

bin_path = sys.argv[1]
r = subprocess.run([bin_path, "run", "-d", "--name", "silent-sig", "--", "sleep", "30"],
                   stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
if r.returncode != 0:
    sys.stderr.write(f"failed to start silent-sig: {r.stderr!r}\n")
    sys.exit(1)
try:
    cases = [
        (["logs", "-f", "silent-sig"], signal.SIGINT, 0.25, lambda rc: rc == 0),
        (["logs", "-f", "silent-sig"], signal.SIGTERM, 0.25, lambda rc: rc in (-signal.SIGTERM, 128 + signal.SIGTERM)),
        (["logs", "-f", "silent-sig"], signal.SIGHUP, 0.25, lambda rc: rc in (-signal.SIGHUP, 128 + signal.SIGHUP)),
        (["tail", "silent-sig"], signal.SIGINT, 0.25, lambda rc: rc == 0),
        (["tail", "silent-sig"], signal.SIGTERM, 0.25, lambda rc: rc in (-signal.SIGTERM, 128 + signal.SIGTERM)),
        (["tail", "silent-sig"], signal.SIGHUP, 0.25, lambda rc: rc in (-signal.SIGHUP, 128 + signal.SIGHUP)),
        # Early signal to cover the startup / check-before-poll window.
        (["logs", "-f", "silent-sig"], signal.SIGTERM, 0.015, lambda rc: rc in (-signal.SIGTERM, 128 + signal.SIGTERM)),
    ]
    for args, sig, delay, check_rc in cases:
        p = subprocess.Popen([bin_path] + args, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
        time.sleep(delay)
        t0 = time.monotonic()
        p.send_signal(sig)
        try:
            p.wait(timeout=2.0)
        except subprocess.TimeoutExpired:
            p.kill()
            sys.stderr.write(f"{args} hung after {sig.name}\n")
            sys.exit(1)
        dt_ms = (time.monotonic() - t0) * 1000.0
        if not check_rc(p.returncode) or dt_ms >= 500.0:
            sys.stderr.write(f"{args} {sig.name}: rc={p.returncode} dt={dt_ms:.1f}ms stderr={p.stderr.read()!r}\n")
            sys.exit(1)
    print("  INFO: logs -f and tail exited promptly on SIGINT and SIGTERM against silent service")
finally:
    subprocess.run([bin_path, "kill", "silent-sig"], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
PY
then
    pass "SIGINT and SIGTERM wake logs -f and tail promptly on a silent service"
else
    fail "SIGINT or SIGTERM hung or failed on logs -f / tail"
fi

# 10. Waiter dying before record_ready write must not kill launcher with SIGPIPE.
if [ "$(uname -s)" = "Linux" ]; then
    if python3 - "$BIN" <<'PY'
import re, subprocess, sys

bin_path = sys.argv[1]
id_re = re.compile(r"^[0-9a-f]{12}$")
for i in range(15):
    args = [bin_path, "run", "-d"] + (["--rm"] if i % 2 else []) + [
        "--", "/bin/sh", "-c", 'kill -KILL "$(awk \'{print $4}\' /proc/$$/stat)" 2>/dev/null || true; exit 0'
    ]
    r = subprocess.run(args, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, timeout=10)
    run_id = r.stdout.strip()
    if r.returncode != 0 or not id_re.match(run_id):
        sys.stderr.write(f"iter {i}: rc={r.returncode} stdout={r.stdout!r} stderr={r.stderr!r}\n")
        sys.exit(1)
print("  INFO: 15/15 detached launches survived dead waiter before record_ready send without SIGPIPE")
PY
    then
        pass "launcher survives dead waiter at record_ready write without SIGPIPE (15/15)"
    else
        fail "launcher died or failed when waiter exited before record_ready write"
    fi
fi

echo "test_run_latency: $PASS passed, $FAIL failed"
[ "$FAIL" -eq 0 ]
