#!/usr/bin/env bash
# Step 2 event-driven regression tests (each fails on the pre-Step-2 timers):
# 1. 10-second idle voluntary_ctxt_switches on Linux (all == 0):
#    - sandbox net bridge (sandbox_linux_net.c): 0 (was ~40)
#    - host Rust proxy + idle CONNECT + idle -p (relay.rs/server.rs): 0 (was ~50)
#    - detached shim holder (holder.c): 0 (was ~10)
#    - idle remote relay (shim_relay.c): 0 (was ~10)
#    plus <= 20 ms live CONNECT revocation cut via ctl.sock.
# 2. <= 20 ms live revocation cut on an in-flight HTTP upload (body.rs).
# 3. Exact 500 ms PTY drain in holder.c: <= 7 switches (was >= 10 at the 50 ms cap).
set -euo pipefail
. "$(dirname "$0")/as_test_user.sh"

ROOT="$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)"
BIN="${BACKMUX_TEST_BIN:-$ROOT/backmux-test}"
SHIM="${BACKMUX_SHIM_BIN:-$ROOT/backmux-shim}"
if [ ! -x "$BIN" ]; then echo "FAIL: test binary not found: $BIN" >&2; exit 1; fi
if [ ! -x "$SHIM" ]; then echo "FAIL: shim binary not found: $SHIM" >&2; exit 1; fi
BIN="$(CDPATH= cd -- "$(dirname -- "$BIN")" && pwd)/$(basename -- "$BIN")"
SHIM="$(CDPATH= cd -- "$(dirname -- "$SHIM")" && pwd)/$(basename -- "$SHIM")"

if [ "$(uname -s)" != "Linux" ] || ! unshare -Umr true 2>/dev/null; then
    echo "=== test_events_step2.sh: SKIP (Linux unprivileged user namespaces unavailable) ==="
    exit 0
fi
if ! command -v python3 >/dev/null 2>&1; then
    echo "=== test_events_step2.sh: SKIP (python3 unavailable) ==="
    exit 0
fi

