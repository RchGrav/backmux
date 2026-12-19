#!/usr/bin/env bash
# End-to-end tests for remote agent-auth approval routing over bus v5:
#   (a) Two real-PTY terminals: host first, focus preserved ($((6*7))=42, a/d/Esc),
#       live remote output while waiting, Ctrl-Space a authorizes, O_EXCL race.
#   (b) Real-PTY SGR click on [Deny] fails closed and cleans up.
#   (c) Timeout fails closed, dismisses popup, and cleans up.
#   (d) No bus + no TTY fails immediately with exact error.
#   (e) hello tool gets tool_ok ack, never enters copies[]; unauth approval_done
#       ignored; 17th open request refused with tool_err.
#   (f) 1 s clickjacking guard ignores early Ctrl-Space a, accepts after 1 s.
#   (g) backmux send (-k C-Space -k a and --mouse) is ignored by popup.
#   (h) Startup stale cleanup removes expired .json, .decision, .tmp.*, corrupt.
set -euo pipefail
. "$(dirname "$0")/as_test_user.sh"

if [ "${BACKMUX_CONSOLE_TRANSPORT:-}" = fifo ]; then
  echo "test_agent_auth_approval: SKIP (workspace bus v5 requires Unix sockets; BACKMUX_CONSOLE_TRANSPORT=fifo)"
  exit 0
fi

ROOT="$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)"
BM="${BACKMUX_TEST_BIN:-$ROOT/backmux-test}"
SHIM="${BACKMUX_SHIM_BIN:-$ROOT/backmux-shim}"
[ -x "$BM" ] && [ -x "$SHIM" ] || { echo "build backmux-test and backmux-shim first" >&2; exit 1; }

TMP="$(mktemp -d "${TMPDIR:-/tmp}/backmux-approval-test.XXXXXX")"
trap 'rm -rf "$TMP"' EXIT

python3 - "$BM" "$SHIM" "$TMP" <<'PY'
import fcntl, json, os, pty, re, select, socket, struct, subprocess, sys, termios, threading, time

bm, shim, tmp_root = [os.path.abspath(a) for a in sys.argv[1:4]]
ANSI_RE = re.compile(r"\x1b\[[0-9;?]*[ -/]*[@-~]|\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)")


def make_env(name, guard_ms="0"):
    h = os.path.join(tmp_root, name)
    os.makedirs(h, exist_ok=True)
    env = os.environ.copy()
    for k in ("BACKMUX_ID", "BACKMUX_NAME", "BACKMUX_PARENT", "BACKMUX_TEST_OPENED",
              "BACKMUX_OAUTH_NO_BROWSER", "BACKMUX_TEST_APPROVAL_TIMEOUT_MS", "BACKMUX_TEST_APPROVAL_GUARD_MS"):
        env.pop(k, None)
    env.update(HOME=h, TERM="xterm-256color", BACKMUX_SHIM_BIN=shim)
    if guard_ms is not None:
        env["BACKMUX_TEST_APPROVAL_GUARD_MS"] = str(guard_ms)
    return h, env


def run_bm(env, *args, check=True):
    return subprocess.run([bm, *args], env=env, stdin=subprocess.DEVNULL,
                          capture_output=True, text=True, check=check)


def cleanup_env(env):
    pids = [x for x in run_bm(env, "ps", "-q", check=False).stdout.split() if x]
    if pids:
        run_bm(env, "kill", *pids, check=False)


def pick_port():
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def wait_for(fn, timeout=8.0, step=0.04):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        v = fn()
        if v:
            return v
        time.sleep(step)
    return None


def bus_sock(h): return os.path.join(h, ".local", "state", "backmux", "bus", "sock")
def appr_dir(h): return os.path.join(h, ".local", "state", "backmux", "approvals")


