#!/usr/bin/env python3
"""Record local Backmux actions, a scripted ACP exchange, and a loopback peer."""
from contextlib import contextmanager
import json
import os
import re
from pathlib import Path
import shutil
import signal
import subprocess
import sys
import tempfile
import time

SCRIPT = Path(__file__).resolve()
ESC = "\033["
RESET = f"{ESC}0m"
BOLD = f"{ESC}1m"
DIM = f"{ESC}2m"
CYAN = f"{ESC}38;5;51m"
MINT = f"{ESC}38;5;48m"
GOLD = f"{ESC}38;5;221m"
SLATE = f"{ESC}38;5;245m"


def show(text="", seconds=0):
    print(text, flush=True)
    # These pauses set the reading time in the recording. Operations wait on events.
    if seconds:
        time.sleep(seconds)


def banner(title, subtitle, width=114):
    show(f"{ESC}2J{ESC}H{BOLD}{CYAN}━━ {title} {'━' * (width - len(title) - 4)}{RESET}")
    show(f"{DIM}{subtitle}{RESET}\n", 0.35)


def heading(label):
    show(f"{BOLD}{GOLD}▸ {label}{RESET}", 0.25)


def result(name, value):
    show(f"  {MINT}{name}{RESET}   {value}")


def screen(text):
    for line in text.splitlines():
        if line.strip():
            show(f"  {SLATE}│{RESET} {line}")


def environment(home, binary):
    env = {
        "HOME": str(home), "PATH": f"{binary.parent}:/usr/bin:/bin",
        "LANG": "C.UTF-8", "TERM": "xterm-256color",
        "XDG_CONFIG_HOME": str(home / ".config"),
        "XDG_STATE_HOME": str(home / ".local/state"),
        "XDG_RUNTIME_DIR": str(home / "run"),
        "XDG_CACHE_HOME": str(home / ".cache"),
        "XDG_DATA_HOME": str(home / ".local/share"),
    }
    for key, value in env.items():
        if key.startswith("XDG_"):
            Path(value).mkdir(mode=0o700, parents=True)
    return env


def cli(bm, *args):
    proc = subprocess.run([bm, *args], capture_output=True, text=True, timeout=10)
    if proc.returncode:
        raise RuntimeError(f"backmux {args[0]} failed ({proc.returncode}): {proc.stderr or proc.stdout}")
    return proc.stdout.strip()


def send(stream, **fields):
    print(json.dumps({"jsonrpc": "2.0", **fields}), file=stream, flush=True)


def deadline(signum, frame):
    raise TimeoutError("The local protocol connection timed out.")


@contextmanager
def connection(*command):
    """Keep stdin open until the last response, including any preceding notifications."""
    with subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True) as proc:
        previous = signal.signal(signal.SIGALRM, deadline)
        signal.alarm(12)
        try:
            yield proc
            proc.stdin.close()
            if proc.wait():
                raise RuntimeError(f"backmux {command[1]} exited with status {proc.returncode}")
        except BaseException:
            proc.kill()
            raise
        finally:
            signal.alarm(0)
            signal.signal(signal.SIGALRM, previous)


def request(proc, seq, method, params, updates=None):
    send(proc.stdin, id=seq, method=method, params=params)
    for line in proc.stdout:
        msg = json.loads(line)
        if msg.get("jsonrpc") != "2.0":
            raise RuntimeError(f"{method} returned an invalid message")
        if "id" not in msg and "method" in msg:
            if updates is not None and msg["method"] == "session/update":
                updates.append(msg["params"])
            continue
        if msg.get("id") != seq or "error" in msg or "result" not in msg:
            raise RuntimeError(f"{method} failed: {msg}")
        return msg["result"]
    raise RuntimeError(f"backmux closed the connection before replying to {method}")


@contextmanager
def mcp_session(bm):
    with connection(bm, "mcp", "--control") as proc:
        request(proc, 1, "initialize", {
            "protocolVersion": "2025-06-18", "capabilities": {},
            "clientInfo": {"name": "presentation", "version": "1"},
        })
        send(proc.stdin, method="notifications/initialized")
        seq = 1

        def action(name, /, **arguments):
            nonlocal seq
            seq += 1
            reply = request(proc, seq, "tools/call", {
                "name": "backmux_call", "arguments": {"action": name, "arguments": arguments},
            })
            body = reply.get("structuredContent")
            if reply.get("isError") or not body or body.get("status") != "ok":
                raise RuntimeError(f"{name} failed: {body or reply.get('content')}")
            return body["data"]

        yield action


