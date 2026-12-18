#!/usr/bin/env python3
"""Opt-in check of installed adapters against their ACP settings, without user state or inference."""
import argparse
import concurrent.futures
import json
import shutil
from pathlib import Path
import subprocess
import tempfile

def check(cli,agent,executable,pi):
    result=subprocess.run([cli,"bmux","bmux.agents.inspect",json.dumps({"id":agent})],capture_output=True,check=True)
    rows=json.loads(result.stdout)["provider_fallbacks"]
    assert rows, "No supported provider declarations found"
    def session(row):
        with tempfile.TemporaryDirectory() as cwd:
            env=dict(PATH="/usr/bin:/bin",HOME=cwd,OPENCODE_DISABLE_MODELS_FETCH="true",PI_SKIP_VERSION_CHECK="1")
            args=[executable]
            if agent=="cline":
                env["CLINE_PROVIDER"]=row["id"]
                env["CLINE_API_KEY"]="isolated-configuration-test"
                args+=["--acp"]
            else:
                for k in rows:
                    env[k["variable"]]="isolated-configuration-test"
                if agent=="opencode":
                    args+=["acp"]
                else:
                    env["PATH"]=str(Path(pi).parent)+":"+str(Path(shutil.which("node")).parent)+":"+env["PATH"]
            cmd=["bwrap","--ro-bind","/","/","--proc","/proc","--dev","/dev","--unshare-net",
                 "--die-with-parent","--bind",cwd,cwd,*args]
            with subprocess.Popen(cmd,cwd=cwd,env=env,stdin=-1,stdout=-1,stderr=-3,text=True) as proc:
                try:
                    for i,(method,params) in enumerate([
                            ("initialize",dict(protocolVersion=1,clientCapabilities={})),
                            ("session/new",dict(cwd=cwd,mcpServers=[]))],1):
                        print(json.dumps(dict(jsonrpc="2.0",id=i,method=method,params=params)),file=proc.stdin,flush=True)
                        for line in proc.stdout:
                            if not line.startswith("{"):continue
                            reply=json.loads(line)
                            if reply.get("id")==i:break
                        else:
                            raise RuntimeError("adapter exited before an ACP reply")
                    opts={o['id']:o for o in reply.get("result",{}).get("configOptions",[])}
                    models=opts.get("model",{})
                    if agent=="cline":
                        if opts.get("provider",{}).get("currentValue")==row["id"] and models.get("currentValue") and models.get("options"):
                            return row["id"]
                        return None
                    return {o["value"].split("/")[0] for o in models.get("options",[])}
                finally:
                    proc.kill()
    if agent=="cline":
        with concurrent.futures.ThreadPoolExecutor(4) as pool:
            found=set(pool.map(session,rows))
    else:
        found=session(None)
    missing=sorted({k['id'] for k in rows}-found)
    print(agent,len(rows),"declarations,",len(missing),"unconfirmed",*missing)
    return not missing

if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--backmux",default="backmux")
    parser.add_argument("--cline")
    parser.add_argument("--opencode")
    parser.add_argument("--pi-acp")
    parser.add_argument("--pi")
    args=parser.parse_args()
    if args.pi_acp and not args.pi:parser.error("--pi-acp needs --pi")
    results=[check(args.backmux,name,str(Path(exe).absolute()),args.pi) for name,exe in
             [("opencode",args.opencode),("pi-acp",args.pi_acp),("cline",args.cline)] if exe]
    raise SystemExit(0 if results and all(results) else 1)
