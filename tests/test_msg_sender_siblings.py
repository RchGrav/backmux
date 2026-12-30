"""A managed app server beneath pane A must verify socket clients for pane B."""

import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile


DAEMON = r'''
import json, os, socket, subprocess, sys
path = sys.argv[sys.argv.index("--listen") + 1].removeprefix("unix://")
binary, results = sys.argv[-2:]
with socket.socket(socket.AF_UNIX) as server:
    server.bind(path)
    server.listen(1)
    print("DAEMON READY", flush=True)
    client, _ = server.accept()
    with client, client.makefile("rb") as requests:
        for line in requests:
            request = json.loads(line)
            proc = subprocess.run([binary, *request["args"]], capture_output=True,
                                  text=True, timeout=12)
            response = {"rc": proc.returncode, "out": proc.stdout, "err": proc.stderr,
                        "inherited_id": os.environ.get("BACKMUX_ID"),
                        "daemon_argv": sys.orig_argv}
            with open(os.path.join(results, request["tag"] + ".json"), "w") as f:
                json.dump(response, f)
            client.sendall((request["tag"] + "\n").encode())
'''

PANE = r'''
import json, os, socket, subprocess, sys
role, binary, daemon, sock, results = sys.argv[1:]
identity = {key: os.environ.get(key) for key in
            ("BACKMUX_ID", "BACKMUX_NAME", "BACKMUX_PARENT", "BACKMUX_MCP_TERMINAL_PID")}
identity.update(pid=os.getpid(), ppid=os.getppid())
with open(os.path.join(results, role + "-identity.json"), "w") as f:
    json.dump(identity, f)
if role == "a":
    child = subprocess.Popen(["python3", daemon, "app-server", "--managed-daemon",
                              "--listen", "unix://" + sock, binary, results],
                             executable=sys.executable)
    try:
        for line in sys.stdin:
            request = json.loads(line)
            proc = subprocess.run([binary, *request["args"]], capture_output=True,
                                  text=True, timeout=12)
            with open(os.path.join(results, request["tag"] + ".json"), "w") as f:
                json.dump({"rc": proc.returncode, "out": proc.stdout, "err": proc.stderr}, f)
            print("DONE " + request["tag"], flush=True)
    finally:
        child.terminate()
        child.wait(timeout=5)
else:
    with socket.socket(socket.AF_UNIX) as client:
        client.connect(sock)
        with client.makefile("rb") as replies:
            print("CLIENT READY", flush=True)
            for line in sys.stdin:
                client.sendall(line.encode())
                reply = replies.readline()
                assert reply, "daemon closed its socket"
                print("DONE " + reply.decode().strip(), flush=True)
'''

RECEIVER = r'''
import sys
print("RECEIVER READY", flush=True)
for line in sys.stdin:
    print("GOT " + line.strip(), flush=True)
'''


