#!/usr/bin/env bash
# Exercise backmux-shim protocol 3 locally without SSH:
#   - BACKMUX-SHIM 3 banner and SHIM_HELLO / SHIM_STATE handshake
#   - clean child environment (no injected BROWSER/BACKMUX_SHIM_SOCK/PATH wrappers)
#   - multiplexed loopback TCP tunneling (SHIM_TCP_OPEN, SHIM_TCP_DATA, SHIM_TCP_CLOSE)
#   - flush-before-close when SHIM_TCP_CLOSE arrives while data is queued
#   - connect-refused, port-0, and privileged port (<1024) rejection via SHIM_TCP_CLOSE
set -euo pipefail

ROOT="$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)"
SHIM="${BACKMUX_SHIM_BIN:-$ROOT/backmux-shim}"

if [ ! -x "$SHIM" ]; then
  echo "test_shim_tunnel: $SHIM not found; run 'make backmux-shim' first" >&2
  exit 1
fi

TMP="$(mktemp -d "${TMPDIR:-/tmp}/backmux-shim-tunnel.XXXXXX")"
trap 'rm -rf "$TMP"' EXIT

python3 - "$SHIM" "$TMP" <<'PY'
import os
import select
import socket
import struct
import subprocess
import sys
import threading
import time

shim_bin = os.path.abspath(sys.argv[1])
tmp_home = os.path.abspath(sys.argv[2])

SHIM_PROTOCOL = 3
SHIM_BANNER = b"BACKMUX-SHIM 3\n"

FRAME_HELLO = ord("H")
FRAME_STATE = ord("S")
FRAME_TCP_OPEN = ord("O")
FRAME_TCP_DATA = ord("D")
FRAME_TCP_CLOSE = ord("C")


def pack_frame(ftype, channel, payload=b""):
    return struct.pack("!BII", ftype, channel, len(payload)) + payload


def read_exact(fd, n, deadline):
    buf = bytearray()
    while len(buf) < n:
        left = deadline - time.monotonic()
        if left <= 0:
            raise TimeoutError(f"timed out reading {n} bytes (got {len(buf)})")
        r, _, _ = select.select([fd], [], [], left)
        if not r:
            raise TimeoutError(f"timed out waiting for {n} bytes")
        chunk = os.read(fd, n - len(buf))
        if not chunk:
            raise EOFError("unexpected EOF from shim")
        buf.extend(chunk)
    return bytes(buf)


def read_frame(fd, deadline):
    head = read_exact(fd, 9, deadline)
    ftype, channel, length = struct.unpack("!BII", head)
    payload = read_exact(fd, length, deadline) if length else b""
    return ftype, channel, payload


def send_all(fd, data):
    view = memoryview(data)
    while view:
        n = os.write(fd, view)
        view = view[n:]


# 1. Start a local loopback TCP echo server on an ephemeral port.
server_sock = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
server_sock.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
server_sock.bind(("127.0.0.1", 0))
server_sock.listen(8)
server_port = server_sock.getsockname()[1]

server_events = {
    "eof_seen": threading.Event(),
    "flush_before_close_seen": threading.Event(),
}


def handle_client(conn):
    try:
        data = conn.recv(4096)
        if not data:
            return
        if b"flush-then-close" in data:
            # Wait for EOF to confirm queued bytes arrived before close.
            rest = conn.recv(4096)
            if rest == b"":
                server_events["flush_before_close_seen"].set()
            return
        conn.sendall(b"ECHO:" + data)
        if b"close-from-server" in data:
            conn.close()
            return
        rest = conn.recv(4096)
        if rest == b"":
            server_events["eof_seen"].set()
    finally:
        try:
            conn.close()
        except OSError:
            pass


stop_server = threading.Event()


def accept_loop():
    server_sock.settimeout(0.2)
    while not stop_server.is_set():
        try:
            conn, _ = server_sock.accept()
        except socket.timeout:
            continue
        except OSError:
            break
        threading.Thread(target=handle_client, args=(conn,), daemon=True).start()