TEST_ROOT="$(mktemp -d "${TMPDIR:-/tmp}/backmux-events-step2.XXXXXX")"
# Processes the cleanup kills: the shim holders, and the relay to the mock
# machine, which never reports an exit (kill would wait for it).
HOLDER_PID_FILE="$TEST_ROOT/holder.pid"
cleanup() {
    if [ -f "$HOLDER_PID_FILE" ]; then
        while read -r p; do [ -n "$p" ] && kill -KILL "$p" 2>/dev/null || true; done < "$HOLDER_PID_FILE"
    fi
    "$BIN" kill step2_idle >/dev/null 2>&1 || true
    "$BIN" kill step2_relay >/dev/null 2>&1 || true
    "$BIN" kill step2_upload >/dev/null 2>&1 || true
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
"$BIN" network create testallow --allow 127.0.0.1 localhost >/dev/null

python3 - "$BIN" "$SHIM" "$TEST_ROOT" "$XDG_STATE_HOME/backmux" "$HOLDER_PID_FILE" <<'PY'
import glob, json, os, select, socket, struct, subprocess, sys, threading, time

bin_path, shim_path, test_root, state_dir, holder_pid_file = sys.argv[1:6]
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

def find_pid_by_fd(target_real):
    for e in os.listdir("/proc"):
        if not e.isdigit(): continue
        try:
            for fd in os.listdir(f"/proc/{e}/fd"):
                try:
                    if os.path.realpath(os.readlink(f"/proc/{e}/fd/{fd}")) == target_real:
                        return int(e)
                except OSError: continue
        except OSError: continue
    return None

def find_pid_by_cwd(cwd_real, exclude=None):
    for e in os.listdir("/proc"):
        if not e.isdigit() or int(e) == exclude: continue
        try:
            if os.path.realpath(os.readlink(f"/proc/{e}/cwd")) == cwd_real:
                return int(e)
        except OSError: continue
    return None

def first_child(pid):
    for tid in os.listdir(f"/proc/{pid}/task"):
        p = f"/proc/{pid}/task/{tid}/children"
        if os.path.exists(p):
            kids = open(p).read().split()
            if kids: return int(kids[0])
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

def reload_none(sb_dir):
    orig = os.getcwd()
    os.chdir(sb_dir)
    ctl = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    ctl.connect("ctl.sock")
    os.chdir(orig)
    t_reload = time.monotonic_ns()
    ctl.sendall(b"RELOAD none\nEND\n")
    assert ctl.recv(64).strip() == b"OK"
    ctl.close()
    return t_reload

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

def test_idle_and_connect_cut():
    srv = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    srv.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    srv.bind(("127.0.0.1", 0))
    srv.listen(16)
    srv_port = srv.getsockname()[1]
    stop_srv, conns = threading.Event(), []
    def serve():
        srv.settimeout(0.2)
        while not stop_srv.is_set():
            try: c, _ = srv.accept()
            except socket.timeout: continue
            except OSError: break
            conns.append(c)
            def handle(conn):
                try:
                    d = conn.recv(4096)
                    if d and d[0] == 0x16:
                        conn.sendall(b"HELLO_OK")
                        while not stop_srv.is_set() and conn.recv(4096): pass
                except OSError: pass
                finally:
                    try: conn.close()
                    except OSError: pass
            threading.Thread(target=handle, args=(c,), daemon=True).start()
    threading.Thread(target=serve, daemon=True).start()

    probe = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    probe.bind(("127.0.0.1", 0))
    host_pub_port = probe.getsockname()[1]
    probe.close()
    sb_listen_port = 18942

    ready_fifo = os.path.join(test_root, "work", "ready.fifo")
    eof_fifo = os.path.join(test_root, "work", "eof.fifo")
    os.mkfifo(ready_fifo)
    os.mkfifo(eof_fifo)
    workload = os.path.join(test_root, "work", "idle_client.py")
    with open(workload, "w") as f:
        f.write(f"""
import os, socket, struct, sys, threading, time, urllib.parse
ls = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
ls.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
ls.bind(("127.0.0.1", {sb_listen_port}))
ls.listen(4)
accepted = []
def accept_port():
    c, _ = ls.accept()
    c.sendall(b"P")
    accepted.append(c)
    try:
        while c.recv(1024): pass
    except OSError: pass
threading.Thread(target=accept_port, daemon=True).start()
p = urllib.parse.urlparse(os.environ["HTTP_PROXY"])
s = socket.create_connection((p.hostname, p.port), timeout=5)
s.settimeout(None)
s.sendall(b"CONNECT 127.0.0.1:{srv_port} HTTP/1.1\\r\\nHost: 127.0.0.1:{srv_port}\\r\\n\\r\\n")
resp = b""
while b"\\r\\n\\r\\n" not in resp:
    ch = s.recv(4096)
    assert ch
    resp += ch
assert resp.startswith(b"HTTP/1.1 200")
body = b"\\x03\\x03" + b"\\x00" * 32 + b"\\x00\\x00\\x02\\x13\\x01\\x01\\x00"
hs = b"\\x01" + struct.pack("!I", len(body))[1:] + body
s.sendall(b"\\x16\\x03\\x01" + struct.pack("!H", len(hs)) + hs)
assert s.recv(8) == b"HELLO_OK"
with open({ready_fifo!r}, "w") as rf: rf.write("ok\\n")
while True:
    try:
        if not s.recv(1024): break
    except OSError: break
t_eof = time.monotonic_ns()
with open({eof_fifo!r}, "w") as ef: ef.write(f"{{t_eof}}\\n")
""")
    ready_rfd = os.open(ready_fifo, os.O_RDONLY | os.O_NONBLOCK)
    env = os.environ.copy()
    env["BACKMUX_TEST_PROXY_ALLOW_LOOPBACK"] = "1"
    run_id = subprocess.check_output(
        [bin_path, "run", "-d", "--name", "step2_idle", "--sandbox", "--network", "testallow",
         "-p", f"127.0.0.1:{host_pub_port}:{sb_listen_port}", "--", sys.executable, "-u", workload],
        env=env, text=True).strip()
    assert read_line_fd(ready_rfd, 5.0) == "ok"
    os.close(ready_rfd)
    pub_conn = socket.create_connection(("127.0.0.1", host_pub_port), timeout=5)
    assert pub_conn.recv(1) == b"P"

    sup_pid = int(json.loads(subprocess.check_output([bin_path, "inspect", "step2_idle"], text=True))[0]["pid"])
    sb_dir = glob.glob(os.path.join(state_dir, "sandbox", f"{run_id}.*"))[0]
    net_pid = first_child(sup_pid)
    proxy_pid = find_pid_by_fd(os.path.realpath(os.path.join(sb_dir, "lock")))
    assert net_pid and proxy_pid

    # Detached idle holder (no client connected -> no Table 6 port scan).
    h_proc, holder_pid = spawn_shim(os.path.join(test_root, "holder_home"), "deadbeef0001", 1001, ["/bin/sleep", "30"])
    h_proc.stdin.close()
    h_proc.stdout.close()
    h_proc.wait(timeout=5)

    # Idle remote relay (shim_relay.c) against a silent mock shim (isolates relay poll loop).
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
        [bin_path, "-dt", "--name", "step2_relay", "--host", "mock", "--", "sleep", "30"],
        stdout=subprocess.DEVNULL)
    assert read_line_fd(relay_rfd, 10.0) == "ok"
    os.close(relay_rfd)
    relay_pid = int(json.loads(subprocess.check_output([bin_path, "inspect", "step2_relay"], text=True))[0]["pid"])
    with open(holder_pid_file, "a") as pf:
        pf.write(f"{relay_pid}\n")
    cmdline = open(f"/proc/{relay_pid}/cmdline", "rb").read()
    assert b"remote\x00relay\x00" in cmdline, cmdline

    wait_sleeping([net_pid, proxy_pid, holder_pid, relay_pid])
    net_0, _ = read_vcs_all(net_pid)
    proxy_0, pt0 = read_vcs_all(proxy_pid)
    holder_0, _ = read_vcs_all(holder_pid)
    relay_0, _ = read_vcs_all(relay_pid)
    pcomms = {k.split(":", 1)[1] for k in pt0}
    assert "bm-proxy-conn" in pcomms and "bm-port-fwd" in pcomms, pt0

    # Required 10-second idle measurement window (docs/events-not-polling.md).
    time.sleep(10.0)

    net_d = read_vcs_all(net_pid)[0] - net_0
    proxy_1, pt1 = read_vcs_all(proxy_pid)
    proxy_d = proxy_1 - proxy_0
    holder_d = read_vcs_all(holder_pid)[0] - holder_0
    relay_d = read_vcs_all(relay_pid)[0] - relay_0
    print(f"  INFO: 10s idle voluntary_ctxt_switches: net_bridge={net_d}, proxy={proxy_d} "
          f"(threads={sorted(pcomms)}), holder={holder_d}, shim_relay={relay_d}")
    assert net_d == 0 and proxy_d == 0 and holder_d == 0 and relay_d == 0, (
        f"net={net_d} proxy={proxy_d} ({pt0}->{pt1}) holder={holder_d} shim_relay={relay_d}")

    eof_rfd = os.open(eof_fifo, os.O_RDONLY | os.O_NONBLOCK)
    t_reload = reload_none(sb_dir)
    cut_ms = (int(read_line_fd(eof_rfd, 2.0)) - t_reload) / 1e6
    os.close(eof_rfd)
    print(f"  INFO: live CONNECT disconnect cut latency = {cut_ms:.2f} ms")
    assert cut_ms <= 20.0, f"CONNECT cut took {cut_ms:.2f} ms (> 20 ms)"
    pub_conn.close()
    stop_srv.set()
    for c in conns:
        try: c.close()
        except OSError: pass
    srv.close()