def acp_fixture():
    """Answer one multiplication task over the Agent Client Protocol (ACP)."""
    for line in sys.stdin:
        msg = json.loads(line)
        method = msg["method"]
        if method == "initialize":
            data = {"protocolVersion": 1, "agentCapabilities": {},
                    "agentInfo": {"name": "scripted ACP fixture", "version": "1"}}
        elif method == "session/new":
            data = {"sessionId": "arithmetic"}
        elif method == "session/prompt":
            params = msg["params"]
            # Project instructions may arrive alongside the arithmetic block.
            (task,) = (
                block["text"] for block in params["prompt"]
                if block.get("type") == "text" and re.fullmatch(r"\d+ × \d+", block["text"])
            )
            left, op, right = task.split()
            if params["sessionId"] != "arithmetic" or op != "×":
                raise ValueError("Expected a multiplication task in the arithmetic session.")
            answer = f"{task} = {int(left) * int(right)}"
            send(sys.stdout, method="session/update", params={
                "sessionId": "arithmetic", "update": {
                    "sessionUpdate": "agent_message_chunk",
                    "content": {"type": "text", "text": answer},
                },
            })
            data = {"stopReason": "end_turn"}
        else:
            send(sys.stdout, id=msg["id"], error={"code": -32601, "message": "Unknown method"})
            continue
        send(sys.stdout, id=msg["id"], result=data)


def exchange(bm):
    with connection(bm, "acp", "--", sys.executable, "-I", SCRIPT, "--fixture") as proc:
        init = request(proc, 1, "initialize", {"protocolVersion": 1, "clientCapabilities": {}})
        result("initialize", init["agentInfo"]["name"])
        session = request(proc, 2, "session/new", {"cwd": os.getcwd(), "mcpServers": []})
        task = "6 × 7"
        result("session/prompt", task)
        updates = []
        end = request(proc, 3, "session/prompt", {
            "sessionId": session["sessionId"], "prompt": [{"type": "text", "text": task}],
        }, updates)
        answer = "".join(p["update"]["content"]["text"] for p in updates
                         if p["sessionId"] == session["sessionId"]
                         and p["update"]["sessionUpdate"] == "agent_message_chunk")
        if answer != "6 × 7 = 42" or end["stopReason"] != "end_turn":
            raise RuntimeError(f"Unexpected ACP reply: {answer!r}, {end}")
        result("session/update", answer)
        return answer


def run_scene3_agents(bm):
    banner("SCENE 3 · AGENT COMMUNICATION",
           "A scripted Agent Client Protocol (ACP) fixture calculates a product locally. No model runs.")
    heading("1. Check permissions with the Model Context Protocol (MCP)")
    with mcp_session(bm) as action:
        access = action("access.self")
        policies = action("policy.list")["policies"]
        result("access.self", f"control={access['control']}   transport={access['console']['transport']}")
        result("policy.list", ", ".join(p["name"] for p in policies))
    show("", 0.9)

    heading("2. Send a multiplication task through backmux acp")
    answer = exchange(bm)
    show("", 1.0)

    heading("3. Send a Backmux message to a terminal running a shell script")
    worker = r"""stty -echo
echo Ready
IFS= read -r line
printf 'Received %s\n' "${line##*] }"
exec cat"""
    target = cli(bm, "detach", "--name", "worker", "--", "sh", "-c", worker)
    try:
        cli(bm, "wait", target, "--match", "Ready", "--timeout", "5000")
        cli(bm, "msg", "worker", answer)
        result("backmux msg worker", answer)
        cli(bm, "wait", target, "--match", "Received " + answer, "--timeout", "5000")
        screen(cli(bm, "screenshot", target))
    finally:
        cli(bm, "end", target)
    show("", 2.0)


