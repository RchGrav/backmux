#!/usr/bin/env bash
# End-to-end tests for remote agent-auth approval routing over the bus:
#   (a) Two terminals connected via bus: popup appears on both, active pane
#       keeps keyboard focus (plain Enter still goes to pane), Ctrl-Space a
#       authorizes, O_EXCL first-answer wins, second terminal dismisses popup
#       and shows who answered, files cleaned up.
#   (b) Clicking [Deny] closes sign-in, cleans up files, and fails closed.
#   (c) Timeout (BACKMUX_TEST_APPROVAL_TIMEOUT_MS) fails closed and cleans up.
#   (d) No bus + no TTY fails immediately with exact error message.
#   (e) `hello tool pid=... v=5` never enters primary's copies[] succession list.
set -euo pipefail

ROOT="$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)"
BM="${BACKMUX_TEST_BIN:-$ROOT/backmux-test}"
SHIM="${BACKMUX_SHIM_BIN:-$ROOT/backmux-shim}"

if [ ! -x "$BM" ] || [ ! -x "$SHIM" ]; then
  echo "test_agent_auth_approval: build backmux-test and backmux-shim first" >&2
  exit 1
fi

TMP="$(mktemp -d "${TMPDIR:-/tmp}/backmux-approval-test.XXXXXX")"
cleanup() {
  if [ -n "${ACTIVE_HOME:-}" ] && [ -d "$ACTIVE_HOME" ]; then
    HOME="$ACTIVE_HOME" XDG_DATA_HOME="$ACTIVE_HOME/data" XDG_CONFIG_HOME="$ACTIVE_HOME/config" \
      XDG_STATE_HOME="$ACTIVE_HOME/state" "$BM" ps -q 2>/dev/null | \
      xargs -r env HOME="$ACTIVE_HOME" XDG_DATA_HOME="$ACTIVE_HOME/data" \
        XDG_CONFIG_HOME="$ACTIVE_HOME/config" XDG_STATE_HOME="$ACTIVE_HOME/state" "$BM" kill >/dev/null 2>&1 || true
  fi
  rm -rf "$TMP"
}
trap cleanup EXIT

python3 - "$BM" "$SHIM" "$TMP" <<'PY'
import json
import os
import socket
import subprocess
import sys
import time

bm = os.path.abspath(sys.argv[1])
shim = os.path.abspath(sys.argv[2])
tmp_root = os.path.abspath(sys.argv[3])


def make_env(name):
    h = os.path.join(tmp_root, name)
    os.makedirs(h, exist_ok=True)
    env = os.environ.copy()
    for k in ("BACKMUX_ID", "BACKMUX_NAME", "BACKMUX_PARENT", "BACKMUX_TEST_OPENED",
              "BACKMUX_OAUTH_NO_BROWSER", "BACKMUX_TEST_APPROVAL_TIMEOUT_MS"):
        env.pop(k, None)
    env["HOME"] = h
    env["XDG_DATA_HOME"] = os.path.join(h, "data")
    env["XDG_CONFIG_HOME"] = os.path.join(h, "config")
    env["XDG_STATE_HOME"] = os.path.join(h, "state")
    env["BACKMUX_SHIM_BIN"] = shim
    return h, env


def run_bm(env, *args, check=True):
    return subprocess.run([bm, *args], env=env, stdin=subprocess.DEVNULL,
                          capture_output=True, text=True, check=check)


def cleanup_env(env):
    r = run_bm(env, "ps", "-q", check=False)
    pids = [x for x in r.stdout.split() if x]
    if pids:
        run_bm(env, "kill", *pids, check=False)


def pick_port():
    s = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    s.bind(("127.0.0.1", 0))
    p = s.getsockname()[1]
    s.close()
    return p


def wait_for(fn, timeout=8.0, step=0.05):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        v = fn()
        if v:
            return v
        time.sleep(step)
    return None


def wait_peek(env, target, needle, timeout=8.0):
    def check():
        r = run_bm(env, "peek", target, check=False)
        if r.returncode == 0 and needle in r.stdout:
            return r.stdout
        return None
    out = wait_for(check, timeout=timeout)
    if out is None:
        cur = run_bm(env, "peek", target, check=False).stdout
        raise AssertionError(f"timed out waiting for {needle!r} in {target}; screen:\n{cur}")
    return out


