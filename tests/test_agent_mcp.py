"""Exercise the MCP registry through two ACP sessions and a real stdio upstream."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile


def serve():
    for line in sys.stdin:
        req = json.loads(line)
        if "id" not in req:
            continue
        result = {
            "initialize": dict(protocolVersion="2024-11-05", capabilities={"tools": {}},
                               serverInfo={"name": "shared", "version": "1"}),
            "tools/list": dict(tools=[dict(name="ping", description="Test server",
                                           inputSchema=dict(type="object", properties={}))]),
            "tools/call": dict(content=[dict(type="text", text="shared-pong")])
        }[req["method"]]
        print(json.dumps(dict(jsonrpc="2.0", id=req["id"], result=result)), flush=True)


def exercise(home):
    binary = Path(os.getenv("BACKMUX_TEST_BIN", "./backmux")).resolve()
    agent = Path(__file__).resolve().with_name("fake_acp_agent.py")
    config = home / ".codex/config.toml"
    config.parent.mkdir()
    original = '[mcp_servers.backmux]\ncommand = "/bin/backmux"\nargs = ["mcp"]\n'
    config.write_text(original)
    env = dict(HOME=str(home), PATH=os.environ["PATH"], TERM="xterm-256color",
               XDG_CONFIG_HOME=str(home / ".config"), XDG_STATE_HOME=str(home / ".local/state"))

    def run(*args):
        return subprocess.run([binary, *args], cwd=home, env=env, capture_output=True,
                              text=True, timeout=25, check=True).stdout

    def expect(text):
        run("wait", "pane", "--match", text, "--timeout", "13000")

    def send(text):
        run("send", "pane", text, "--enter")

    run("config", "set", "wizard", "done")
    run("mcp", "add", "shared", "--", sys.executable, str(Path(__file__).resolve()), "serve")
    run("detach", "--name", "pane", "--size", "140", "40", "-e", "PATH=" + env["PATH"],
        "--", str(binary), "interface", "-n", "cline")
    try:
        expect("idle · no agent")
        request = dict(jsonrpc="2.0", id=1, method="tools/call", params=dict(
            name="backmux_call", arguments=dict(target="shared/ping", arguments={})))
        for name, flags, banner, done in [
            ("cline", "", "idle · controller", "MCP_CALL_DONE"),
            ("codex", " --as-codex", "Codex · ACP connected", "CODEX_CALL_DONE"),
        ]:
            send(f'/agent {name} -- python3 "{agent}"{flags}')
            expect(banner)
            assert "already in use" not in run("peek", "pane")
            send(f"mcp-call {name} " + json.dumps(request))
            expect(done)
            assert "shared-pong" in (home / name).read_text()
        assert config.read_text() == original
    finally:
        run("purge", "all")


if __name__ == "__main__":
    if sys.argv[1:] == ["serve"]:
        serve()
    elif os.geteuid() == 0:
        print("SKIP: the isolated MCP interface test requires a user store")
    else:
        with tempfile.TemporaryDirectory() as root:
            exercise(Path(root).resolve())
        print("PASS: shared MCP registration and distinct ACP session identities")