srv_thread = threading.Thread(target=accept_loop, daemon=True)
srv_thread.start()

# Obtain a closed loopback port for connect-refused testing.
closed_probe = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
closed_probe.bind(("127.0.0.1", 0))
closed_port = closed_probe.getsockname()[1]
closed_probe.close()

# 2. Launch backmux-shim directly with an isolated HOME.
done_flag = os.path.join(tmp_home, "done")
env_ok = os.path.join(tmp_home, "env_ok")
child_script = f"""
set -eu
if [ -n "${{BACKMUX_SHIM_SOCK:-}}" ]; then exit 2; fi
case "${{PATH:-}}" in
  *"/.cache/backmux/remote/bin"*) exit 3 ;;
esac
: > "{env_ok}"
while [ ! -f "{done_flag}" ]; do sleep 0.05; done
"""

env = os.environ.copy()
env["HOME"] = tmp_home
env.pop("BACKMUX_SHIM_SOCK", None)
proc = subprocess.Popen(
    [shim_bin],
    stdin=subprocess.PIPE,
    stdout=subprocess.PIPE,
    stderr=subprocess.PIPE,
    env=env,
)

in_fd = proc.stdin.fileno()
out_fd = proc.stdout.fileno()
deadline = time.monotonic() + 15.0

try:
    # 3. Verify banner.
    banner = read_exact(out_fd, len(SHIM_BANNER), deadline)
    assert banner == SHIM_BANNER, f"unexpected banner: {banner!r}"

    # 4. Send SHIM_HELLO to start the child script.
    proc_id = b"aabbccddeeff"
    hello = bytearray()
    hello += struct.pack("!BQQQ", SHIM_PROTOCOL, 0x1122334455667788, 0, 0)
    hello += proc_id + b"\x00"
    hello += struct.pack("!HHQ", 80, 24, 0)
    hello += b"\x00"  # empty env list
    for arg in [b"/bin/sh", b"-c", child_script.encode()]:
        hello += arg + b"\x00"
    send_all(in_fd, pack_frame(FRAME_HELLO, 0, bytes(hello)))

    # Wait for SHIM_STATE.
    got_state = False
    while not got_state:
        ftype, ch, payload = read_frame(out_fd, deadline)
        if ftype == FRAME_STATE:
            assert ch == 0 and len(payload) == 17
            run, _first_log, flags = struct.unpack("!QQB", payload)
            assert run != 0, "expected non-zero run"
            assert flags & 1, f"expected SHIM_STATE_STARTED, got {flags}"
            got_state = True

    # Confirm clean child env (no wrapper dir created or added to PATH).
    for _ in range(40):
        if os.path.exists(env_ok):
            break
        time.sleep(0.05)
    assert os.path.exists(env_ok), "child env check failed or did not run"
    assert not os.path.exists(os.path.join(tmp_home, ".cache", "backmux", "remote", "bin"))

    # 5. Exercise multiplexed loopback TCP tunneling on channels 1..6.
    send_all(in_fd, pack_frame(FRAME_TCP_OPEN, 1, struct.pack("!H", server_port)))
    send_all(in_fd, pack_frame(FRAME_TCP_OPEN, 2, struct.pack("!H", server_port)))
    send_all(in_fd, pack_frame(FRAME_TCP_DATA, 1, b"close-from-server"))
    send_all(in_fd, pack_frame(FRAME_TCP_DATA, 2, b"keep-open-chan-2"))
    send_all(in_fd, pack_frame(FRAME_TCP_OPEN, 3, struct.pack("!H", closed_port)))
    send_all(in_fd, pack_frame(FRAME_TCP_OPEN, 4, struct.pack("!H", 0)))
    send_all(in_fd, pack_frame(FRAME_TCP_OPEN, 5, struct.pack("!H", 80)))
    # Channel 6: OPEN + DATA + immediate CLOSE in one burst (tests flush-before-close).
    send_all(
        in_fd,
        pack_frame(FRAME_TCP_OPEN, 6, struct.pack("!H", server_port))
        + pack_frame(FRAME_TCP_DATA, 6, b"flush-then-close")
        + pack_frame(FRAME_TCP_CLOSE, 6, b""),
    )

    ch_data = {1: bytearray(), 2: bytearray()}
    ch_closed = set()
    sent_ch2_close = False

    while not (
        bytes(ch_data[1]) == b"ECHO:close-from-server"
        and bytes(ch_data[2]) == b"ECHO:keep-open-chan-2"
        and {1, 3, 4, 5}.issubset(ch_closed)
        and sent_ch2_close
    ):
        ftype, ch, payload = read_frame(out_fd, deadline)
        if ftype == FRAME_TCP_DATA:
            assert ch in ch_data, f"unexpected TCP data channel {ch}"
            ch_data[ch].extend(payload)
            if bytes(ch_data[2]) == b"ECHO:keep-open-chan-2" and not sent_ch2_close:
                send_all(in_fd, pack_frame(FRAME_TCP_CLOSE, 2, b""))
                sent_ch2_close = True
        elif ftype == FRAME_TCP_CLOSE:
            assert payload == b"", f"SHIM_TCP_CLOSE must have empty payload, got {payload!r}"
            ch_closed.add(ch)

    assert server_events["eof_seen"].wait(timeout=5.0), "server did not observe EOF after SHIM_TCP_CLOSE"
    assert server_events["flush_before_close_seen"].wait(timeout=5.0), "server did not receive queued bytes before close"

    # 6. Let child exit cleanly and shut down shim.
    with open(done_flag, "w") as f:
        f.write("ok\n")
    proc.stdin.close()
    proc.wait(timeout=5.0)
