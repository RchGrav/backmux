#!/usr/bin/env python3
"""Exercise /agent through a real terminal and broker with isolated ACP adapters."""
import json
import os
from pathlib import Path
import subprocess
import tempfile
import time

BM = Path(os.environ.get("BACKMUX_TEST_BIN", Path(__file__).resolve().parents[1] / "backmux-test")).resolve()
# Build test values in memory. Even the test sender takes input on stdin.
FIRST = b"sk-or-v1-" + b"fixture-only-first-12345"
SECOND = b"sk-or-v1-" + b"fixture-only-next-67890"
VENICE = b"VCE_" + b"fixture-other-24680"
VALUES = [FIRST, SECOND, VENICE]

ADAPTER = r'''#!/usr/bin/env python3
import json, os, sys
from pathlib import Path
name = Path(sys.argv[0]).parent.parent.name
assert len(sys.argv) == 1
env = os.environ
key = env.get("CLINE_API_KEY") if name=="cline" else env.get("OPENROUTER_API_KEY")
assert not env.get("VENICE_API_KEY")
if name=="cline":
    assert not env.get("OPENROUTER_API_KEY")
    if key:
        assert env.get("CLINE_PROVIDER")=="openrouter"
elif name=="opencode":
    assert not env.get("CLINE_PROVIDER") and not env.get("CLINE_API_KEY")
else:
    assert not key
expected = "sk-or-v1-" + "fixture-only-next-67890"
model = "openrouter/test"
def options(current):
    return [{"id":"model","category":"model","name":"Model","type":"select",
             "currentValue": current,"options":[{"value":model, "name":"Selected fixture"}]}]
for line in sys.stdin:
    r=json.loads(line)
    if "id" not in r:
        continue
    m=r["method"]
    p=r["params"]
    result={}
    error=None
    if m=="initialize":
        result={"protocolVersion":1,"agentCapabilities":{"providers":{}} if name in ("dynamic","broken") else {}}
    elif m=="providers/list":
        assert name in ("dynamic","broken")
        result={"providers":[{"providerId":"main","required":True,"supported":["openai"],"current":{"baseUrl":"http://invalid"}}]}
        if name=="broken":
            error={"code":-32601,"message":"unsupported"}
    elif m=="providers/set":
        assert name=="dynamic"
        assert p["baseUrl"]=="https://openrouter.ai/api/v1" and p["apiType"]=="openai" and p["providerId"]=="main"
        assert p["headers"]["Authorization"]=="Bearer "+expected
        key=expected
    elif m=="session/new":
        if not key:
            error={"code":-32000,"message":"Authentication required"}
        else:
            assert key==expected or (name=="cline" and key.endswith("12345"))
            # Exercise stderr and event-log masking, including a response field.
            print(key,file=sys.stderr,flush=True)
            result={"sessionId":"fixture","_meta":{"sample":key}}
            if name=="opencode":
                result["configOptions"]=options("different/model")
            if name=="cline":
                result["configOptions"]=options(model)+[{"id":"provider","type":"select","name":"Provider","currentValue":"openrouter","options":[]}]
    elif m=="session/set_config_option":
        assert name=="opencode" and p["configId"]=="model" and p["value"]==model
        result={"configOptions":options(model)}
    else:
        raise SystemExit(4)
    with open(Path.home()/"calls","a") as f:
        print(name,m,"configured" if key else "empty",file=f)
        if name=="cline" and m=="session/new" and key and key.endswith("12345"):
            print("legacy credential",file=f)
    reply={"error":error} if error else {"result":result}
    print(json.dumps(dict(jsonrpc="2.0",id=r["id"],**reply)),flush=True)
'''

def safe(data):
    if any(value in data for value in VALUES):
        raise AssertionError("plaintext credential in Backmux output or storage")
    return data.decode(errors="replace")

