"""Open a remote Claude session in Backmux and replay a real SSH outage."""

import argparse
from contextlib import contextmanager
from datetime import datetime, timezone
import gzip
import hashlib
import json
import os
from pathlib import Path
import re
import secrets
import select
import shlex
import shutil
import signal
import subprocess
import sys
import time


BOAT = ["boat", "--no-update"]
REMOTE = 'export PATH="$HOME/.cache/backmux/demo/bin:$HOME/.local/bin:$PATH"; '
ADAPTER = '"$HOME/.cache/backmux/agents/claude/acp-run"'
AUTH = """claude auth status --json | python3 -c 'import json,sys; print(json.load(sys.stdin)["loggedIn"])'"""


def output(*args, **options):
    return subprocess.check_output(args, **options).decode().strip()


def run(*args, **options):
    subprocess.run(args, check=True, **options)


def stamp(ms):
    return datetime.fromtimestamp(ms / 1000, timezone.utc).strftime("%H:%M:%S.%f")[:-3]


def create():
    name = "backmux-demo-" + secrets.token_hex(3)
    print("Creating a small Boat sandbox for one hour.")
    events = output(*BOAT, "--json", "new", "--type", "small", "--ttl", "3600",
                    "--no-env", "--no-snapshots", "--no-monitoring", "--name", name)
    for line in events.splitlines():
        event = json.loads(line)
        if event.get("id"):
            return event["id"]
    raise RuntimeError(f"Boat did not return an ID. Check boat list for {name}.")


def register(vm):
    transport = [*BOAT, "ssh", vm, "--"]
    name = "boat-" + vm[3:]
    # Reuse only a registration with this exact command.
    for row in output("backmux", "remote", "ls").splitlines()[1:]:
        fields = re.split(r"  +", row.strip(), maxsplit=2)
        if len(fields) == 3 and fields[2].split() == transport:
            return fields[0]
        if fields and fields[0] == name:
            raise RuntimeError(f"The remote name {name} is already in use.")
    run("backmux", "remote", "add", name, "--", *transport)
    return name


def ssh(vm, command, **options):
    return output(*BOAT, "ssh", vm, "--", REMOTE + command, **options)


def install(vm, host):
    binary = Path(shutil.which("backmux")).read_bytes()
    digest = hashlib.sha256(binary).hexdigest()
    print("Checking Backmux and the Claude ACP adapter on Boat.")
    upload = """
set -eu
umask 077
mkdir -p "$HOME/.cache/backmux/demo/bin" "$HOME/boat-demo"
cd "$HOME/.cache/backmux/demo/bin"
file=$(mktemp ./upload.XXXXXX)
trap 'rm -f "$file"' EXIT
gzip -d > "$file"
echo 'DIGEST  '"$file" | sha256sum -c - >/dev/null
chmod 700 "$file"
"$file" --version
mv -f "$file" backmux
"""
    installed = ssh(vm, 'mkdir -p "$HOME/boat-demo" && '
                    'sha256sum "$HOME/.cache/backmux/demo/bin/backmux" 2>/dev/null || :')
    if not installed.startswith(digest + " "):
        ssh(vm, upload.replace("DIGEST", digest), input=gzip.compress(binary, 1))
    version = ssh(vm, '"$HOME/.cache/backmux/demo/bin/backmux" --version')
    if version != output("backmux", "--version"):
        raise RuntimeError("The remote executable reported a different version.")
    print("Remote Backmux", version)
    run("backmux", "remote", "agent-install", host, "claude")
    if ssh(vm, AUTH) != "True":
        print("Approve sign-in in Backmux with Ctrl-Space a, then finish in your browser.")
        run("backmux", "remote", "agent-auth", host, "claude",
            env=dict(os.environ, BACKMUX_MCP_AUTH="1"))
        if ssh(vm, AUTH) != "True":
            raise RuntimeError("Claude did not confirm sign-in on Boat.")


def launch(host, name):
    # The holder records the remote interface, including frames produced offline.
    script = REMOTE + f"""
set -e
cd "$HOME/boat-demo"
broker=$(backmux acp --serve --name {name} --agent claude -- {ADAPTER})
trap 'exit 129' HUP TERM INT
trap 'backmux end "$broker" >/dev/null 2>&1 || true' EXIT
backmux interface --resume "$broker"
"""
    target = output("backmux", "detach", "--host", host, "--name", name,
                    "--size", "110", "32", "--", "sh", "-c", script)
    if not re.fullmatch("[a-f0-9]{12}", target):
        raise RuntimeError(f"Check backmux list for {name}. No process ID returned.")
    print(f"Starting {name} ({target}).")
    return target


