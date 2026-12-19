#!/usr/bin/env python3
"""Drive a rejected first turn through terminal login and a fresh broker."""
import json
import os
from pathlib import Path
import subprocess
import tempfile
import time

BM = Path(os.environ.get("BACKMUX_TEST_BIN", "./backmux-test")).resolve()

# Simulate a stale auth/status result. Like claude-agent-acp 0.115.1, advertise
# subscription login only to a client offering terminal authentication.
AGENT = r'''#!/usr/bin/env python3
import json, sys
from pathlib import Path
home = Path.home()
marker = home/"approved"
if sys.argv[1:]:
    assert sys.argv[1:] == ["--cli", "auth", "login", "--claudeai"]
    assert sys.stdin.isatty() and sys.stdout.isatty()
    assert input("Authorize test login? ") == "yes"
    marker.touch()
    sys.exit()
signed_in = marker.exists()
version = int((home/"protocol").read_text())
sid = "renewed" if signed_in else "stale"

def update(kind, **fields):
    params = dict(sessionId=sid, update=dict(sessionUpdate=kind, **fields))
    print(json.dumps(dict(jsonrpc="2.0",method="session/update",params=params)),flush=True)

for line in sys.stdin:
    req = json.loads(line)
    if "id" not in req:
        continue
    m, p = req["method"], req["params"]
    reply = {"jsonrpc":"2.0", "id":req["id"]}
    if m == "initialize":
        caps = p.get("capabilities", p.get("clientCapabilities", {}))
        methods = []
        if "terminal" in caps.get("auth", {}):
            methods.append(dict(type="terminal", id="claude-ai-login", name="Claude Subscription",
                                args=["--cli","auth","login","--claudeai"]))
        if version == 2:
            for method in methods:
                method["methodId"] = method.pop("id")
            reply["result"] = dict(protocolVersion=2,capabilities=dict(session={},auth=dict(status={})),authMethods=methods)
        else:
            reply["result"] = dict(protocolVersion=1,agentCapabilities={"auth":{"status":True}},authMethods=methods)
    elif m == "auth/status":
        reply["result"] = {"authenticated":True}
    elif m == "session/new":
        if version == 2:
            update("state_update", state="idle")
        reply["result"] = {"sessionId":sid}
    elif m == "session/prompt":
        if version == 2:
            print(json.dumps(dict(reply,result=dict(messageId="user-1"))),flush=True)
            update("state_update",state="running")
        if signed_in:
            assert p["sessionId"] == "renewed"
            assert p["prompt"][-1]["text"] == "retry"
            update("agent_message_chunk",messageId="answer",content=dict(type="text",text="New session answered"))
            if version == 2:
                update("state_update",state="idle",stopReason="end_turn")
                continue
            reply["result"] = dict(stopReason="end_turn")
        else:
            if version == 2:
                error = dict(code=-32000,message="Authentication required: Failed to authenticate: this login reached its time limit and cannot be renewed.")
                update("state_update",state="idle",stopReason="error",error=error)
                continue
            reply["error"] = dict(code=-32603,message="Login expired and could not be renewed. Run /login.")
    else:
        reply["error"] = dict(code=-32601,message="Unsupported")
    print(json.dumps(reply),flush=True)
'''


def run(home, version):
    (home/"protocol").write_text(str(version))
    registry = home/"registry.json"
    registry.write_text(json.dumps({"agents":[dict(id="claude-acp",name="Claude Code",version="1.0.0")]}))
    install = home/".cache/backmux/agents/claude-acp/1.0.0"
    install.mkdir(parents=True)
    exe = install/"adapter"
    exe.write_text(AGENT)
    exe.chmod(0o700)
    (install/".approved").write_text(json.dumps(dict(argv=[str(exe)],env={},host="fixture.invalid")))
    state = home/".local/state"
    env = dict(HOME=str(home), XDG_STATE_HOME=str(state), XDG_CONFIG_HOME=str(home/".config"),
               PATH="/usr/bin:/bin", BACKMUX_ACP_REGISTRY_FILE=str(registry), TERM="xterm-256color")

    def bm(*args):
        return subprocess.check_output([BM,*args], cwd=home, env=env, timeout=25, text=True)

    def expect(text):
        try:
            bm("wait","pane","--match",text,"--timeout","10000")
        except subprocess.CalledProcessError:
            raise AssertionError(text+" missing\n"+bm("screenshot","pane","--ruler")) from None

    def send(*args):
        bm("send","pane",*args)

    bm("config","set","wizard","done")
    cache = state/"backmux/inference/provider-info.json"
    cache.parent.mkdir(exist_ok=True,parents=True)
    cache.write_text(json.dumps(dict(fetched=int(time.time()),entries={})))
    try:
        bm("detach","--name","pane","--size","80","24","-e","PATH="+env["PATH"],
           "-e","BACKMUX_ACP_REGISTRY_FILE="+str(registry),"--",str(BM),"interface")
        expect("idle · no agent")
        send("/agent claude-acp","--enter")
        expect("sign-in unverified")
        send("first","--enter")
        expect("Sign in · Claude Subscription")
        expect("agent rejected the prompt")
        send("--enter")
        expect("y Run sign-in")
        send("-k","Esc")
        expect("Sign in · Claude Subscription")
        assert not (home/"approved").exists()
        send("--enter")
        expect("y Run sign-in")
        send("y")
        expect("Authorize test login?")
        send("yes","--enter")
        expect("idle · controller")
        assert (home/"approved").exists()
        send("retry","--enter")
        expect("New session answered")
    finally:
        for record in json.loads(bm("list","--json")):
            subprocess.run([BM,"end",record["id"]], cwd=home, env=env, timeout=15)
        bm("purge","all")


for protocol in (1, 2):
    with tempfile.TemporaryDirectory() as root:
        run(Path(root), protocol)
    print(f"ACP v{protocol}: expired login, cancel, terminal authorization, reconnect and retry passed")
