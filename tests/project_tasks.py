"""Task identity belongs to a managed execution or an outside caller."""
import json
import os
from pathlib import Path
from mcp_driver import Client, binary, cli
from script_host import local


def identity(client):
    outside = client.action("access.self")["data"]
    actor = outside["participant"]
    assert actor["kind"] == "connection", outside
    assert client.action("script.run", source="access.self()")["data"]["value"] == outside
    account = local("access.self")
    assert account["participant"]["kind"] == "account", account
    assert outside["project"] == account["project"] == local("project.current")
    gate = Path.cwd() / "ready"
    result = Path.cwd() / "result"
    os.mkfifo(gate)
    target = cli("server", "-w", "--name", "inside", "--", "sh", "-c",
                 'read x < "$1"; BACKMUX_ID=111111111111 "$2" bmux access.self > "$3"',
                 "sh", str(gate), binary, str(result))
    observed = local("process.observe", target=target)
    forged = Client("--session", target)
    try:
        other = forged.action("access.self")["data"]["participant"]
        assert other["kind"] == "connection" and other["id"] != actor["id"], other
    finally:
        forged.close()
        gate.write_text("ready\n")
    assert cli("wait", target, "--timeout", "5s") == "0"
    managed = json.loads(result.read_text())["data"]["participant"]
    assert managed["kind"] == "process" and managed["process"] == target, managed
    assert managed["execution"] == observed["execution"], managed


project = Path.home() / "tasks"
project.mkdir()
os.chdir(project)
host = Client("--broker")
try:
    identity(host)
finally:
    host.close()
print("project task checks passed")
