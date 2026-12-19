#!/usr/bin/env bash
# Exercise admission and exit independently of a broker's cleanup timing.
set -euo pipefail
. "$(dirname "$0")/as_test_user.sh"
if [ "${BACKMUX_CONSOLE_TRANSPORT:-}" = fifo ]; then
    echo "test_screen_control: SKIP (requires Unix sockets)"
    exit 0
fi
python3 - "${BACKMUX_TEST_BIN:-./backmux-test}" <<'PY'
import json
import os
from pathlib import Path
import select
import signal
import socket
import struct
import subprocess
import sys
import tempfile

bm = str(Path(sys.argv[1]).resolve())


def request(listener):
    conn, _ = listener.accept()
    conn.settimeout(2)
    with conn.makefile("rb") as stream:
        assert stream.read(8) == b"holdctl1"
        size, = struct.unpack("!I", stream.read(4))
        assert stream.read(size) == b"send\ntext 6f6e65\n"
    return conn


def answer(conn, message):
    with conn:
        conn.sendall(struct.pack("!I", len(message)) + message)


def scenario(home, mode):
    env = dict(HOME=home, PATH="/usr/bin:/bin")

    def run(*args):
        return subprocess.check_output([bm, *args], cwd=home, env=env, text=True, timeout=5).strip()

    ident = run("detach", "--name", "target", "--", "/bin/sh", "-c", "echo ready; exec /bin/sleep 60")
    path = Path(home, ".local/state/backmux", ident + ".json")
    saved = path.read_bytes()
    record = json.loads(saved)
    endpoint = Path(record["console_sock"])
    child = record["pid"]
    broker = record["broker_pid"]
    client = None
    # Keep the real program and its pid. Hold the broker so its normal
    # cleanup cannot remove the endpoint and hide the exit race.
    run("wait", ident, "--match", "ready", "--timeout", "3000")
    os.kill(broker, signal.SIGSTOP)
    try:
        endpoint.rename(endpoint.with_suffix(".original"))
        with socket.socket(socket.AF_UNIX) as listener:
            listener.settimeout(2)
            listener.bind(str(endpoint))
            listener.listen()
            client = subprocess.Popen([bm, "send", ident, "one"], cwd=home, env=env,
                                      stdout=subprocess.PIPE, stderr=subprocess.PIPE)
            conn = request(listener)
            if mode == "refused":
                # Leave a socket with no listener for the next connect.
                listener.close()
            answer(conn, b"error busy\n")
            if mode == "refused":
                assert not select.select([client.stdout], [], [], 0.2)[0]
            else:
                # A single recheck after arming the watch closes the race.
                answer(request(listener), b"error busy\n")
                assert not select.select([listener, client.stdout], [], [], 0.2)[0]
            if mode in ("busy", "refused"):
                os.kill(child, signal.SIGTERM)
            else:
                if mode == "changed":
                    record["broker_pid"] += 1
                    path.write_text(json.dumps(record))
                os.utime(endpoint, None)
                if mode == "available":
                    answer(request(listener), b"ok seq=1\n")
                elif mode == "lost":
                    # The input was accepted. Drop only the acknowledgement.
                    request(listener).close()
            _, err = client.communicate(timeout=3)
            if listener.fileno() >= 0:
                assert not select.select([listener], [], [], 0)[0], "duplicate request"
            if mode in ("busy", "refused"):
                assert client.returncode == 8 and b"has ended" in err, err
            elif mode == "changed":
                assert client.returncode == 11 and b"console changed" in err, err
            elif mode == "available":
                assert client.returncode == 0, err
            else:
                assert client.returncode == 3, err
            print(mode, client.returncode)
    finally:
        if client and client.poll() is None:
            client.kill()
            client.wait()
        if mode == "changed":
            path.write_bytes(saved)
        try:
            os.kill(child, signal.SIGTERM)
        except ProcessLookupError:
            pass
        try:
            endpoint.with_suffix(".original").replace(endpoint)
        finally:
            os.kill(broker, signal.SIGCONT)
        run("wait", ident, "--exit", "--timeout", "3000")


for mode in ("busy", "refused", "available", "lost", "changed"):
    with tempfile.TemporaryDirectory(dir="/tmp") as home:
        scenario(home, mode)
print("test_screen_control: PASS")
PY