def test_upload_cut():
    srv = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    srv.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    srv.bind(("127.0.0.1", 0))
    srv.listen(8)
    srv_port = srv.getsockname()[1]
    got_partial, stop_srv = threading.Event(), threading.Event()
    def serve():
        srv.settimeout(0.2)
        while not stop_srv.is_set():
            try: c, _ = srv.accept()
            except socket.timeout: continue
            except OSError: break
            try:
                buf = b""
                while b"PARTIAL_BODY" not in buf:
                    d = c.recv(4096)
                    if not d: break
                    buf += d
                got_partial.set()
                while not stop_srv.is_set() and c.recv(4096): pass
            except OSError: pass
            finally: c.close()
    threading.Thread(target=serve, daemon=True).start()

    eof_fifo = os.path.join(test_root, "work", "upload_eof.fifo")
    os.mkfifo(eof_fifo)
    eof_rfd = os.open(eof_fifo, os.O_RDONLY | os.O_NONBLOCK)
    wl = os.path.join(test_root, "work", "upload_client.py")
    with open(wl, "w") as f:
        f.write(f"""
import os, socket, time, urllib.parse
p = urllib.parse.urlparse(os.environ["HTTP_PROXY"])
s = socket.create_connection((p.hostname, p.port), timeout=5)
s.settimeout(None)
s.sendall((
    "POST http://127.0.0.1:{srv_port}/upload HTTP/1.1\\r\\n"
    "Host: 127.0.0.1:{srv_port}\\r\\nContent-Length: 100000\\r\\n\\r\\nPARTIAL_BODY"
).encode())
while True:
    try:
        if not s.recv(1024): break
    except OSError: break
t_eof = time.monotonic_ns()
with open({eof_fifo!r}, "w") as ef: ef.write(f"{{t_eof}}\\n")
""")
    env = os.environ.copy()
    env["BACKMUX_TEST_PROXY_ALLOW_LOOPBACK"] = "1"
    run_id = subprocess.check_output(
        [bin_path, "run", "-d", "--name", "step2_upload", "--sandbox", "--network", "testallow",
         "--", sys.executable, "-u", wl], env=env, text=True).strip()
    assert got_partial.wait(timeout=5.0), "upstream never received partial upload"
    sb_dir = glob.glob(os.path.join(state_dir, "sandbox", f"{run_id}.*"))[0]
    t_reload = reload_none(sb_dir)
    cut_ms = (int(read_line_fd(eof_rfd, 2.0)) - t_reload) / 1e6
    os.close(eof_rfd)
    print(f"  INFO: live in-flight upload disconnect cut latency = {cut_ms:.2f} ms")
    assert cut_ms <= 20.0, f"upload cut took {cut_ms:.2f} ms (> 20 ms)"
    stop_srv.set()
    srv.close()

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
                if rtype == ord("x"): # SHIM_REC_EXIT
                    saw_exit = True
                    break
                del sbuf[:5 + rlen]
    dt_ms = (time.monotonic() - t0) * 1000.0
    delta = read_vcs_all(hpid)[0] - vcs_0
    proc.stdin.close()
    proc.stdout.close()
    proc.wait(timeout=5)
    print(f"  INFO: holder 500 ms PTY drain took {dt_ms:.1f} ms with voluntary_ctxt_switches delta={delta}")
    # The count includes switches the drain does not cause: the recorder's fsync
    # blocks on a disk-backed TMPDIR (5 on a GitHub runner, 2 on tmpfs). The old
    # 50 ms cap alone gives 10 in 500 ms.
    assert dt_ms >= 450.0 and delta <= 7, f"dt={dt_ms:.1f} ms delta={delta} (expected >=450 ms, <=7)"

run_case("10s idle voluntary_ctxt_switches == 0 (net, proxy, holder, shim_relay) and CONNECT live-cut <= 20 ms",
         test_idle_and_connect_cut)
run_case("live disconnect cuts in-flight HTTP upload (body.rs) within 20 ms", test_upload_cut)
run_case("holder.c 500 ms PTY drain wakes on exact deadline (<= 7 switches, fails on old 50 ms cap)",
         test_holder_drain)
print(f"test_events_step2: {passed} passed, {failed} failed")
sys.exit(0 if failed == 0 else 1)
PY