class RealPtyTerminal:
    """Drives `backmux shell` directly on a real PTY (no enclosing broker)."""
    def __init__(self, env, pane_name, rows=24, cols=100):
        self.master, slave = pty.openpty()
        fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", rows, cols, 0, 0))
        self.proc = subprocess.Popen([bm, "shell", "--name", pane_name, "/bin/sh"],
                                     env=env, stdin=slave, stdout=slave, stderr=slave, close_fds=True)
        os.close(slave)
        self.buf, self.lock, self.stop = bytearray(), threading.Lock(), False
        threading.Thread(target=self._read_loop, daemon=True).start()

    def _read_loop(self):
        while not self.stop:
            try:
                if not select.select([self.master], [], [], 0.05)[0]:
                    continue
                chunk = os.read(self.master, 8192)
                if not chunk: break
                with self.lock: self.buf.extend(chunk)
            except OSError:
                break

    def text(self):
        with self.lock: raw = bytes(self.buf).decode("utf-8", errors="replace")
        return ANSI_RE.sub("", raw)

    def clear_buf(self):
        with self.lock: self.buf.clear()

    def write(self, data): os.write(self.master, data)

    def wait_text(self, needle, timeout=8.0):
        out = wait_for(lambda: self.text() if needle in self.text() else None, timeout=timeout)
        if out is None:
            raise AssertionError(f"timed out waiting for {needle!r}; tail:\n{self.text()[-800:]}")
        return out

    def close(self):
        self.stop = True
        for fn in (self.proc.terminate, self.proc.kill):
            try:
                fn(); self.proc.wait(timeout=2); break
            except Exception: pass
        try: os.close(self.master)
        except OSError: pass


def bus_connect(h):
    cwd = os.getcwd()
    os.chdir(os.path.dirname(bus_sock(h)))
    try:
        s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        s.settimeout(2.0)
        s.connect("sock")
        return s
    finally:
        os.chdir(cwd)


# --- (d) No bus + no TTY fails immediately ---
h_d, env_d = make_env("case_d")
try:
    run_bm(env_d, "remote", "add", "here", "--", "sh", "-c")
    opened_d = os.path.join(h_d, "opened.txt")
    env_d["BACKMUX_TEST_OPENED"] = opened_d
    r = run_bm(env_d, "remote", "agent-auth", "here", "claude", "--", "sh", "-c",
               f"echo https://claude.ai/oauth?redirect_uri=http%3A%2F%2F127.0.0.1%3A{pick_port()}%2Fcb; sleep 2",
               check=False)
    assert r.returncode != 0 and "no Backmux terminal is open to approve this sign-in" in r.stderr, r.stderr
    assert not os.path.exists(opened_d)
finally:
    cleanup_env(env_d)
print("PASS: (d) no bus + no TTY fails immediately with exact error")