def wait_gone(env, target, needle, timeout=8.0):
    def check():
        r = run_bm(env, "peek", target, check=False)
        return r.returncode == 0 and needle not in r.stdout
    if not wait_for(check, timeout=timeout):
        cur = run_bm(env, "peek", target, check=False).stdout
        raise AssertionError(f"{needle!r} still on {target}; screen:\n{cur}")


def start_terminal(env, name, inner_name):
    run_bm(env, "detach", "--size", "100", "24", "--name", name, "--",
           bm, "shell", "--name", inner_name, "/bin/sh")
    wait_peek(env, name, "Records")


def bus_sock_path(h):
    return os.path.join(h, ".local", "state", "backmux", "bus", "sock")


def approvals_dir(h):
    return os.path.join(h, ".local", "state", "backmux", "approvals")


# --- (d) No bus + no TTY fails immediately with exact error ---
h_d, env_d = make_env("case_d")
try:
    run_bm(env_d, "remote", "add", "here", "--", "sh", "-c")
    port_d = pick_port()
    opened_d = os.path.join(h_d, "opened.txt")
    env_d["BACKMUX_TEST_OPENED"] = opened_d
    script_d = f"echo https://claude.ai/oauth?redirect_uri=http%3A%2F%2F127.0.0.1%3A{port_d}%2Fcb; sleep 2"
    r = run_bm(env_d, "remote", "agent-auth", "here", "claude", "--", "sh", "-c", script_d, check=False)
    assert r.returncode != 0, f"(d) expected nonzero exit, got {r.returncode}"
    assert "no Backmux terminal is open to approve this sign-in" in r.stderr, f"(d) unexpected stderr: {r.stderr!r}"
    assert not os.path.exists(opened_d), "(d) browser should not open without terminal or TTY"
finally:
    cleanup_env(env_d)
print("PASS: (d) no bus + no TTY fails immediately with exact error")