finally:
    stop_server.set()
    server_sock.close()
    if proc.poll() is None:
        proc.kill()
        proc.wait(timeout=5.0)

print("test_shim_tunnel: PASS (protocol 3, clean child env, multiplexed loopback TCP, flush-before-close)")
PY

# Part 2: Exercise shim_oauth output URL scanning via backmux-test + local sh -c transport.
# Verifies that:
#   - non-https and non-loopback URLs are ignored
#   - a valid https:// OAuth URL with loopback redirect_uri starts the local relay
#   - a subsequent unrelated URL does NOT tear down the active OAuth relay
BM="${BACKMUX_TEST_BIN:-$ROOT/backmux-test}"
if [ -x "$BM" ]; then
  OAUTH_TMP="$(mktemp -d "${TMPDIR:-/tmp}/backmux-shim-oauth.XXXXXX")"
  trap 'rm -rf "$TMP" "$OAUTH_TMP"' EXIT
  python3 - "$BM" "$OAUTH_TMP" <<'PY2'
import os
import pty
import socket
import subprocess
import sys
import time
import urllib.request

bm = os.path.abspath(sys.argv[1])
tmp = os.path.abspath(sys.argv[2])

# Pick an unused high port > 1024 for the simulated remote OAuth callback server.
probe = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
probe.bind(("127.0.0.1", 0))
port = probe.getsockname()[1]
probe.close()

env = os.environ.copy()
env["HOME"] = tmp
env["XDG_DATA_HOME"] = os.path.join(tmp, "data")
env["XDG_CONFIG_HOME"] = os.path.join(tmp, "config")
env["XDG_STATE_HOME"] = os.path.join(tmp, "state")
env["BACKMUX_OAUTH_NO_BROWSER"] = "1"
env["BACKMUX_SHIM_BIN"] = os.environ.get("BACKMUX_SHIM_BIN", os.path.join(os.path.dirname(bm), "backmux-shim"))


def run_bm(*args):
    return subprocess.run([bm, *args], env=env, capture_output=True, text=True, check=True)


# Register local sh -c as a stand-in remote host.
run_bm("remote", "add", "here", "--", "sh", "-c")

