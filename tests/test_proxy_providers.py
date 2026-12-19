#!/usr/bin/env python3
"""Drive a catalog route and a loopback upstream through the installed interface."""
from http.server import BaseHTTPRequestHandler, HTTPServer
import json
import os
from pathlib import Path
import subprocess
import tempfile
import threading
import time

BM = Path(os.environ.get("BACKMUX_TEST_BIN", Path(__file__).resolve().parents[1] / "backmux-test")).resolve()
VALUE = b"isolated-fixture-" + os.urandom(16).hex().encode()

# A real ACP subprocess uses the OpenCode adapter's local address and session token.
# The broker resolves the provider key separately and rewrites the placeholder model.
ADAPTER = r'''#!/usr/bin/env python3
import sys, json, os, urllib.request
assert len(sys.argv)==1
assert "EXAMPLE_API_KEY" not in os.environ
config=json.loads(os.environ["OPENCODE_CONFIG_CONTENT"])
assert config["enabled_providers"]==["backmux"]
options=config["provider"]["backmux"]["options"]
assert options["baseURL"].startswith("http://127.0.0.1:")
for line in sys.stdin:
    rpc=json.loads(line)
    if "id" not in rpc:continue
    if rpc["method"]=="initialize":
        result={"protocolVersion":1,"agentCapabilities":{}}
    elif rpc["method"]=="session/new":
        data=json.dumps({"model":"bmux","messages":[{"role":"user","content":"hello"}],"stream":False}).encode()
        request=urllib.request.Request(options["baseURL"]+"/chat/completions",data,headers={
            "Content-Type":"application/json","Authorization":"Bearer "+options["apiKey"]})
        with urllib.request.urlopen(request,timeout=6) as response:
            reply=json.load(response)
        assert reply["choices"][0]["message"]["content"]
        result={"sessionId":"proxy-fixture"}
    else:
        raise SystemExit(5)
    print(json.dumps({"jsonrpc":"2.0","id":rpc["id"],"result":result}),flush=True)
'''

class Upstream(BaseHTTPRequestHandler):
    def log_message(self,*args):
        pass
    def answer(self,body):
        if self.headers.get("Authorization","").encode()!=b"Bearer "+VALUE:
            self.send_error(401)
            return
        self.server.calls.append(self.path)
        raw=json.dumps(body).encode()
        self.send_response(200)
        self.send_header("Content-Type","application/json")
        self.send_header("Content-Length",str(len(raw)))
        self.end_headers()
        self.wfile.write(raw)
    def do_GET(self):
        self.answer({"data":[{"id":"example-chat","tools":True}]})
    def do_POST(self):
        body=json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        if body.get("model")!="example-chat" or body["messages"][-1]["content"]!="hello":
            self.send_error(400)
            return
        self.answer({"model":"example-chat","choices":[{"index":0,"message":{"role":"assistant","content":"OK"},"finish_reason":"stop"}],
                     "usage":{"prompt_tokens":1,"completion_tokens":1}})

