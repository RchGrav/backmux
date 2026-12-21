"""Disconnect both remote relays during one ACP turn in a disposable project.

By default use the same local transport as test_remote.sh. For real SSH, set
BACKMUX_TEST_LOOPBACK_SSH to a JSON argv for ssh to this account on localhost.
The fixture deliberately shares files and pipes between the two sides.
"""
import json
import os
from pathlib import Path
import select
import signal
import subprocess
import sys
import tempfile
import time


def worker(directory, binary, asked, update):
    """Called by the fixture harness inside the remote holder."""
    root = Path(directory)
    with (root / "turns").open("a") as f:
        print(os.getpid(), file=f)
    if asked == "disconnect-test":
        update("before ")
        with (root / "events").open("w") as f:
            print("working", file=f)
        with (root / "resume").open() as f:
            assert f.readline() == "go\n"
        update("during ")
        args = {"id": 1, "action": "comment", "note": "single remote mutation"}
        subprocess.run([binary, "api", "todo.update", json.dumps(args)],
                       stdout=subprocess.DEVNULL, timeout=30, check=True)
        return "after"
    assert "continuation turn #2" in asked, asked
    with (root / "events").open("w") as f:
        print("continued", file=f)
    with (root / "resume").open() as f:
        f.readline()
    return "done"


def exercise(root):
    project_setup()
    node = root / "node"
    node.mkdir()
    (node / "backmux").symlink_to(binary)
    ssh = json.loads(os.environ.get("BACKMUX_TEST_LOOPBACK_SSH", "[]"))
    # exec preserves the client PID. Kill the actual connections, leaving
    # the local relays, remote holders and harness intact.
    transport = root / "transport"
    transport.write_text(f"""#!{sys.executable}
import os, shlex, sys
from pathlib import Path
root = Path({str(root)!r})
os.environ['PATH'] = str({str(node)!r}) + ':' + os.environ.get('PATH', '')
if 'backmux-shim' in sys.argv[-1] and 'for h in ' in sys.argv[-1]:
    with (root / 'clients').open('a') as f:
        print(os.getpid(), file=f)
    if (root / 'offline').exists():
        with (root / 'events').open('w') as f:
            print('unreachable', file=f)
        sys.exit(255)
cmd = {ssh!r}
args = sys.argv[1:]
if cmd:
    args = cmd + [shlex.join(args)]
os.execvp(args[0], args)
""")
    transport.chmod(0o700)
    cli("remote", "add", "node", "--", str(transport), "env", f"HOME={node}",
        f"BACKMUX_ACTOR_HOME={node}",
        f"XDG_STATE_HOME={node}/state", f"XDG_CONFIG_HOME={node}/config",
        "PYTHONDONTWRITEBYTECODE=1", "sh", "-c")
    Path("WORKFLOW.md").write_text("""---
tracker: {kind: backmux}
worker: {ssh_hosts: [node]}
workspace: {root: ~/work}
agent: {max_turns: 2, max_retry_backoff_ms: 100}
acp: {turn_timeout_ms: 400, stall_timeout_ms: 250, read_timeout_ms: 15000}
---
disconnect-test""")
    ticket("Survive loss of both links")
    for name in ("events", "resume"):
        os.mkfifo(root / name)
    with os.fdopen(os.open(root / "events", os.O_RDWR), "rb", buffering=0) as events, \
         os.fdopen(os.open(root / "resume", os.O_RDWR), "wb", buffering=0) as resume:
        def event():
            assert select.select([events], [], [], 25)[0], api("todo.runs")
            return events.readline().decode().strip()

        args = {"command": fake + ["--test-link", str(root), str(binary)]}
        proc = subprocess.Popen([binary, "api", "todo.run", json.dumps(args)],
                                stdout=subprocess.PIPE, text=True)
        try:
            assert event() == "working"
            # A remote harness can also be quiet on a healthy connection.
            assert not select.select([events], [], [], 0.65)[0]
            before, = api("todo.runs")["runs"]
            assert before["status"] == "running"
            clients = root / "clients"
            # Initial shim discovery may also have run this command.
            pids = [int(x) for x in clients.read_text().splitlines()]
            live = []
            for pid in pids:
                try:
                    os.kill(pid, 0)
                except ProcessLookupError:
                    continue
                live.append(pid)
            assert len(live) == 2, live
            (root / "offline").touch()
            start = time.monotonic()
            for pid in live:
                os.kill(pid, signal.SIGKILL)
            resume.write(b"go\n")
            assert event() == "unreachable"
            assert event() == "unreachable"
            assert time.monotonic() - start > 0.4
            current = api("todo.status")
            assert not current["retrying"] and len(current["running"]) == 1, current
            assert current["running"][0]["run"] == before["run"]
            (root / "offline").unlink()
            assert event() == "continued"
            after, = api("todo.runs")["runs"]
            for key in ("run", "execution", "session", "worker_host"):
                assert after[key] and after[key] == before[key], key
            assert after["steps"][0]["output"] == "before during after", after["steps"]
            turns = (root / "turns").read_text().splitlines()
            assert len(turns) == 2 and turns[0] == turns[1], turns
            assert len(api("todo.show", id=1)["comments"]) == 1
            api("todo.stop")
            result = json.loads(proc.communicate(timeout=15)[0])["data"]
            assert result["attempts"] == result["stopped"] == 1, result
            print("SSH" if ssh else "Local transport", "lost both links and resumed",
                  before["session"], "on PID", turns[0], "with one dispatch and one tracker mutation")
        finally:
            (root / "offline").unlink(missing_ok=True)
            if proc.poll() is None:
                proc.kill()
                proc.wait()


if __name__ == "__main__":
    from todo import api, binary, cli, fake, project_setup, ticket
    with tempfile.TemporaryDirectory(prefix="todo-link-", dir="/tmp") as raw_home:
        home = str(Path(raw_home).resolve())
        os.environ.update(HOME=home, BACKMUX_ACTOR_HOME=home, XDG_STATE_HOME=home + "/.local/state",
                          XDG_CONFIG_HOME=home + "/.config", TMPDIR=home, BACKMUX_TEST_HELP_READER="person")
        os.chdir(home)
        exercise(Path(home))