def main():
    binary = Path(os.getenv("BACKMUX_TEST_BIN", "./backmux-test")).resolve()
    with tempfile.TemporaryDirectory(prefix="bm-siblings-", dir="/tmp") as tmp:
        home = Path(tmp)
        env = dict(HOME=tmp, BACKMUX_ACTOR_HOME=tmp, TERM="xterm-256color",
                   XDG_STATE_HOME=str(home / "state"), XDG_CONFIG_HOME=str(home / "config"),
                   BACKMUX_TEST_SYSTEM_STATE_DIR=str(home / "system"), PATH=os.environ["PATH"])
        if "BACKMUX_CONSOLE_TRANSPORT" in os.environ:
            env["BACKMUX_CONSOLE_TRANSPORT"] = os.environ["BACKMUX_CONSOLE_TRANSPORT"]
        daemon, pane, receiver = (home / name for name in ("codex", "pane.py", "receiver.py"))
        daemon.write_text(DAEMON)
        pane.write_text(PANE)
        receiver.write_text(RECEIVER)
        sock = str(home / "daemon.sock")
        targets = []

        def cli(*args, launch_env=None):
            proc = subprocess.run([str(binary), *args], cwd=home, env=launch_env or env,
                                  capture_output=True, text=True, timeout=15)
            assert proc.returncode == 0, (args, proc.stdout, proc.stderr)
            return proc.stdout.strip()

        def wait(target, marker):
            cli("wait", target, "--match", marker, "--timeout", "6000")

        def launch(name, script, args=(), launch_env=None, overrides=()):
            target = cli("detach", "--size", "360", "36", "--name", name, *overrides,
                         "--", sys.executable, str(script), *args, launch_env=launch_env)
            targets.append(target)
            return target

        def request(target, tag, args):
            cli("send", target, "--text", json.dumps({"tag": tag, "args": args}), "--enter")
            wait(target, "DONE " + tag)
            return json.loads((home / (tag + ".json")).read_text())

        def check_identity(role, target, name, parent):
            identity = json.loads((home / (role + "-identity.json")).read_text())
            assert identity["BACKMUX_ID"] == target, identity
            assert identity["BACKMUX_NAME"] == name, identity
            assert identity["BACKMUX_PARENT"] == parent, identity
            assert identity["BACKMUX_MCP_TERMINAL_PID"] is None, identity
            record = json.loads(cli("inspect", target))
            if isinstance(record, list):
                record = record[0]
            assert record["pid"] == identity["pid"], (record, identity)
            assert record["broker_pid"] == identity["ppid"], (record, identity)
            return record

        try:
            cli("config", "set", "wizard", "skipped")
            rcv = launch("sibling_receiver", receiver)
            wait(rcv, "RECEIVER READY")
            stale = dict(env, BACKMUX_ID="abcdefabcdef", BACKMUX_NAME="old_launcher",
                         BACKMUX_PARENT="old_parent", BACKMUX_MCP_TERMINAL_PID=str(os.getpid()))
            overrides = ("-e", "BACKMUX_ID=111111111111", "-e", "BACKMUX_NAME=wrong_name",
                         "-e", "BACKMUX_PARENT=wrong_parent", "-e", "BACKMUX_MCP_TERMINAL_PID=1")
            common = (str(binary), str(daemon), sock, tmp)
            a = launch("sibling_a", pane, ("a", *common), stale, overrides)
            wait(a, "DAEMON READY")
            a_record = check_identity("a", a, "sibling_a", "abcdefabcdef")
            b = launch("sibling_b", pane, ("b", *common), dict(stale, BACKMUX_ID=a), overrides)
            wait(b, "CLIENT READY")
            b_record = check_identity("b", b, "sibling_b", a)
            assert a_record["pid"] != b_record["pid"]
            assert a_record["broker_pid"] != b_record["broker_pid"]

            direct = request(a, "direct-rejected", ["msg", "--as", "sibling_b", rcv, "DIRECT_BAD"])
            assert direct["rc"] != 0 and "this command runs in sibling_a" in direct["err"], direct

            explicit = request(b, "sibling-explicit", ["msg", "--as", "sibling_b", rcv, "EXPLICIT_OK"])
            assert explicit["inherited_id"] == a, explicit
            assert explicit["rc"] == 0, ("managed daemon must use verified socket client B", explicit)
            header = ('[msg from sibling_b to sibling_receiver; reply: backmux msg '
                      '--as sibling_receiver sibling_b "..."] ')
            wait(rcv, header + "EXPLICIT_OK")

            automatic = request(b, "sibling-automatic", ["msg", rcv, "AUTOMATIC_OK"])
            assert automatic["inherited_id"] == a, automatic
            assert automatic["rc"] == 0, automatic
            wait(rcv, header + "AUTOMATIC_OK")
            screen = cli("screenshot", rcv)
            assert "[msg from sibling_b to sibling_receiver;" in screen, screen
            assert "[msg from sibling_a to sibling_receiver;" not in screen, screen

            refused = request(b, "unrelated-rejected", ["msg", "--as", "sibling_receiver", rcv, "UNRELATED_BAD"])
            assert refused["rc"] != 0 and "is not a pane this command runs for" in refused["err"], refused
            screen = cli("screenshot", rcv)
            assert "UNRELATED_BAD" not in screen and "DIRECT_BAD" not in screen, screen
        finally:
            for target in reversed(targets):
                subprocess.run([str(binary), "end", target], cwd=home, env=env,
                               capture_output=True, timeout=12)
                subprocess.run([str(binary), "wait", target, "--exit", "--timeout", "4000"],
                               cwd=home, env=env, capture_output=True, timeout=8)
    print("Managed daemon sibling sender attribution passed")


if __name__ == "__main__":
    main()
