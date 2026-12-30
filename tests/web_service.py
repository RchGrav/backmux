"""Standalone isolated managed web service lifecycle regressions."""
import atexit
import json
import os
from pathlib import Path
import select
import shutil
import socket
import subprocess
import sys
import tempfile
import time
from urllib.request import ProxyHandler, build_opener

binary = str(Path(sys.argv[1]).resolve())
fixture = tempfile.TemporaryDirectory(prefix="bm-web-service-")
root = Path(fixture.name)
for key in ("BACKMUX_ID", "BACKMUX_NAME", "BACKMUX_PARENT", "BACKMUX_STORE"):
    os.environ.pop(key, None)
for key, child in (("HOME", "home"), ("XDG_STATE_HOME", "state"), ("XDG_CONFIG_HOME", "config")):
    (root / child).mkdir()
    os.environ[key] = str(root / child)
os.environ["BACKMUX_ACTOR_HOME"] = str(root / "home")
os.chdir(root)
subprocess.run(["git", "init", "-q"], check=True)
subprocess.run(["git", "-c", "user.name=Test", "-c", "user.email=test@example.org", "commit", "-qm", "init", "--allow-empty"], check=True)
status = root / "state/backmux/web/status.json"


def cleanup():
    records = subprocess.run([binary, "ps", "-q"], capture_output=True, text=True, timeout=15)
    for ident in records.stdout.split():
        subprocess.run([binary, "kill", ident], capture_output=True, timeout=15)
    os.chdir(root.parent)
    fixture.cleanup()


atexit.register(cleanup)


def command(*args, succeeds=True):
    run = subprocess.run([binary, *args], text=True, capture_output=True, timeout=20)
    assert (run.returncode == 0) == succeeds, (args, run.returncode, run.stdout, run.stderr)
    return run.stdout if succeeds else run.stderr


def observe():
    return json.loads(command("api", "process.observe", '{"target":"backmux-web"}'))["data"]


def running():
    # Each call starts a fresh client. The process remains in the same store.
    service = observe()
    live = json.loads(command("api", "web.status"))["data"]
    assert service["type"] == "Service" and service["state"] == "running", service
    assert service["records_exit"] and not service["console"]
    assert live["running"] and live["pid"] == service["pid"]
    assert live["status"]["execution"] == service["execution"]
    with build_opener(ProxyHandler({})).open(live["url"], timeout=4) as response:
        assert response.status == 200
    return service


with socket.socket() as available:
    available.bind(("127.0.0.1", 0))
    initial_address = "127.0.0.1:%d" % available.getsockname()[1]
command("api", "web.control", json.dumps({"action": "configure", "mode": "http-only", "http_only_addr": initial_address}))
command("web", "start")
command("web", "stop")
stopped = observe()
assert stopped["state"] == "exited" and stopped["exit_code"] is not None, stopped
# The launch client can be a terminal. Closing it must leave the Service alive.
client = command("detach", "--", binary, "web", "start").strip()
assert command("wait", client, "--exit", "--timeout", "10000").strip() == "0"
first = running()
assert first["id"] == stopped["id"]
assert "service_id=" + first["id"] in command("web", "status")
assert "listening on" in command("logs", first["id"])
command("web", "start")
assert running()["execution"] == first["execution"]

# Refuse to signal a live process on the strength of stale or altered status.
original = status.read_bytes()
try:
    fake = json.loads(original)
    fake["execution"]["id"] = "0" * 32
    status.write_text(json.dumps(fake))
    assert not json.loads(command("api", "web.status"))["data"]["running"]
    command("web", "start", succeeds=False)
    command("web", "stop", succeeds=False)
    assert observe()["state"] == "running"
    with subprocess.Popen(["cat"], stdin=subprocess.PIPE) as other:
        try:
            fake = json.loads(original)
            fake["pid"] = other.pid
            status.write_text(json.dumps(fake))
            command("web", "stop", succeeds=False)
            assert other.poll() is None and observe()["state"] == "running"
        finally:
            other.stdin.close()
finally:
    status.write_bytes(original)

# A blocked port must leave the original server running on restart.
with socket.socket() as blocker:
    blocker.bind(("127.0.0.1", 0))
    blocker.listen()
    address = "127.0.0.1:%d" % blocker.getsockname()[1]
    command("api", "web.control", json.dumps({"action": "configure", "http_only_addr": address}))
    command("api", "web.control", '{"action":"restart"}', succeeds=False)
    assert running()["execution"] == first["execution"]

command("web", "restart")
second = running()
assert first["id"] == second["id"] and first["execution"] != second["execution"]
assert address in command("web", "status")
# An accepted connection may outlive the listening socket. Restart must
# reuse the same port while the client still holds its end of the connection.
with socket.create_connection(("127.0.0.1", int(address.split(":")[1])), timeout=5) as client:
    client.sendall(b"GET / HTTP/1.1\r\nHost: " + address.encode() + b"\r\n\r\n")
    assert client.recv(128).startswith(b"HTTP/1.1 200")
    command("web", "restart")
    third = running()
    assert third["id"] == second["id"] and third["execution"] != second["execution"]
    assert address in command("web", "status")
command("web", "stop")
assert observe()["state"] == "exited"
command("web", "stop")

# The native command can restart the same service. Stop also works while
# its new execution has yet to publish listener status.
command("start", first["id"])
command("web", "stop")
assert observe()["state"] == "exited"