# Collect only process identities and the reply times from the remote session.
SNAPSHOT = r"""
import json, socket, subprocess, sys

def backmux(*args):
    return json.loads(subprocess.check_output(["backmux", *args]))

name, cursor, marker = sys.argv[1:]
broker = backmux("inspect", name)[0]
if broker["state"] != "running":
    sys.exit("The remote broker stopped.")
tree = {}
for row in subprocess.check_output(["ps", "-eo", "pid=,ppid=,comm="], text=True).splitlines():
    pid, parent, command = row.split(None, 2)
    tree.setdefault(int(parent), []).append((int(pid), command))
agents = []
pending = [broker["pid"]]
while pending:
    for pid, command in tree.get(pending.pop(), []):
        if command == "claude":
            ticks = open(f"/proc/{pid}/stat").read().rsplit(")", 1)[1].split()[19]
            agents.append([pid, ticks])
        pending.append(pid)
if len(agents) != 1:
    sys.exit("Expected one Claude process under this broker.")
query = dict(broker=broker["id"], limit=500)
if cursor:
    query["cursor"] = cursor
reply = ""
matched = None
while True:
    page = backmux("api", "sessions.events", json.dumps(query))
    data = page["data"]
    for e in data["events"]:
        update = e["msg"].get("params", {}).get("update", {})
        if update.get("sessionUpdate") == "agent_message_chunk":
            reply += update.get("content", {}).get("text", "")
            if marker and marker in reply and matched is None:
                matched = e["ts_ms"]
    if not data["has_more"]:
        break
    query["cursor"] = page["next"]
print(json.dumps(dict(host=socket.gethostname(), agent=agents[0], broker=broker["pid"],
                      reference=data["reference"], cursor=page["cursor"], matched=matched)))
"""


def snapshot(vm, name, cursor="", marker=""):
    command = shlex.join(["python3", "-c", SNAPSHOT, name, cursor, marker])
    status = json.loads(ssh(vm, command, timeout=30))
    print(f'{status["host"]} · Claude PID {status["agent"][0]} · broker PID {status["broker"]}')
    print("ACP session", status["reference"]["sessionId"])
    return status


def inspect(target):
    return json.loads(output("backmux", "inspect", target))[0]


def process_args(pid):
    return Path(f"/proc/{pid}/cmdline").read_bytes().decode().split("\0")


def child(pid):
    children = Path(f"/proc/{pid}/task/{pid}/children").read_text().split()
    if len(children) != 1:
        raise RuntimeError("Cannot identify a single transport process.")
    return int(children[0])


@contextmanager
def connection(target, host, vm):
    # A relay replacement can split the recording. Suspend retries on this
    # relay only, then close its SSH child. pidfds prevent PID reuse races.
    record = inspect(target)
    relay = record["pid"]
    if record["host"] != host or record["state"] != "running":
        raise RuntimeError("The remote terminal is no longer running.")
    relay_fd = os.pidfd_open(relay)
    try:
        boat = child(relay)
        transport = child(boat)
        ssh_fd = os.pidfd_open(transport)
        try:
            if (process_args(relay)[1:4] != ["remote", "relay", host]
                    or Path(process_args(boat)[0]).name != "boat"
                    or process_args(boat)[1:5] != ["--no-update", "ssh", vm, "--"]
                    or Path(process_args(transport)[0]).name != "ssh"
                    or child(relay) != boat or child(boat) != transport
                    or inspect(target)["pid"] != relay):
                raise RuntimeError("The demo SSH connection changed. No signal sent.")
            yield relay_fd, ssh_fd
        finally:
            os.close(ssh_fd)
    finally:
        os.close(relay_fd)


@contextmanager
def pause_relay(relay_fd, ssh_fd):
    # Restore the relay on Ctrl-C, a closed terminal or normal termination.
    def interrupt(*_):
        raise KeyboardInterrupt

    previous = {sig: signal.signal(sig, interrupt) for sig in (signal.SIGHUP, signal.SIGTERM)}
    try:
        signal.pidfd_send_signal(relay_fd, signal.SIGSTOP)
        signal.pidfd_send_signal(ssh_fd, signal.SIGTERM)
        if not select.select([ssh_fd], [], [], 5)[0]:
            raise RuntimeError("SSH did not exit.")
        yield
    finally:
        try:
            signal.pidfd_send_signal(relay_fd, signal.SIGCONT)
        finally:
            for sig, handler in previous.items():
                signal.signal(sig, handler)


def api(method, **query):
    return json.loads(output("backmux", "api", method, json.dumps(query)))["data"]


def check_recording(target, marker, start, end):
    record = inspect(target)
    runs = json.loads(output("backmux", "manager", "runs", "--json", target))
    if len(runs) != 1 or any(record[k] for k in ("log_incomplete", "lines_incomplete", "screens_incomplete")):
        raise RuntimeError("Backmux reports a recording gap or more than one run.")
    hits = api("history.search", session="terminal:" + target, source="recording", query=marker)
    for hit in hits["matches"]:
        if hit.get("process") != target or hit.get("kind") != "screen":
            continue
        frame = api("recording.reconstruct", occurrence=hit["occurrence"])
        if any(marker in line for line in frame["lines"]):
            at = int(frame["at_ns"]) // 1_000_000
            print(f"Local replay shows {marker} at {stamp(at)} UTC. One run, no reported gaps.")
            if not start <= at < end:
                print("The frame timestamp falls outside the disconnected interval.")
            return
    raise RuntimeError("Could not reconstruct the reply from this terminal recording.")


