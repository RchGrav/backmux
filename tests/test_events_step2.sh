#!/usr/bin/env bash
# Step 2 event-driven regression tests (each fails on the pre-Step-2 timers):
# 1. 10-second idle voluntary_ctxt_switches on Linux (all == 0):
#    - detached shim holder (holder.c): 0 (was ~10)
#    - idle remote relay (shim_relay.c): 0 (was ~10)
# 2. Exact 500 ms PTY drain in holder.c: <= 7 switches (was >= 10 at the 50 ms cap).
set -euo pipefail
. "$(dirname "$0")/as_test_user.sh"

ROOT="$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)"
BIN="${BACKMUX_TEST_BIN:-$ROOT/backmux-test}"
SHIM="${BACKMUX_SHIM_BIN:-$ROOT/backmux-shim}"
if [ ! -x "$BIN" ]; then echo "FAIL: test binary not found: $BIN" >&2; exit 1; fi
if [ ! -x "$SHIM" ]; then echo "FAIL: shim binary not found: $SHIM" >&2; exit 1; fi
BIN="$(CDPATH= cd -- "$(dirname -- "$BIN")" && pwd)/$(basename -- "$BIN")"
SHIM="$(CDPATH= cd -- "$(dirname -- "$SHIM")" && pwd)/$(basename -- "$SHIM")"

if [ "$(uname -s)" != "Linux" ]; then
    echo "=== test_events_step2.sh: SKIP (Linux /proc switch counters unavailable) ==="
    exit 0
fi
if ! command -v python3 >/dev/null 2>&1; then
    echo "=== test_events_step2.sh: SKIP (python3 unavailable) ==="
    exit 0
fi

TEST_ROOT="$(mktemp -d "${TMPDIR:-/tmp}/backmux-events-step2.XXXXXX")"
HOLDER_PID_FILE="$TEST_ROOT/holder.pid"
cleanup() {
    if [ -f "$HOLDER_PID_FILE" ]; then
        while read -r p; do [ -n "$p" ] && kill -KILL "$p" 2>/dev/null || true; done < "$HOLDER_PID_FILE"
    fi
    "$BIN" kill step2_relay >/dev/null 2>&1 || true
    chmod -R u+w "$TEST_ROOT" 2>/dev/null || true
    rm -rf "$TEST_ROOT"
}
trap cleanup EXIT

export HOME="$TEST_ROOT/home"
export XDG_CONFIG_HOME="$HOME/.config"
export XDG_STATE_HOME="$HOME/.local/state"
export BACKMUX_TEST_SYSTEM_STATE_DIR="$TEST_ROOT/sys"
mkdir -p "$HOME/.config/backmux" "$HOME/.local/state/backmux" "$BACKMUX_TEST_SYSTEM_STATE_DIR" "$TEST_ROOT/work"
cd "$TEST_ROOT/work"

echo "=== test_events_step2.sh ==="

python3 - "$BIN" "$SHIM" "$TEST_ROOT" "$HOLDER_PID_FILE" <<'PY'
import json, os, select, struct, subprocess, sys, time

bin_path, shim_path, test_root, holder_pid_file = sys.argv[1:5]
idle_wait_s = float(os.environ.get("BACKMUX_IDLE_WAIT_S", "10.0"))
if idle_wait_s <= 0.0:
    sys.stderr.write(f"FAIL: BACKMUX_IDLE_WAIT_S must be > 0, got {idle_wait_s}\n")
    sys.exit(1)
passed, failed = 0, 0

def read_exact(fd, n, deadline):
    buf = bytearray()
    while len(buf) < n:
        left = deadline - time.monotonic()
        assert left > 0, f"timed out reading {n} bytes"
        r, _, _ = select.select([fd], [], [], left)
        assert r, f"timed out waiting for {n} bytes"
        c = os.read(fd, n - len(buf))
        assert c, "unexpected EOF"
        buf.extend(c)
    return bytes(buf)

def read_line_fd(fd, timeout=2.0):
    buf = bytearray()
    dl = time.monotonic() + timeout
    while b"\n" not in buf:
        left = dl - time.monotonic()
        assert left > 0, "timed out waiting for FIFO line"
        r, _, _ = select.select([fd], [], [], left)
        assert r, "timed out waiting for FIFO line"
        c = os.read(fd, 256)
        assert c, "unexpected EOF on FIFO"
        buf.extend(c)
    return buf.decode().strip()

