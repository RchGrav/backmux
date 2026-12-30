"""A managed app server beneath pane A must verify socket clients for pane B."""

import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import re
import socket


DAEMON = r'''
import json, os, selectors, socket, subprocess, sys
path = sys.argv[sys.argv.index("--listen") + 1].removeprefix("unix://")
binary, results = sys.argv[-2:]
with socket.socket(socket.AF_UNIX) as server, selectors.DefaultSelector() as events:
    server.bind(path)
    server.listen(4)
    events.register(server, selectors.EVENT_READ)
    print("DAEMON READY", flush=True)
    while True:
        for key, _ in events.select():
            if key.fileobj is server:
                client, _ = server.accept()
                events.register(client, selectors.EVENT_READ, bytearray())
                client.sendall(b"CONNECTED\n")
                continue
            client, pending = key.fileobj, key.data
            data = client.recv(65536)
            if not data:
                events.unregister(client)
                client.close()
                continue
            pending.extend(data)
            while b"\n" in pending:
                line, _, rest = pending.partition(b"\n")
                pending[:] = rest
                request = json.loads(line)
                if "probe_pid" in request:
                    try:
                        os.listdir("/proc/%d/fd" % request["probe_pid"])
                        response = {"denied": False}
                    except PermissionError:
                        response = {"denied": True}
                else:
                    child_env = os.environ.copy()
                    for name in request.get("remove_env", []):
                        child_env.pop(name, None)
                    child_env.update(request.get("env", {}))
                    proc = subprocess.run([binary, *request["args"]], env=child_env,
                                          capture_output=True, text=True, timeout=12)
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
            assert replies.readline() == b"CONNECTED\n"
            print("CLIENT READY", flush=True)
            for line in sys.stdin:
                request = json.loads(line)
                if "dumpable" in request:
                    import ctypes
                    libc = ctypes.CDLL(None, use_errno=True)
                    assert libc.prctl(4, int(request["dumpable"]), 0, 0, 0) == 0, ctypes.get_errno()
                    with open(os.path.join(results, request["tag"] + ".json"), "w") as f:
                        json.dump({"rc": 0}, f)
                    print("DONE " + request["tag"], flush=True)
                    continue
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

        def wait(target, marker, launch_env=None):
            cli("wait", target, "--match", marker, "--timeout", "6000", launch_env=launch_env)

        def launch(name, script, args=(), launch_env=None, overrides=()):
            target = cli("detach", "--size", "360", "36", "--name", name, *overrides,
                         "--", sys.executable, str(script), *args, launch_env=launch_env)
            targets.append((target, launch_env or env))
            return target

        def request(target, tag, args=(), **options):
            cli("send", target, "--text", json.dumps({"tag": tag, "args": args, **options}), "--enter")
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

            # A readable socket can belong to a process outside this store's panes.
            # Its endpoint must remain unresolved, rather than silently disappearing.
            failures = []
            with socket.socket(socket.AF_UNIX) as outside:
                outside.settimeout(15)
                outside.connect(sock)
                with outside.makefile("rb") as replies:
                    assert replies.readline() == b"CONNECTED\n"
                    tag = "outside-automatic"
                    outside.sendall((json.dumps({"tag": tag, "args": ["msg", rcv, "OUTSIDE_BAD"]}) + "\n").encode())
                    assert replies.readline() == (tag + "\n").encode()
                    result = json.loads((home / (tag + ".json")).read_text())
                    if result["rc"] == 0:
                        failures.append(("unresolved outside client was attributed to B", result))
                    verified = request(b, "outside-explicit-b", ["msg", "--as", "sibling_b", rcv, "VERIFIED_OUTSIDE_OK"])
                    assert verified["rc"] == 0, verified
                    wait(rcv, header + "VERIFIED_OUTSIDE_OK")
                    screen = cli("screenshot", rcv)
                    if "OUTSIDE_BAD" in screen:
                        failures.append("outside client's refused message reached receiver")

            if sys.platform.startswith("linux"):
                c = launch("sibling_c", pane, ("c", *common), dict(stale, BACKMUX_ID=a), overrides)
                wait(c, "CLIENT READY")
                c_record = check_identity("c", c, "sibling_c", a)
                request(c, "hide-c-fds", dumpable=False)
                probe = request(b, "probe-c-fds", probe_pid=c_record["pid"])
                try:
                    if probe["denied"]:
                        hidden = request(c, "hidden-automatic", ["msg", rcv, "HIDDEN_BAD"])
                        if hidden["rc"] == 0:
                            failures.append(("unreadable C client was attributed to B", hidden))
                        verified = request(b, "hidden-explicit-b", ["msg", "--as", "sibling_b", rcv, "VERIFIED_HIDDEN_OK"])
                        assert verified["rc"] == 0, verified
                        wait(rcv, header + "VERIFIED_HIDDEN_OK")
                        unverified = request(c, "hidden-explicit-c", ["msg", "--as", "sibling_c", rcv, "UNVERIFIED_C_BAD"])
                        assert unverified["rc"] != 0 and "is not a pane this command runs for" in unverified["err"], unverified
                        hidden_screen = cli("screenshot", rcv)
                        if "HIDDEN_BAD" in hidden_screen or "UNVERIFIED_C_BAD" in hidden_screen:
                            failures.append("hidden client's refused message reached receiver")
                    else:
                        print("SKIP hidden-fd case: daemon can read PR_SET_DUMPABLE=0 process (privileged caller)")
                finally:
                    request(c, "restore-c-fds", dumpable=True)

            # Recognition of an ancestor's harness must not invent a pane claim
            # in a different store: an outside command still gets an operator inbox.
            other_home = home / "other-store"
            other_home.mkdir()
            other_env = dict(env, HOME=str(other_home), BACKMUX_ACTOR_HOME=str(other_home),
                             XDG_STATE_HOME=str(other_home / "state"),
                             XDG_CONFIG_HOME=str(other_home / "config"),
                             BACKMUX_TEST_SYSTEM_STATE_DIR=str(other_home / "system"))
            cli("config", "set", "wizard", "skipped", launch_env=other_env)
            operator_receiver = launch("operator_receiver", receiver, launch_env=other_env)
            wait(operator_receiver, "RECEIVER READY", other_env)
            operator = request(b, "outside-store-operator", ["msg", operator_receiver, "OPERATOR_OK"],
                               env={key: value for key, value in other_env.items() if env.get(key) != value},
                               remove_env=["BACKMUX_ID", "BACKMUX_NAME", "BACKMUX_PARENT",
                                                          "BACKMUX_STORE", "BACKMUX_MCP_TERMINAL_PID"])
            if operator["rc"] != 0:
                failures.append(("unclaimed command in another store lost operator delivery", operator))
            else:
                match = re.search(r"backmux: sender ([a-z0-9_-]+) is outside any managed process", operator["err"])
                assert match, operator
                wait(operator_receiver, "[msg from " + match[1] + " to operator_receiver;", other_env)
                wait(operator_receiver, "OPERATOR_OK", other_env)
            assert not failures, failures
        finally:
            for target, target_env in reversed(targets):
                subprocess.run([str(binary), "end", target], cwd=home, env=target_env,
                               capture_output=True, timeout=12)
                subprocess.run([str(binary), "wait", target, "--exit", "--timeout", "4000"],
                               cwd=home, env=target_env, capture_output=True, timeout=8)
    print("Managed daemon sibling sender attribution passed")


if __name__ == "__main__":
    main()