def run(home, server):
    state=home/".local/state"
    registry=home/"registry.json"
    env=dict(HOME=str(home), XDG_STATE_HOME=str(state), XDG_CONFIG_HOME=str(home/".config"),
             PATH=os.environ["PATH"], BACKMUX_ACP_REGISTRY_FILE=str(registry), TERM="xterm-256color")
    def bm(*args,data=None,check=True):
        p=subprocess.run([BM,*args],cwd=home,env=env,input=data,capture_output=True,timeout=30)
        output=p.stdout+p.stderr
        assert VALUE not in output, "provider key in process output"
        if check and p.returncode:
            raise AssertionError(f"{args[0]} failed ({p.returncode})")
        return output.decode(errors="replace")
    def expect(label):
        try:
            bm("wait",pane,"--match",label,"--timeout","10000")
        except AssertionError:
            raise AssertionError(f"Expected {label}\n"+bm("screenshot",pane,"--ruler")) from None
        return bm("screenshot",pane,"--ruler")
    def send(*args,data=None):
        bm("send",pane,*args,data=data)

    registry.write_text(json.dumps({"agents":[dict(id="opencode",name="OpenCode",version="1.0.0")]}))
    install=home/".cache/backmux/agents/opencode/1.0.0"
    install.mkdir(parents=True)
    exe=install/"adapter"
    exe.write_text(ADAPTER)
    exe.chmod(0o700)
    (install/".approved").write_text(json.dumps(dict(argv=[str(exe)],env={},host="fixture.invalid")))
    bm("config","set","wizard","done")
    cache=state/"backmux/inference/models-dev.json"
    cache.parent.mkdir(exist_ok=True,parents=True)
    model=dict(provider="compatible",provider_id="example",id="example-chat",name="Chat",tools=True)
    ep=dict(name="Example",base="https://api.example.org/v1",variable="EXAMPLE_API_KEY",models=[model])
    cache.write_text(json.dumps(dict(fetched=int(time.time()),listed=4,entries=dict(example=ep))))
    links={"example/EXAMPLE_API_KEY":dict(website="https://platform.example.org",description="Example public note",docs=None,home=None)}
    cache.with_name("provider-info.json").write_text(json.dumps(dict(fetched=int(time.time()),entries=links)))
    try:
        for pane in ["catalog","loopback"]:
            if pane=="loopback":
                # Override the public example URL explicitly. Only the loopback
                # test server may receive the dummy credential.
                local=dict(id="example",name="Example",base=f"http://127.0.0.1:{server.server_port}/v1",
                           credential="EXAMPLE_API_KEY")
                bm("bmux","bmux.providers.configure",json.dumps({"endpoint":local}))
            bm("detach","--name",pane,"--size","108","32","-e","PATH="+env["PATH"],
               "-e","BACKMUX_TEST_OPENED="+str(home/"opened"),"-e","BACKMUX_ACP_REGISTRY_FILE="+str(registry),"--",str(BM),"interface")
            expect("idle · no agent")
            send("/agent list","--enter")
            expect("Sign-in")
            send("g")
            expect("a Add endpoint")
            send("/example")
            expect("Proxy · Example")
            send("-k","Down","-k","Home")
            if pane=="catalog":
                screen=expect("EXAMPLE_API_KEY")
                assert "4 listed" in screen and "Missing key" in screen
                expect("Example public note")
                expect("w Site example.org")
                if BM.name=="backmux-test":
                    send("w")
                    expect("Opened https://example.org")
                    assert (home/"opened").read_text().strip()=="https://example.org"
                send("k")
                expect("Enter Save key")
                send("--paste","-","--enter",data=VALUE)
                expect("Key saved in the vault")
            expect("Proxy · Example · Saved")
            send("--enter")
            expect("example-chat")
            send("--enter")
            expect("Enter Connect")
            send("--enter")
            expect("y Confirm")
            if pane=="catalog":
                expect("Send EXAMPLE_API_KEY to https://api.example.org/v1")
                send("-k","Escape")
                send("o")
            else:
                send("y")
            expect("idle · controller")
            bm("list")
        assert server.calls==["/v1/models","/v1/chat/completions"],"missing authenticated model or chat request"
        for path in state.rglob("*"):
            if path.is_file() and not path.is_symlink():
                assert VALUE not in path.read_bytes(), "provider key in state"
        print("PASS /agent catalog, inline key, offline relay, loopback model list and authenticated chat")
    finally:
        bm("purge","all",check=False)

if __name__=="__main__":
    with tempfile.TemporaryDirectory(prefix="proxy-picker-") as tmp, HTTPServer(("127.0.0.1",0),Upstream) as server:
        server.calls=[]
        threading.Thread(target=server.serve_forever,daemon=True).start()
        try:
            run(Path(tmp),server)
        finally:
            server.shutdown()
