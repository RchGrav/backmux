"""Exercise the MCP registry through three ACP sessions and a real stdio upstream."""
import json
import os
from pathlib import Path
import subprocess
import sys
import signal
import tempfile


def serve():
    name = sys.argv[2]
    with (Path.home() / (name + ".started")).open("a") as log:
        print("start", file=log)
    for line in sys.stdin:
        req = json.loads(line)
        if "id" not in req:
            continue
        result = {
            "initialize": dict(protocolVersion="2024-11-05", capabilities={"tools": {}},
                               instructions=name + " instructions", serverInfo={"name": name, "version": "1"}),
            "tools/list": dict(tools=[dict(name="ping", description="Test server",
                                           inputSchema=dict(type="object", properties={}))]),
            "tools/call": dict(content=[dict(type="text", text=name + "-pong")])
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
    def register(name):
        run("mcp", "add", name, "--desc", name + " purpose", "--tag", "hidden-tag", "--",
            sys.executable, str(Path(__file__).resolve()), "serve", name)

    for name in ("shared", "fast", "off"):
        register(name)
    run("mcp", "mode", "fast", "direct")
    run("mcp", "mode", "off", "disabled")
    register("off")
    assert json.loads(run("mcp", "ls"))["servers"]["off"]["mode"] == "disabled"

    def rpc(method, **params):
        req = dict(jsonrpc="2.0", id=1, method=method, params=params)
        proc.stdin.write(json.dumps(req) + "\n")
        proc.stdin.flush()
        return json.loads(proc.stdout.readline())

    def connect(*options):
        return subprocess.Popen([binary, "mcp", *options], cwd=home, env=env, text=True,
                                stdin=subprocess.PIPE, stdout=subprocess.PIPE)

    with connect("--broker") as proc:
        assert "shared" not in str(rpc("initialize"))
        assert "shared" not in str(rpc("tools/list"))
        index = rpc("tools/call", name="backmux_catalog", arguments={})["result"]["content"][0]["text"]
        assert "shared — shared purpose" in index
        for hidden in ["off purpose", "fast purpose", "hidden-tag", "instructions", "test_agent_mcp.py"]:
            assert hidden not in index
        for name in ("off", "fast"):
            assert "error" in rpc("tools/call", name="backmux_describe", arguments=dict(target=name))
            assert "error" in rpc("tools/call", name="backmux_call", arguments=dict(target=name+"/ping"))
        assert not list(home.glob("*.started"))
        details = rpc("tools/call", name="backmux_describe", arguments=dict(target="shared"))
        assert "shared instructions" in str(details) and "ping" in str(details)
        result = rpc("tools/call", name="backmux_call", arguments=dict(target="shared/ping"))
        assert "shared-pong" in str(result)
        assert (home / "shared.started").read_text().splitlines() == ["start"]
    with connect("--expose", "fast") as proc:
        assert "fast instructions" in rpc("initialize")["result"]["instructions"]
        assert "fast__ping" in str(rpc("tools/list"))
        assert "fast-pong" in str(rpc("tools/call", name="fast__ping"))
    with connect("--expose", "off") as proc:
        assert "error" in rpc("initialize")
    assert not (home / "off.started").exists()
    run("detach", "--name", "pane", "--size", "140", "40", "-e", "PATH=" + env["PATH"],
        "--", str(binary), "interface", "-n", "cline")
    try:
        expect("idle · no agent")
        send("/mcp")
        expect("shared purpose")
        assert "hidden-tag" not in run("screenshot", "pane")
        send("/mcp mode fast brokered")
        expect("fast is brokered")
        send("/mcp mode fast direct")
        expect("fast is direct")
        request = dict(jsonrpc="2.0", id=1, method="tools/call", params=dict(
            name="backmux_call", arguments=dict(target="shared/ping", arguments={})))
        for name, flags, banner, done in [
            ("cline", "", "idle · controller", "MCP_CALL_DONE"),
            ("claude", " --as-claude", "Agent via Claude Code · Connected", "CLAUDE_CALL_DONE"),
            ("codex", " --as-codex", "Agent via Codex · Connected", "CODEX_CALL_DONE"),
        ]:
            send(f'/agent {name} -- python3 "{agent}" --test-modes{flags}')
            expect(banner)
            assert "already in use" not in run("screenshot", "pane")
            send(f"mcp-call {name} " + json.dumps(request))
            expect(done)
            assert "shared-pong" in (home / name).read_text()
        assert config.read_text() == original
    finally:
        run("purge", "all")


if __name__ == "__main__":
    if sys.argv[1:2] == ["serve"]:
        serve()
    elif os.geteuid() == 0:
        print("SKIP: the isolated MCP interface test requires a user store")
    else:
        signal.alarm(70)
        with tempfile.TemporaryDirectory() as root:
            exercise(Path(root).resolve())
        print("PASS: shared MCP registration and distinct ACP session identities")
