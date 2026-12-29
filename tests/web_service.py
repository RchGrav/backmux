"""Run against the isolated store from test_web_panel.sh after panel stop."""
import json
import os
from pathlib import Path
import select
import socket
import subprocess
import sys
from urllib.request import ProxyHandler, build_opener

binary = sys.argv[1]
status = Path(os.environ["XDG_STATE_HOME"]) / "backmux/web/status.json"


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

# A name match alone cannot claim a different service or relaunch its command.
command("rename", first["id"], "previous-web")
other_id = command("server", "-w", "--name", "backmux-web", "--", "/bin/cat").strip()
command("wait", other_id, "--exit", "--timeout", "5000")
before = observe()
assert "Another program" in command("web", "start", succeeds=False)
assert observe()["execution"] == before["execution"]