# --- (a) Two terminals via bus + focus preserved + Ctrl-Space a + O_EXCL race ---
h_a, env_a = make_env("case_a")
try:
    run_bm(env_a, "config", "set", "chat-name", "alice")
    run_bm(env_a, "remote", "add", "here", "--", "sh", "-c")
    start_terminal(env_a, "term1", "sh1")
    assert wait_for(lambda: os.path.exists(bus_sock_path(h_a))), "primary did not create bus/sock"
    start_terminal(env_a, "term2", "sh2")
    time.sleep(0.3)

    port_a = pick_port()
    opened_a = os.path.join(h_a, "opened.txt")
    done_a = os.path.join(h_a, "done")
    env_a_auth = env_a.copy()
    env_a_auth["BACKMUX_TEST_OPENED"] = opened_a
    url_a = f"https://claude.ai/oauth?redirect_uri=http%3A%2F%2F127.0.0.1%3A{port_a}%2Fcb"
    script_a = f"echo {url_a}; while [ ! -f '{done_a}' ]; do sleep 0.05; done"
    proc_a = subprocess.Popen([bm, "remote", "agent-auth", "here", "claude", "--", "sh", "-c", script_a],
                              env=env_a_auth, stdin=subprocess.DEVNULL,
                              stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
    try:
        wait_peek(env_a, "term1", "Sign-in: claude on here (claude.ai)")
        wait_peek(env_a, "term1", "[Authorize]")
        wait_peek(env_a, "term2", "Sign-in: claude on here (claude.ai)")

        # Active pane must keep keyboard focus: plain Enter goes to sh1, NOT popup!
        run_bm(env_a, "send", "term1", "echo STILL_FOCUSED_OK", "-k", "Enter")
        wait_peek(env_a, "term1", "STILL_FOCUSED_OK")
        assert "Sign-in: claude on here (claude.ai)" in run_bm(env_a, "peek", "term1").stdout, \
            "plain Enter dismissed or stole focus from popup"

        # Authorize via Ctrl-Space a on term1.
        run_bm(env_a, "send", "term1", "-k", "C-Space", "a")
        assert wait_for(lambda: os.path.exists(opened_a) and os.path.getsize(opened_a) > 0), \
            "authorizing popup did not open browser URL"
        assert open(opened_a).read().strip() == url_a

        # Second terminal must dismiss popup and show who answered.
        wait_gone(env_a, "term2", "[Authorize]")
        wait_peek(env_a, "term2", "Sign-in authorized by alice:z")

        open(done_a, "w").write("ok\n")
        out_a, err_a = proc_a.communicate(timeout=5)
        assert proc_a.returncode == 0, f"(a) agent-auth failed: rc={proc_a.returncode} err={err_a!r}"
        # Approval files must be cleaned up.
        assert not os.listdir(approvals_dir(h_a)), f"(a) leftover approval files: {os.listdir(approvals_dir(h_a))}"
    finally:
        if proc_a.poll() is None:
            proc_a.kill()
            proc_a.wait()

    # Atomic O_EXCL check: pre-create .decision after popup opens, verify term1 does not overwrite it.
    req_id = "racecheck01"
    req_path = os.path.join(approvals_dir(h_a), f"{req_id}.json")
    dec_path = os.path.join(approvals_dir(h_a), f"{req_id}.decision")
    with open(req_path, "w") as f:
        json.dump({
            "id": req_id, "kind": "signin", "to": "alice", "agent": "codex",
            "machine": "box", "host": "auth.openai.com", "url": "https://auth.openai.com/x",
            "created_ms": int(time.time() * 1000),
        }, f)
    # Notify bus using hello tool
    sock_dir = os.path.dirname(bus_sock_path(h_a))
    cwd = os.getcwd()
    os.chdir(sock_dir)
    try:
        s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        s.connect("sock")
        s.sendall(f"hello tool pid=12345 v=5\napproval_open {req_id}\n".encode())
        s.close()
    finally:
        os.chdir(cwd)
    wait_peek(env_a, "term1", "Sign-in: codex on box (auth.openai.com)")
    with open(dec_path, "w") as f:
        f.write('{"decision":"allow","by":"other:z9"}\n')
    run_bm(env_a, "send", "term1", "-k", "C-Space", "a")
    wait_peek(env_a, "term1", "Sign-in already authorized by other:z9")
    assert '"by":"other:z9"' in open(dec_path).read(), "O_EXCL failed: existing .decision was overwritten"
    os.unlink(req_path)
    os.unlink(dec_path)
finally:
    cleanup_env(env_a)
print("PASS: (a) two terminals via bus, focus preserved, Ctrl-Space a, O_EXCL race")


# --- (b) Clicking [Deny] fails closed and cleans up ---
h_b, env_b = make_env("case_b")
try:
    run_bm(env_b, "config", "set", "chat-name", "alice")
    run_bm(env_b, "remote", "add", "here", "--", "sh", "-c")
    start_terminal(env_b, "term1", "sh1")
    assert wait_for(lambda: os.path.exists(bus_sock_path(h_b)))

    port_b = pick_port()
    opened_b = os.path.join(h_b, "opened.txt")
    env_b_auth = env_b.copy()
    env_b_auth["BACKMUX_TEST_OPENED"] = opened_b
    url_b = f"https://claude.ai/oauth?redirect_uri=http%3A%2F%2F127.0.0.1%3A{port_b}%2Fcb"
    proc_b = subprocess.Popen([bm, "remote", "agent-auth", "here", "claude", "--", "sh", "-c", f"echo {url_b}; sleep 10"],
                              env=env_b_auth, stdin=subprocess.DEVNULL,
                              stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
    try:
        screen = wait_peek(env_b, "term1", "[Deny]")
        deny_row = deny_col = None
        for r_idx, line in enumerate(screen.splitlines()):
            c_idx = line.find("[Deny]")
            if c_idx >= 0:
                deny_row, deny_col = r_idx, c_idx + 1
                break
        assert deny_row is not None, f"could not locate [Deny] in screen:\n{screen}"
        run_bm(env_b, "send", "term1", "--mouse", f"press,{deny_col},{deny_row}",
               "--mouse", f"release,{deny_col},{deny_row}")
        _, err_b = proc_b.communicate(timeout=5)
        assert proc_b.returncode != 0, f"(b) expected nonzero exit on deny, got 0"
        assert "sign-in denied" in err_b, f"(b) unexpected stderr: {err_b!r}"
        assert not os.path.exists(opened_b), "(b) browser opened despite deny"
        assert not os.listdir(approvals_dir(h_b)), f"(b) leftover files: {os.listdir(approvals_dir(h_b))}"
    finally:
        if proc_b.poll() is None:
            proc_b.kill()
            proc_b.wait()
finally:
    cleanup_env(env_b)
print("PASS: (b) [Deny] closes sign-in, cleans up files, and fails closed")


# --- (c) Timeout fails closed and cleans up ---
h_c, env_c = make_env("case_c")
try:
    run_bm(env_c, "config", "set", "chat-name", "alice")
    run_bm(env_c, "remote", "add", "here", "--", "sh", "-c")
    start_terminal(env_c, "term1", "sh1")
    assert wait_for(lambda: os.path.exists(bus_sock_path(h_c)))

    port_c = pick_port()
    opened_c = os.path.join(h_c, "opened.txt")
    env_c_auth = env_c.copy()
    env_c_auth["BACKMUX_TEST_OPENED"] = opened_c
    env_c_auth["BACKMUX_TEST_APPROVAL_TIMEOUT_MS"] = "700"
    url_c = f"https://claude.ai/oauth?redirect_uri=http%3A%2F%2F127.0.0.1%3A{port_c}%2Fcb"
    r_c = run_bm(env_c_auth, "remote", "agent-auth", "here", "claude", "--", "sh", "-c",
                 f"echo {url_c}; sleep 10", check=False)
    assert r_c.returncode != 0, "(c) expected nonzero exit on timeout"
    assert "timed out" in r_c.stderr, f"(c) unexpected stderr: {r_c.stderr!r}"
    assert not os.path.exists(opened_c), "(c) browser opened despite timeout"
    assert not os.listdir(approvals_dir(h_c)), f"(c) leftover files: {os.listdir(approvals_dir(h_c))}"
    wait_gone(env_c, "term1", "[Authorize]")
finally:
    cleanup_env(env_c)
print("PASS: (c) timeout fails closed, dismisses popup, and cleans up files")


# --- (e) `hello tool pid=... v=5` never enters copies[] / primary succession ---
h_e, env_e = make_env("case_e")
try:
    start_terminal(env_e, "term1", "sh1")
    assert wait_for(lambda: os.path.exists(bus_sock_path(h_e)))
    sock_dir = os.path.dirname(bus_sock_path(h_e))
    cwd = os.getcwd()
    os.chdir(sock_dir)
    try:
        obs = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        obs.settimeout(2.0)
        obs.connect("sock")
        obs.sendall(b"hello pid=888888 start=9999999999999 v=5\n")
        # Read initial copies + map lines until "end"
        buf = b""
        while b"\nend\n" not in buf and not buf.startswith(b"end\n"):
            chunk = obs.recv(4096)
            if not chunk:
                break
            buf += chunk

        # Now connect a tool client with hello tool
        tool = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        tool.connect("sock")
        tool.sendall(b"hello tool pid=777777 v=5\napproval_open nonexistent\n")
        time.sleep(0.15)
        tool.close()
        time.sleep(0.15)

        # Trigger another real client join to force a fresh `copies` broadcast
        obs2 = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        obs2.connect("sock")
        obs2.sendall(b"hello pid=888889 start=9999999999998 v=5\n")
        obs.settimeout(1.0)
        extra = b""
        try:
            while True:
                c = obs.recv(4096)
                if not c:
                    break
                extra += c
                if b"copies " in extra and b"888889:" in extra:
                    break
        except socket.timeout:
            pass
        obs2.close()
        obs.close()
        all_text = (buf + extra).decode(errors="replace")
        assert "888888:" in all_text and "888889:" in all_text, f"(e) observer did not see copies: {all_text!r}"
        assert "777777" not in all_text, f"(e) tool pid entered copies[]: {all_text!r}"
    finally:
        os.chdir(cwd)
finally:
    cleanup_env(env_e)
print("PASS: (e) hello tool pid=... v=5 never enters primary's copies[] list")
PY