def run(home):
    registry = home / "registry.json"
    state = home / ".local/state"
    env = dict(HOME=str(home), XDG_STATE_HOME=str(state), XDG_CONFIG_HOME=str(home/".config"),
               PATH=os.environ["PATH"], BACKMUX_ACP_REGISTRY_FILE=str(registry), TERM="xterm-256color")
    def bm(*args, data=None, check=True):
        p = subprocess.run([BM,*args], cwd=home, env=env, input=data, capture_output=True,timeout=35)
        output = safe(p.stdout+p.stderr)
        if check and p.returncode:
            raise AssertionError(f"{args[0]} failed ({p.returncode}) {output[:200]}")
        return output
    def expect(label):
        try:
            bm("wait", pane, "--match", label, "--timeout", "12000")
        except AssertionError:
            raise AssertionError(f"Expected {label}\n"+bm("screenshot",pane,"--ruler")) from None
        return bm("screenshot",pane,"--ruler")
    def send(*args,data=None):
        bm("send",pane,*args,data=data)

    bm("config","set","wizard","done")
    cache=state/"backmux/inference/provider-info.json"
    cache.parent.mkdir(exist_ok=True,parents=True)
    cache.write_text(json.dumps(dict(fetched=int(time.time()),entries={})))
    bm("secret","set","venice",data=VENICE)
    try:
        for i,name in enumerate(["cline","opencode","dynamic","broken","unknown","cline"]):
            pane=f"test{i}"
            install=home/".cache/backmux/agents"/name/"1.0.0"
            install.mkdir(parents=True, exist_ok=True)
            exe=install/"adapter"
            manifest={
                "cline":'# {id:"openrouter",name:"OpenRouter",family:"openai-compatible",modelsProviderId:"openrouter",defaultModelId:"test",apiKeyEnv:["OPENROUTER_API_KEY"]}',
                "opencode":'# {id:"openrouter",env:["OPENROUTER_API_KEY"],npm:"@sdk",name:"OpenRouter",models:{sample:{}}} {id:"venice",env:["VENICE_API_KEY"],npm:"@sdk",name:"Venice",models:{sample:{}}}',
            }
            exe.write_text(ADAPTER+"\n"+manifest.get(name,"")+"\n")
            exe.chmod(0o700)
            (install/".approved").write_text(json.dumps(dict(argv=[str(exe)],env={},host="fixture.invalid")))
            registry.write_text(json.dumps({"agents":[dict(id=name,name=name,version="1.0.0")]}))
            info=json.loads(bm("bmux","bmux.agents.inspect",json.dumps({"id":name})))
            mapping={r["id"]:r for r in info["provider_fallbacks"]}
            if name in ("opencode","cline"):
                assert mapping["openrouter"]["variable"]==("CLINE_API_KEY" if name=="cline" else "OPENROUTER_API_KEY")
                assert ("venice" in mapping)==(name=="opencode")
            else:
                assert not mapping
            bm("detach","--name",pane,"--size","112","32","-e","PATH="+env["PATH"],
               "-e","BACKMUX_ACP_REGISTRY_FILE="+str(registry),"--",str(BM),"interface")
            expect("idle · no agent")
            if i==0:
                send("/agent cline","--enter")
                expect("Find a provider and add an API key")
                send("--enter")
                expect("Type a name or key variable")
                send("openrouter")
                screen=expect("OpenRouter · Add key")
                assert "Venice · Add key" not in screen
                send("--enter")
                form=expect("Save and check")
                assert "Type or paste your key here" in form
                assert "CLINE_PROVIDER=openrouter" in form
                assert mapping["openrouter"]["description"] in form
                send("--paste","-",data=FIRST)
                assert "*12345" not in expect("********")
                send("--enter")
                expect("OpenRouter · Ready")
                send("k")
                expect("Review replacement")
                send("--stdin","--enter",data=SECOND)
                expect("Replace shared key")
                send("y")
                assert "*67890" in expect("OpenRouter · Ready")
                send("i")
                audit=expect("Vault keys")
                assert "*67890" in audit and "*24680" in audit and "*12345" not in audit
                send("-k","Escape")
                expect("OpenRouter · Ready")
            else:
                if i==5:
                    bm("secret","set","openrouter",data=FIRST)
                send("/agent list","--enter")
                expect("Sign-in")
                send("p")
                if name in ("broken","unknown"):
                    screen=expect("no usable provider" if name=="broken" else "r Check account")
                    assert "OpenRouter · Saved" not in screen
                    send("i")
                    assert "No direct binding" in expect("Vault keys")
                    continue
                screen=expect("▸ OpenRouter · Saved")
                assert "*67890" in screen, (name,screen)
                if i==5:
                    assert "*12345" in screen
                    if "*12345" not in next(s for s in screen.splitlines() if "▸ " in s):
                        send("-k","Down")
                send("T" if name=="opencode" else "t")
                expect("OpenRouter · Ready")
            send("--enter")
            screen=expect("· ACP connected")
            if name=="opencode":
                assert "Selected fixture" in screen, screen
            safe(bm("list").encode())
        calls=(home/"calls").read_text()
        assert "cline session/new empty" in calls
        assert calls.count("legacy credential")>=3
        for name in ["cline","opencode","dynamic"]:
            assert calls.count(name+" session/new configured")>=2
        assert calls.count("dynamic providers/set configured")==2
        assert calls.count("opencode session/set_config_option configured")==2
        assert "unknown providers/list" not in calls
        assert "broken providers/set" not in calls
        for path in state.rglob("*"):
            if path.is_file() and not path.is_symlink():
                safe(path.read_bytes())
        print("PASS /agent add, replace, reuse, ACP discovery, model selection, unsupported adapters, masking")
    finally:
        bm("purge","all",check=False)

if __name__=="__main__":
    with tempfile.TemporaryDirectory(prefix="backmux-providers-") as tmp:
        run(Path(tmp))