def read_vcs_all(pid):
    total, threads = 0, {}
    for tid in os.listdir(f"/proc/{pid}/task"):
        comm = open(f"/proc/{pid}/task/{tid}/comm").read().strip()
        for line in open(f"/proc/{pid}/task/{tid}/status"):
            if line.startswith("voluntary_ctxt_switches:"):
                v = int(line.split()[1])
                total += v
                threads[f"{tid}:{comm}"] = v
                break
    return total, threads

def find_pid_by_cwd(cwd_real, exclude=None):
    for e in os.listdir("/proc"):
        if not e.isdigit() or int(e) == exclude: continue
        try:
            if os.path.realpath(os.readlink(f"/proc/{e}/cwd")) == cwd_real:
                return int(e)
        except OSError: continue
    return None

def wait_sleeping(pids, timeout=2.0):
    dl = time.monotonic() + timeout
    while time.monotonic() < dl:
        ok = True
        for pid in pids:
            for tid in os.listdir(f"/proc/{pid}/task"):
                if open(f"/proc/{pid}/task/{tid}/stat").read().rsplit(")", 1)[1].split()[0] != "S":
                    ok = False
                    break
        if ok: return
        os.sched_yield()

def spawn_shim(shim_home, hid, session, argv):
    os.makedirs(shim_home, exist_ok=True)
    env = os.environ.copy()
    env["HOME"] = shim_home
    proc = subprocess.Popen([shim_path], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                            stderr=subprocess.PIPE, env=env)
    assert read_exact(proc.stdout.fileno(), len(b"BACKMUX-SHIM 3\n"), time.monotonic() + 5.0) == b"BACKMUX-SHIM 3\n"
    pl = (struct.pack("!BQQQ", 3, session, 0, 0) + hid.encode() + b"\x00"
          + struct.pack("!HHQ", 80, 24, 0) + b"\x00" + b"".join(a.encode() + b"\x00" for a in argv))
    proc.stdin.write(struct.pack("!BII", ord("H"), 0, len(pl)) + pl)
    proc.stdin.flush()
    ft, _, flen = struct.unpack("!BII", read_exact(proc.stdout.fileno(), 9, time.monotonic() + 5.0))
    assert ft == ord("S"), ft
    _ = read_exact(proc.stdout.fileno(), flen, time.monotonic() + 5.0)
    spool = os.path.realpath(os.path.join(shim_home, ".cache", "backmux", "remote", "spool", hid))
    hpid = find_pid_by_cwd(spool, exclude=proc.pid)
    assert hpid, f"holder pid not found for {spool}"
    with open(holder_pid_file, "a") as pf:
        pf.write(f"{hpid}\n")
    return proc, hpid

def run_case(label, fn):
    global passed, failed
    try:
        fn()
        passed += 1
        print(f"  PASS: {label}")
    except Exception as exc:
        failed += 1
        sys.stderr.write(f"  FAIL: {label}: {exc}\n")

