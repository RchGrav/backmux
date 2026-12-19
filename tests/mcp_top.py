"""A worker thread can start a descendant outside the managed process group."""
import os
import sys

from mcp_driver import Client, cli

PROGRAM = """
import subprocess, sys, threading

def worker():
    with subprocess.Popen([sys.executable, "-c", "import sys; sys.stdin.read()"],
                          start_new_session=True, stdin=subprocess.PIPE) as child:
        print("CHILD", child.pid, flush=True)
        sys.stdin.readline()
        child.stdin.close()

thread = threading.Thread(target=worker)
thread.start()
thread.join()
"""


def check(client):
    launched = client.action("process.launch", name="tree", mode="pty",
                             argv=[sys.executable, "-c", PROGRAM])["data"]
    process = launched["process"]
    try:
        cli("wait", process, "--match", "CHILD ", "--timeout", "5000")
        child = int(cli("screenshot", process).split("CHILD ")[1].split()[0])
        native = cli("top", "tree", "-o", "pid=,ppid=")
        parents = dict(tuple(map(int, line.split())) for line in native.splitlines())
        assert parents.get(child) == launched["pid"], (child, parents)
        reply = client.action("process.top", target=process)
        data = reply["data"]
        assert data["execution"] == launched["execution"] and data["process"] == process, data
        assert data["cli_status"] == 0 and str(child) in data["stdout"], data
        assert isinstance(data["partial"], bool)
        rows = {row["pid"]: row for row in data["rows"]}
        assert parents == {pid: row["ppid"] for pid, row in rows.items()}, rows
        assert not rows[child]["in_group"] and rows[launched["pid"]]["in_group"], rows
        assert os.getpid() not in rows
        observed = client.linked_action("process.top", reply, "process.observe", "process")
        assert observed["data"]["execution"] == launched["execution"], observed
    finally:
        cli("send", process, "--enter")
        cli("wait", process, "--exit", "--timeout", "5000")
    failed = client.action("process.top", target=process, expect="error")["error"]
    assert failed["code"] == "not_running" and failed["cli_status"] == 1, failed
    missing = client.action("process.top", target="no-such-tree", expect="error")["error"]
    assert missing["code"] == "not_found", missing


host = Client("--control")
try:
    check(host)
finally:
    host.close()