class BoatDemo:
    def __init__(self, vm):
        self.vm = vm
        self.host = register(vm)
        self.name = "claude-" + secrets.token_hex(3)
        self.target = None

    def deploy(self):
        install(self.vm, self.host)

    def open_agent(self):
        self.target = launch(self.host, self.name)
        run("backmux", "wait", self.target, "--match", "idle · controller", "--timeout", "60s")
        output("backmux", "open", self.target)
        print("\033[2J\033[HBoat demo ·", self.vm, "·", self.name)
        self.before = snapshot(self.vm, self.name)

    def send_test_prompt(self):
        screen = output("backmux", "screenshot", self.target, "--text")
        if "idle · controller" not in screen or not re.search(r"^> *\n─+", screen, re.M):
            raise RuntimeError("Claude needs an idle, empty prompt. Your input was left intact.")
        number = str(secrets.randbelow(900000) + 100000)
        self.marker = "BOAT" + number
        prompt = ("Without tools, write four short lines about the seasons. "
                  f"Finish with BOAT followed immediately by the digits {number}, no spaces.")
        seq = output("backmux", "send", self.target, prompt, "--enter", "--seq")
        run("backmux", "wait", self.target, "--match", number, "--since", seq, "--timeout", "10s")

    @contextmanager
    def disconnected(self):
        with connection(self.target, self.host, self.vm) as (relay, transport):
            with pause_relay(relay, transport):
                self.start = time.time_ns() // 1_000_000
                print(f"SSH disconnected at {stamp(self.start)} UTC. The local pane is frozen.")
                yield
                self.end = time.time_ns() // 1_000_000
        print(f"Resuming the relay at {stamp(self.end)} UTC.")

    def verify(self):
        target, marker = self.target, self.marker
        before, start, end = self.before, self.start, self.end
        run("backmux", "wait", target, "--match", marker, "--timeout", "45s")
        after = snapshot(self.vm, self.name, before["cursor"], marker)
        for key in ("host", "agent", "broker", "reference"):
            if before[key] != after[key]:
                raise RuntimeError(f"The remote {key} changed during the demo.")
        print(f"The Claude process and ACP session stayed the same. The pane shows {marker}.")
        matched = after["matched"]
        if matched and start <= matched < end:
            print(f"ACP recorded {marker} at {stamp(matched)} UTC during the gap.")
        else:
            print("The ACP timestamp does not confirm a reply during the gap.")
        try:
            check_recording(target, marker, start, end)
        except (RuntimeError, subprocess.CalledProcessError) as error:
            print(f"Recording unverified. {error}")

    def play(self):
        run("backmux", "manager", "play", self.target)


def choose_sandbox():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("sandbox", nargs="?", help="existing bx_ ID (default creates a one-hour sandbox)")
    args = parser.parse_args()
    if not sys.stdin.isatty():
        parser.error("Run this script in an interactive terminal.")
    if not hasattr(os, "pidfd_open") or not hasattr(signal, "pidfd_send_signal") or os.uname().machine != "x86_64":
        parser.error("Use x86-64 Linux with Python 3.9 or newer and pidfd support.")
    if not shutil.which("boat") or not shutil.which("backmux"):
        parser.error("Install Boat and Backmux first.")
    if not os.environ.get("BACKMUX_ID"):
        os.execvp("backmux", ["backmux", "shell", sys.executable, *sys.argv])
    vm = args.sandbox or create()
    if not re.fullmatch(r"bx_[a-zA-Z0-9_-]+", vm):
        parser.error("Expected a Boat sandbox ID beginning with bx_.")
    print(f"Boat sandbox {vm}. Reuse it with python3 {sys.argv[0]} {vm}.")
    info = json.loads(output(*BOAT, "--json", "info", vm))["sandbox"]
    print("Boat cleanup time", info.get("archiveAfter") or "not scheduled")
    return vm


@contextmanager
def boat_demo():
    try:
        demo = BoatDemo(choose_sandbox())
        try:
            yield demo
        finally:
            if demo.target:
                print(f"Replay with backmux manager play {demo.target}.")
                print(f"End this demo with backmux end {demo.target}.")
                print(f"The Boat sandbox {demo.vm} has a separate lifetime.")
    except (EOFError, KeyboardInterrupt):
        sys.exit("\nDemo interrupted.")
    except subprocess.CalledProcessError as error:
        sys.exit(f"{error.cmd[0]} exited with status {error.returncode}.")
    except (RuntimeError, OSError, subprocess.TimeoutExpired, ValueError, KeyError) as error:
        sys.exit(str(error))