# --- (a) Two real-PTY terminals + host first + focus + live output + Ctrl-Space a + O_EXCL ---
h_a, env_a = make_env("case_a", guard_ms="0")
t1 = t2 = None
try:
    run_bm(env_a, "config", "set", "chat-name", "alice")
    run_bm(env_a, "remote", "add", "here", "--", "sh", "-c")
    t1 = RealPtyTerminal(env_a, "sh1"); t1.wait_text("Records")
    assert wait_for(lambda: os.path.exists(bus_sock(h_a)))
    t2 = RealPtyTerminal(env_a, "sh2"); t2.wait_text("Records")
    time.sleep(0.2)

    opened_a, done_a = os.path.join(h_a, "opened.txt"), os.path.join(h_a, "done")
    env_a_auth = dict(env_a, BACKMUX_TEST_OPENED=opened_a)
    url_a = f"https://claude.ai/oauth?redirect_uri=http%3A%2F%2F127.0.0.1%3A{pick_port()}%2Fcb"
    script_a = f"echo {url_a}; sleep 0.3; echo LIVE_WHILE_WAITING; while [ ! -f '{done_a}' ]; do sleep 0.05; done"
    proc_a = subprocess.Popen([bm, "remote", "agent-auth", "here", "claude", "--", "sh", "-c", script_a],
                              env=env_a_auth, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    try:
        t1.wait_text("claude.ai  Sign-in: claude on here"); t1.wait_text("[Authorize]")
        t2.wait_text("claude.ai  Sign-in: claude on here")

        # Async approval wait: remote output arrives LIVE before approval!
        live_buf = bytearray()
        def got_live():
            if select.select([proc_a.stdout], [], [], 0.05)[0]:
                live_buf.extend(os.read(proc_a.stdout.fileno(), 4096))
            return b"LIVE_WHILE_WAITING" in live_buf
        assert wait_for(got_live, timeout=5.0), f"remote output blocked while waiting: {live_buf!r}"

        # Focus stays on active pane: Enter -> $((6*7))=42, unprefixed a, d, Esc reach pane!
        t1.write(b"echo $((6*7))\r"); t1.wait_text("42")
        t1.write(b"printf 'KEYS:a:d:'; echo OK_ADE\r"); t1.write(b"\x1b")
        t1.wait_text("KEYS:a:d:OK_ADE")
        assert not os.path.exists(opened_a)

        t2.clear_buf()
        t1.write(b"\x00a")
        assert wait_for(lambda: os.path.exists(opened_a) and os.path.getsize(opened_a) > 0)
        assert open(opened_a).read().strip() == url_a
        t2.wait_text("Sign-in authorized by alice:z")

        open(done_a, "w").write("ok\n")
        _, err_a = proc_a.communicate(timeout=5)
        assert proc_a.returncode == 0, f"rc={proc_a.returncode} err={err_a!r}"
        assert not os.listdir(appr_dir(h_a))
    finally:
        if proc_a.poll() is None: proc_a.kill(); proc_a.wait()

    # O_EXCL race: create .decision after popup opens, verify t1 does not overwrite it
    req_id = "racecheck01"
    req_path = os.path.join(appr_dir(h_a), f"{req_id}.json")
    dec_path = os.path.join(appr_dir(h_a), f"{req_id}.decision")
    with open(req_path, "w") as f:
        json.dump({"id": req_id, "kind": "signin", "to": "alice", "agent": "codex", "machine": "box",
                   "host": "auth.openai.com", "url": "https://auth.openai.com/x", "created_ms": int(time.time()*1000)}, f)
    with bus_connect(h_a) as s:
        s.sendall(b"hello tool pid=12345 v=5\n"); assert s.recv(64) == b"tool_ok\n"
        s.sendall(f"approval_open {req_id}\n".encode()); assert s.recv(64) == b"tool_sent\n"
    t1.wait_text("auth.openai.com  Sign-in: codex on box")
    open(dec_path, "w").write('{"decision":"allow","by":"other:z9"}\n')
    t1.write(b"\x00a")
    t1.wait_text("Sign-in already authorized by other:z9")
    assert '"by":"other:z9"' in open(dec_path).read()
    os.unlink(req_path); os.unlink(dec_path)
finally:
    if t1: t1.close()
    if t2: t2.close()
    cleanup_env(env_a)
print("PASS: (a) two real-PTY terminals, host first, focus preserved, live output, Ctrl-Space a, O_EXCL")


# --- (b) Real-PTY SGR click on [Deny] fails closed ---
h_b, env_b = make_env("case_b", guard_ms="0")
t_b = None
try:
    run_bm(env_b, "config", "set", "chat-name", "alice")
    run_bm(env_b, "remote", "add", "here", "--", "sh", "-c")
    t_b = RealPtyTerminal(env_b, "sh1", rows=24, cols=100); t_b.wait_text("Records")
    assert wait_for(lambda: os.path.exists(bus_sock(h_b)))
    opened_b = os.path.join(h_b, "opened.txt")
    url_b = f"https://claude.ai/oauth?redirect_uri=http%3A%2F%2F127.0.0.1%3A{pick_port()}%2Fcb"
    proc_b = subprocess.Popen([bm, "remote", "agent-auth", "here", "claude", "--", "sh", "-c", f"echo {url_b}; sleep 10"],
                              env=dict(env_b, BACKMUX_TEST_OPENED=opened_b), stdin=subprocess.DEVNULL,
                              stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
    try:
        t_b.wait_text("[Deny]")
        t_b.write(b"\x1b[<0;90;22M\x1b[<0;90;22m")
        _, err_b = proc_b.communicate(timeout=5)
        assert proc_b.returncode != 0 and "sign-in denied" in err_b, err_b
        assert not os.path.exists(opened_b) and not os.listdir(appr_dir(h_b))
    finally:
        if proc_b.poll() is None: proc_b.kill(); proc_b.wait()
finally:
    if t_b: t_b.close()
    cleanup_env(env_b)
print("PASS: (b) real-PTY [Deny] click closes sign-in, cleans up files, and fails closed")


# --- (c) Timeout fails closed ---
h_c, env_c = make_env("case_c", guard_ms="0")
t_c = None
try:
    run_bm(env_c, "config", "set", "chat-name", "alice")
    run_bm(env_c, "remote", "add", "here", "--", "sh", "-c")
    t_c = RealPtyTerminal(env_c, "sh1"); t_c.wait_text("Records")
    assert wait_for(lambda: os.path.exists(bus_sock(h_c)))
    opened_c = os.path.join(h_c, "opened.txt")
    r_c = run_bm(dict(env_c, BACKMUX_TEST_OPENED=opened_c, BACKMUX_TEST_APPROVAL_TIMEOUT_MS="700"),
                 "remote", "agent-auth", "here", "claude", "--", "sh", "-c",
                 f"echo https://claude.ai/oauth?redirect_uri=http%3A%2F%2F127.0.0.1%3A{pick_port()}%2Fcb; sleep 10",
                 check=False)
    assert r_c.returncode != 0 and "timed out" in r_c.stderr, r_c.stderr
    assert not os.path.exists(opened_c) and not os.listdir(appr_dir(h_c))
finally:
    if t_c: t_c.close()
    cleanup_env(env_c)
print("PASS: (c) timeout fails closed and cleans up files")


# --- (e) tool_ok ack, copies[] exclusion, unauth approval_done ignored, 17th refused ---
h_e, env_e = make_env("case_e", guard_ms="0")
t_e = None
try:
    run_bm(env_e, "config", "set", "chat-name", "alice")
    t_e = RealPtyTerminal(env_e, "sh1"); t_e.wait_text("Records")
    assert wait_for(lambda: os.path.exists(bus_sock(h_e)))
    obs = bus_connect(h_e)
    obs.sendall(b"hello pid=888888 start=9999999999999 v=5\n")
    buf = b""
    while b"\nend\n" not in buf and not buf.startswith(b"end\n"):
        c = obs.recv(4096)
        if not c: break
        buf += c
    with bus_connect(h_e) as tool:
        tool.sendall(b"hello tool pid=777777 v=5\n")
        assert tool.recv(64) == b"tool_ok\n"
    obs2 = bus_connect(h_e)
    obs2.sendall(b"hello pid=888889 start=9999999999998 v=5\n")
    obs.settimeout(1.0); extra = b""
    try:
        while b"888889:" not in extra:
            c = obs.recv(4096)
            if not c: break
            extra += c
    except socket.timeout: pass
    obs2.close(); obs.close()
    all_text = (buf + extra).decode(errors="replace")
    assert "888888:" in all_text and "888889:" in all_text and "777777" not in all_text

    os.makedirs(appr_dir(h_e), exist_ok=True); now_ms = int(time.time() * 1000)
    for i in range(17):
        rid = f"capreq{i:02d}"
        with open(os.path.join(appr_dir(h_e), f"{rid}.json"), "w") as f:
            json.dump({"id": rid, "kind": "signin", "to": "alice", "agent": "claude", "machine": "m",
                       "host": "claude.ai", "url": "https://claude.ai/a", "created_ms": now_ms}, f)
        with bus_connect(h_e) as s:
            s.sendall(b"hello tool pid=55555 v=5\n"); assert s.recv(64) == b"tool_ok\n"
            s.sendall(f"approval_open {rid}\n".encode()); rep = s.recv(128)
        assert rep == b"tool_sent\n" if i < 16 else rep.startswith(b"tool_err "), (i, rep)
    with bus_connect(h_e) as unauth:
        unauth.sendall(b"approval_done capreq00 deny evil\n"); time.sleep(0.1)
    with bus_connect(h_e) as s:
        s.sendall(b"hello tool pid=55555 v=5\n"); assert s.recv(64) == b"tool_ok\n"
        s.sendall(b"approval_open capreq16\n")
        assert s.recv(128).startswith(b"tool_err "), "unauthenticated approval_done dismissed a request!"
finally:
    if t_e: t_e.close()
    cleanup_env(env_e)
print("PASS: (e) tool_ok ack, copies[] exclusion, unauth approval_done ignored, 17th refused")


# --- (f) 1 s clickjacking guard ---
h_f, env_f = make_env("case_f", guard_ms=None)
t_f = None
try:
    run_bm(env_f, "config", "set", "chat-name", "alice")
    run_bm(env_f, "remote", "add", "here", "--", "sh", "-c")
    t_f = RealPtyTerminal(env_f, "sh1"); t_f.wait_text("Records")
    assert wait_for(lambda: os.path.exists(bus_sock(h_f)))
    opened_f, done_f = os.path.join(h_f, "opened.txt"), os.path.join(h_f, "done")
    url_f = f"https://claude.ai/oauth?redirect_uri=http%3A%2F%2F127.0.0.1%3A{pick_port()}%2Fcb"
    proc_f = subprocess.Popen([bm, "remote", "agent-auth", "here", "claude", "--", "sh", "-c",
                               f"echo {url_f}; while [ ! -f '{done_f}' ]; do sleep 0.05; done"],
                              env=dict(env_f, BACKMUX_TEST_OPENED=opened_f), stdin=subprocess.DEVNULL,
                              stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    try:
        t_f.wait_text("claude.ai  Sign-in: claude on here")
        t_f.write(b"\x00a"); time.sleep(0.35)
        assert not os.path.exists(opened_f), "1 s guard failed to ignore immediate Ctrl-Space a"
        time.sleep(0.85); t_f.write(b"\x00a")
        assert wait_for(lambda: os.path.exists(opened_f) and os.path.getsize(opened_f) > 0)
        open(done_f, "w").write("ok\n"); proc_f.wait(timeout=5); assert proc_f.returncode == 0
    finally:
        if proc_f.poll() is None: proc_f.kill(); proc_f.wait()
finally:
    if t_f: t_f.close()
    cleanup_env(env_f)
print("PASS: (f) 1 s clickjacking guard ignores immediate answer and allows after 1 s")


# --- (g) backmux send (-k C-Space -k a and --mouse) is ignored by popup ---
h_g, env_g = make_env("case_g", guard_ms="0")
try:
    run_bm(env_g, "config", "set", "chat-name", "alice")
    run_bm(env_g, "remote", "add", "here", "--", "sh", "-c")
    run_bm(env_g, "detach", "--size", "100", "24", "--name", "term1", "--", bm, "shell", "--name", "sh1", "/bin/sh")
    assert wait_for(lambda: "Records" in run_bm(env_g, "screenshot", "term1", check=False).stdout)
    assert wait_for(lambda: os.path.exists(bus_sock(h_g)))
    opened_g = os.path.join(h_g, "opened.txt")
    url_g = f"https://claude.ai/oauth?redirect_uri=http%3A%2F%2F127.0.0.1%3A{pick_port()}%2Fcb"
    proc_g = subprocess.Popen([bm, "remote", "agent-auth", "here", "claude", "--", "sh", "-c", f"echo {url_g}; sleep 5"],
                              env=dict(env_g, BACKMUX_TEST_OPENED=opened_g, BACKMUX_TEST_APPROVAL_TIMEOUT_MS="1200"),
                              stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
    try:
        assert wait_for(lambda: "[Authorize]" in run_bm(env_g, "screenshot", "term1", check=False).stdout)
        run_bm(env_g, "send", "term1", "-k", "C-Space", "a")
        screen = run_bm(env_g, "screenshot", "term1").stdout
        for label in ("[Authorize]", "[Deny]"):
            for r_i, ln in enumerate(screen.splitlines()):
                c_i = ln.find(label)
                if c_i >= 0:
                    run_bm(env_g, "send", "term1", "--mouse", f"press,{c_i+1},{r_i}", "--mouse", f"release,{c_i+1},{r_i}")
                    break
        _, err_g = proc_g.communicate(timeout=5)
        assert proc_g.returncode != 0 and "timed out" in err_g, f"injected send answered popup! {err_g!r}"
        assert not os.path.exists(opened_g)
    finally:
        if proc_g.poll() is None: proc_g.kill(); proc_g.wait()
finally:
    cleanup_env(env_g)
print("PASS: (g) backmux send (-k C-Space -k a and --mouse) is ignored by popup")


# --- (h) Startup stale cleanup (.json, .decision, .tmp.*, corrupt) ---
h_h, env_h = make_env("case_h", guard_ms="0")
t_h = None
try:
    adir = appr_dir(h_h); os.makedirs(adir, exist_ok=True); old_ts = time.time() - 600
    stale = [os.path.join(adir, n) for n in ("oldreq.json", "olddec.decision", ".oldreq.tmp.999", "corrupt.json")]
    json.dump({"id": "oldreq", "kind": "signin", "to": "alice", "agent": "claude", "machine": "m",
               "host": "claude.ai", "url": "https://claude.ai/a", "created_ms": int(old_ts * 1000)}, open(stale[0], "w"))
    open(stale[1], "w").write('{"decision":"allow","by":"x"}\n')
    open(stale[2], "w").write("partial")
    open(stale[3], "w").write("{not valid json")
    for p in stale: os.utime(p, (old_ts, old_ts))
    t_h = RealPtyTerminal(env_h, "sh1"); t_h.wait_text("Records")
    assert wait_for(lambda: all(not os.path.exists(p) for p in stale)), f"stale remained: {os.listdir(adir)}"
finally:
    if t_h: t_h.close()
    cleanup_env(env_h)
print("PASS: (h) startup stale cleanup removes expired .json, .decision, .tmp.*, corrupt")
PY