def run_scene4_scripting(bm):
    banner("SCENE 4 · TERMINAL AUTOMATION",
           "Python uses the Model Context Protocol (MCP) to control a second Python interpreter.")
    with mcp_session(bm) as action:
        heading("1. Start an interactive Python terminal")
        launch = action("process.launch", name="calc_repl", mode="pty", argv=[sys.executable, "-q", "-i"])
        target = launch["process"]
        try:
            result("process.launch", f"mode={launch['mode']}   process={target}")
            action("wait", target=target, when={"match": ">>>", "timeout_ms": 5000})
            show("", 0.8)

            heading("2. Enter an expression and wait for its result")
            step = action("step", target=target,
                          events=[{"text": "sum(x * x for x in range(1, 11))"}, {"key": "Enter"}],
                          when={"match": "385", "timeout_ms": 5000}, observe={"format": "text"})
            if step["condition"] != "match" or not any(row.rstrip() == "385" for row in step["text"].splitlines()):
                raise RuntimeError("The interpreter did not display 385.")
            result("step", f"delivery={step['delivery']}   condition={step['condition']}")
            screen(step["text"])
            show("", 1.0)

            heading("3. Check the process, read its log and end the execution")
            observed = action("process.observe", target=target)
            logs = action("logs.read", target=target)
            if observed["state"] != "running" or not any(row.rstrip() == "385" for row in logs["stdout"].splitlines()):
                raise RuntimeError("The running process or its logged result could not be verified.")
            result("process.observe", f"state={observed['state']}   pid={observed['pid']}")
            result("logs.read", f"stdout_bytes={logs['stdout_bytes']}")
        finally:
            ended = action("process.end", target=target)
        if ended["execution"] != launch["execution"]:
            raise RuntimeError("The execution identifiers differ.")
        result("process.end", f"process={ended['process']}")
    show("", 2.0)


def run_scene5_remote(bm):
    banner("SCENE 5 · REMOTE COMMANDS OVER LOCAL LOOPBACK",
           "The client and peer use separate home directories on one computer.", width=78)
    heading("1. Register a local shell as the transport for lab")
    peer = Path.cwd() / "peer"
    env = environment(peer, bm)
    cli(bm, "remote", "add", "lab", "--", "env", "-i",
        *(f"{key}={value}" for key, value in env.items()), "/bin/sh", "-c")
    try:
        result("backmux remote add lab", "Separate home and state directories")
        show("", 0.8)

        heading("2. Check the peer and list registered machines")
        result("backmux remote check lab", cli(bm, "remote", "check", "lab"))
        machines = cli(bm, "remote", "ls").splitlines()
        names = [row.split()[0] for row in machines[1:] if row.strip()]
        if "lab" not in names:
            raise RuntimeError("The remote list does not contain lab.")
        result("backmux remote ls", ", ".join(names))
        show("", 0.8)

        heading("3. Start a terminal on lab and read its output")
        job = 'printf "REMOTE-OK  sum=%s  home=%s\\n" "$((19 + 23))" "$HOME"; exec cat'
        target = cli(bm, "detach", "--host", "lab", "--name", "peer_job", "--", "sh", "-c", job)
        try:
            result("backmux detach --host lab", f"process={target}")
            cli(bm, "wait", target, "--match", "REMOTE-OK", "--timeout", "5000")
            output = cli(bm, "screenshot", target)
            if f"REMOTE-OK  sum=42  home={peer}" not in output:
                raise RuntimeError(f"Unexpected peer output: {output}")
            screen(output.split("  home=", 1)[0])
            result("Peer home", "Verified that the job used the separate directory.")
        except Exception:
            print(cli(bm, "logs", target), file=sys.stderr)
            raise
        finally:
            cli(bm, "end", target)
    finally:
        cli(bm, "remote", "rm", "lab")
    show("", 2.0)


if __name__ == "__main__":
    scenes = {"scene3": run_scene3_agents, "scene4": run_scene4_scripting, "scene5": run_scene5_remote}
    if sys.argv[1:] == ["--fixture"]:
        acp_fixture()
    elif len(sys.argv) == 2 and sys.argv[1] in scenes:
        binary = shutil.which(os.environ.get("BACKMUX_BIN", "backmux"))
        if not binary:
            sys.exit("Cannot find the Backmux executable.")
        bm = Path(binary).absolute()
        with tempfile.TemporaryDirectory(prefix="bmx-", dir="/tmp") as directory:
            root = Path(directory)
            os.chdir(root)
            os.environ.clear()
            os.environ.update(environment(root / "home", bm))
            scenes[sys.argv[1]](bm)
    else:
        sys.exit(f"Usage: {sys.argv[0]} scene3|scene4|scene5")