def test_idle_holder_and_relay():
    sleep_secs = str(int(idle_wait_s) + 20)
    h_proc, holder_pid = spawn_shim(os.path.join(test_root, "holder_home"), "deadbeef0001", 1001, ["/bin/sleep", sleep_secs])
    h_proc.stdin.close()
    h_proc.stdout.close()
    h_proc.wait(timeout=5)
    c_proc, conn_holder_pid = spawn_shim(os.path.join(test_root, "conn_home"), "deadbeef0003", 1003, ["/bin/sleep", sleep_secs])

    relay_fifo = os.path.join(test_root, "work", "relay_ready.fifo")
    os.mkfifo(relay_fifo)
    mock_shim = os.path.join(test_root, "work", "mock_shim.py")
    with open(mock_shim, "w") as mf:
        mf.write(f"""
import os, struct, sys
if len(sys.argv) > 1 and "backmux-shim" not in sys.argv[1]:
    os.execvp("/bin/sh", ["/bin/sh", "-c", sys.argv[1]])
sys.stdout.buffer.write(b"BACKMUX-SHIM 3\\n")
sys.stdout.buffer.flush()
def r_exact(n):
    b = bytearray()
    while len(b) < n:
        c = sys.stdin.buffer.read(n - len(b))
        if not c: sys.exit(0)
        b.extend(c)
    return bytes(b)
ft, _, flen = struct.unpack("!BII", r_exact(9))
_ = r_exact(flen)
st = struct.pack("!QQB", 1, 0, 1)
sys.stdout.buffer.write(struct.pack("!BII", ord("S"), 0, len(st)) + st)
sys.stdout.buffer.flush()
with open({relay_fifo!r}, "w") as rf: rf.write("ok\\n")
while sys.stdin.buffer.read(4096): pass
""")
    subprocess.check_call([bin_path, "remote", "add", "mock", "--", sys.executable, "-u", mock_shim],
                          stdout=subprocess.DEVNULL)
    relay_rfd = os.open(relay_fifo, os.O_RDONLY | os.O_NONBLOCK)
    subprocess.check_call(
        [bin_path, "-dt", "--name", "step2_relay", "--host", "mock", "--", "sleep", sleep_secs],
        stdout=subprocess.DEVNULL)
    assert read_line_fd(relay_rfd, 10.0) == "ok"
    os.close(relay_rfd)
    relay_pid = int(json.loads(subprocess.check_output([bin_path, "inspect", "step2_relay"], text=True))[0]["pid"])
    with open(holder_pid_file, "a") as pf:
        pf.write(f"{relay_pid}\n")
    cmdline = open(f"/proc/{relay_pid}/cmdline", "rb").read()
    assert b"remote\x00relay\x00" in cmdline, cmdline

    wait_sleeping([holder_pid, conn_holder_pid, relay_pid])
    holder_0, _ = read_vcs_all(holder_pid)
    conn_0, _ = read_vcs_all(conn_holder_pid)
    relay_0, _ = read_vcs_all(relay_pid)

    time.sleep(idle_wait_s)

    holder_d = read_vcs_all(holder_pid)[0] - holder_0
    conn_d = read_vcs_all(conn_holder_pid)[0] - conn_0
    relay_d = read_vcs_all(relay_pid)[0] - relay_0
    c_proc.stdin.close()
    c_proc.stdout.close()
    c_proc.wait(timeout=5)
    print(f"  INFO: {idle_wait_s:g}s idle voluntary_ctxt_switches: holder={holder_d}, connected_holder={conn_d}, shim_relay={relay_d}")
    assert holder_d == 0 and conn_d == 0 and relay_d == 0, f"holder={holder_d} conn={conn_d} shim_relay={relay_d}"

def test_holder_drain():
    ready_fifo = os.path.join(test_root, "work", "drain_ready.fifo")
    go_fifo = os.path.join(test_root, "work", "drain_go.fifo")
    os.mkfifo(ready_fifo)
    os.mkfifo(go_fifo)
    ready_rfd = os.open(ready_fifo, os.O_RDONLY | os.O_NONBLOCK)
    cmd = f'(trap "" HUP; sleep 5) & printf "ok\\n" > "{ready_fifo}"; read _ < "{go_fifo}"; exit 0'
    proc, hpid = spawn_shim(os.path.join(test_root, "drain_home"), "deadbeef0002", 2002, ["/bin/sh", "-c", cmd])
    assert read_line_fd(ready_rfd, 5.0) == "ok"
    os.close(ready_rfd)
    wait_sleeping([hpid])
    vcs_0 = read_vcs_all(hpid)[0]
    t0 = time.monotonic()
    with open(go_fifo, "w") as gf: gf.write("g\n")

    dl = time.monotonic() + 5.0
    sbuf, saw_exit = bytearray(), False
    while not saw_exit:
        ft, _, flen = struct.unpack("!BII", read_exact(proc.stdout.fileno(), 9, dl))
        pl = read_exact(proc.stdout.fileno(), flen, dl) if flen else b""
        if ft == ord("L") and len(pl) >= 8:
            sbuf.extend(pl[8:])
            while len(sbuf) >= 5:
                rtype, rlen = sbuf[0], struct.unpack("!I", sbuf[1:5])[0]
                if len(sbuf) < 5 + rlen: break
                if rtype == ord("x"):
                    saw_exit = True
                    break
                del sbuf[:5 + rlen]
    dt_ms = (time.monotonic() - t0) * 1000.0
    delta = read_vcs_all(hpid)[0] - vcs_0
    proc.stdin.close()
    proc.stdout.close()
    proc.wait(timeout=5)
    print(f"  INFO: holder 500 ms PTY drain took {dt_ms:.1f} ms with voluntary_ctxt_switches delta={delta}")
    assert dt_ms >= 450.0 and delta <= 7, f"dt={dt_ms:.1f} ms delta={delta} (expected >=450 ms, <=7)"

run_case(f"{idle_wait_s:g}s idle voluntary_ctxt_switches == 0 (holder, shim_relay)", test_idle_holder_and_relay)
run_case("holder.c 500 ms PTY drain wakes on exact deadline (<= 7 switches, fails on old 50 ms cap)",
         test_holder_drain)
print(f"test_events_step2: {passed} passed, {failed} failed")
sys.exit(0 if failed == 0 else 1)
PY