# A failure after process creation should surface the actual diagnostic and
# keep it available in the manager's log for a different client.
token = status.with_name("operator.token")
saved = token.with_name("saved-token")
token.rename(saved)
try:
    token.mkdir()
    error = command("web", "start", succeeds=False)
    assert "operator.token" in error and "backmux logs" in error, error
    assert "operator.token" in command("logs", first["id"])
finally:
    token.rmdir()
    saved.rename(token)

# A foreground listener has its own caller. The web control path must not
# signal that process, even with a valid live PID in status.json.
with subprocess.Popen([binary, "web", "--http-only", address],
                      stderr=subprocess.PIPE, text=True) as foreground:
    try:
        assert select.select([foreground.stderr], [], [], 8)[0]
        assert "listening on" in foreground.stderr.readline()
        assert "outside the web service" in command("web", "start", succeeds=False)
        assert "outside the web service" in command("web", "stop", succeeds=False)
        assert foreground.poll() is None
    finally:
        foreground.terminate()
        foreground.wait(timeout=8)

# A pre-9d44ce07 detached daemon (PPID == 1, PGID == pid, stdio -> web/server.log)
# must migrate cleanly into the managed backmux-web service on `web start`.
legacy_log = status.with_name("server.log")
if legacy_log.is_symlink():
    legacy_log.unlink()
spawn_legacy = (
    "import os, subprocess, sys; "
    "f = open(sys.argv[2], 'ab', buffering=0); "
    "p = subprocess.Popen([sys.argv[1], 'web', '--http-only', sys.argv[3]], "
    "stdin=subprocess.DEVNULL, stdout=f, stderr=f, start_new_session=True); "
    "print(p.pid)"
)
legacy_pid = int(subprocess.check_output(
    [sys.executable, "-c", spawn_legacy, binary, str(legacy_log), address],
    text=True,
    timeout=10,
).strip())
try:
    deadline = time.monotonic() + 8.0
    while time.monotonic() < deadline:
        cur = json.loads(status.read_text())
        if cur.get("running") and cur.get("pid") == legacy_pid:
            break
        select.select([], [], [], 0.05)
    else:
        raise AssertionError(f"legacy daemon {legacy_pid} never published status")
    command("web", "start")
    migrated = running()
    assert migrated["id"] == first["id"]
    command("web", "stop")
    assert observe()["state"] == "exited"
finally:
    try:
        os.kill(legacy_pid, 15)
    except ProcessLookupError:
        pass

# Atomic binary upgrade on disk must automatically roll managed backmux-web
# onto the replaced executable inode via DirWatcher without manual intervention.
with tempfile.TemporaryDirectory(prefix="bm-web-roll-") as bin_dir:
    inst_bin = Path(bin_dir) / "backmux"
    shutil.copy2(binary, inst_bin)
    inst_bin.chmod(0o755)
    first_ino = inst_bin.stat().st_ino
    subprocess.run([str(inst_bin), "web", "start"], check=True, capture_output=True, timeout=20)
    pre_roll = running()
    pre_st = json.loads(status.read_text())
    assert pre_st.get("exe_ino") == first_ino, pre_st

    staged_bin = Path(bin_dir) / "backmux.next"
    shutil.copy2(binary, staged_bin)
    staged_bin.chmod(0o755)
    next_ino = staged_bin.stat().st_ino
    assert next_ino != first_ino
    os.replace(staged_bin, inst_bin)

    deadline = time.monotonic() + 10.0
    while time.monotonic() < deadline:
        cur = json.loads(status.read_text())
        if (cur.get("running")
                and cur.get("exe_ino") == next_ino
                and cur.get("execution") != pre_roll["execution"]):
            break
        select.select([], [], [], 0.05)
    else:
        raise AssertionError(f"auto-rollover did not switch to new inode {next_ino}: {status.read_text()}")
    post_roll = running()
    assert post_roll["id"] == first["id"] and post_roll["execution"] != pre_roll["execution"]

    # Also verify `install -m 0755` rollover (on macOS, BSD install unlinks and creates
    # at mode 0600 while copying before calling fchmod(0755), requiring child-vnode NOTE_ATTRIB).
    subprocess.run(["install", "-m", "0755", binary, str(inst_bin)], check=True, timeout=20)
    install_ino = inst_bin.stat().st_ino
    assert install_ino != next_ino
    deadline = time.monotonic() + 10.0
    while time.monotonic() < deadline:
        cur = json.loads(status.read_text())
        if (cur.get("running")
                and cur.get("exe_ino") == install_ino
                and cur.get("execution") != post_roll["execution"]):
            break
        select.select([], [], [], 0.05)
    else:
        raise AssertionError(f"install -m 0755 auto-rollover missed inode {install_ino}: {status.read_text()}")
    post_install_roll = running()
    assert post_install_roll["id"] == first["id"] and post_install_roll["execution"] != post_roll["execution"]

    subprocess.run([str(inst_bin), "web", "stop"], check=True, capture_output=True, timeout=20)
    assert observe()["state"] == "exited"
# Restore program path on the saved record to `binary` before final assertions.
command("web", "start")
command("web", "stop")

# A name match alone cannot claim a different service or relaunch its command.
command("rename", first["id"], "previous-web")
other_id = command("server", "-w", "--name", "backmux-web", "--", "/bin/cat").strip()
command("wait", other_id, "--exit", "--timeout", "5000")
before = observe()
assert "Another program" in command("web", "start", succeeds=False)
assert observe()["execution"] == before["execution"]

print("web_service: PASS (managed lifetime, stale identity, failed restart, migration, binary rollover)")