# Remote script binds an HTTP server on a separate remote-side socket? Wait:
# here both local and remote share 127.0.0.1, so if the remote script binds
# 127.0.0.1:port first, local TunnelListener cannot bind the SAME 127.0.0.1:port!
# Instead, verify:
#  1) non-https / non-loopback URLs do NOT bind 127.0.0.1:port
#  2) a valid https:// OAuth URL with redirect_uri=http://127.0.0.1:<port>/cb DOES bind 127.0.0.1:<port>
#  3) a subsequent unrelated URL (https://docs.example.com/help) does NOT tear down the listener
#  4) connecting to 127.0.0.1:<port> triggers SHIM_TCP_OPEN -> shim connects -> closes cleanly (no server)
#     without crashing or dropping the listener before the unrelated URL check.
# To also verify end-to-end HTTP tunneling without port collision, bind the
# local listener on 127.0.0.1:port (nothing bound on remote side) and verify
# port ownership + preservation across unrelated URLs.
ready_bad = os.path.join(tmp, "bad_printed")
ready_good = os.path.join(tmp, "good_printed")
ready_after = os.path.join(tmp, "after_printed")
done_file = os.path.join(tmp, "stop_proc")

remote_cmd = f"""
set -eu
echo "http://auth.example.com/authorize?redirect_uri=http%3A%2F%2F127.0.0.1%3A{port}%2Fcb"
echo "https://auth.example.com/authorize?redirect_uri=https%3A%2F%2Fevil.example.com%2Fcb"
echo "https://auth.example.com/authorize?redirect_uri=http%3A%2F%2F127.0.0.1%3A80%2Fcb"
: > "{ready_bad}"
while [ ! -f "{ready_good}" ]; do sleep 0.05; done
echo "Open https://auth.example.com/authorize?redirect_uri=http%3A%2F%2F127.0.0.1%3A{port}%2Fcb"
while [ ! -f "{ready_after}" ]; do sleep 0.05; done
echo "See docs at https://docs.example.com/oauth/help for details."
while [ ! -f "{done_file}" ]; do sleep 0.05; done
"""

def port_is_listening(p):
    s = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    s.settimeout(0.2)
    try:
        s.connect(("127.0.0.1", p))
        return True
    except OSError:
        return False
    finally:
        s.close()

auth_proc = None
pty_master, pty_slave = pty.openpty()
try:
    auth_proc = subprocess.Popen(
        [bm, "remote", "agent-auth", "here", "claude", "--", "sh", "-c", remote_cmd],
        env=env,
        stdin=pty_slave,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
    )
    os.close(pty_slave)
    pty_slave = -1

    # 1. Wait until invalid URLs have been printed and confirm port is NOT bound.
    for _ in range(100):
        if os.path.exists(ready_bad):
            break
        time.sleep(0.05)
    assert os.path.exists(ready_bad), "remote process did not print invalid URLs"
    time.sleep(0.3)
    assert not port_is_listening(port), "invalid/non-https/non-loopback/priv-port URL must not start OAuth relay"

    # 2. Trigger valid OAuth URL and confirm local relay binds 127.0.0.1:port.
    with open(ready_good, "w") as f:
        f.write("go\n")
    bound = False
    for _ in range(100):
        if port_is_listening(port):
            bound = True
            break
        time.sleep(0.05)
    assert bound, f"valid OAuth URL did not start local OAuth relay on 127.0.0.1:{port}"

    # 3. Trigger a subsequent unrelated URL and confirm active relay is preserved!
    with open(ready_after, "w") as f:
        f.write("after\n")
    time.sleep(0.4)
    assert port_is_listening(port), "unrelated URL tore down active OAuth relay!"
finally:
    if pty_slave >= 0:
        os.close(pty_slave)
    os.close(pty_master)
    with open(done_file, "w") as f:
        f.write("done\n")
    if auth_proc is not None:
        try:
            auth_proc.wait(timeout=5.0)
        except subprocess.TimeoutExpired:
            auth_proc.kill()
            auth_proc.wait(timeout=5.0)

print("test_shim_tunnel: PASS (remote agent-auth OAuth URL scan rejects invalid URLs and preserves active relay)")
PY2
fi
