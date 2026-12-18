#!/usr/bin/env python3
"""A new terminal inherits a usable BROWSER, unless the caller chose one."""
import os
from pathlib import Path
import subprocess
import tempfile

bm = Path(os.environ.get("BACKMUX_TEST_BIN","./backmux-test")).resolve()
with tempfile.TemporaryDirectory() as tmp:
    env=dict(HOME=tmp, XDG_STATE_HOME=tmp+"/state", XDG_CONFIG_HOME=tmp+"/config", PATH=os.environ["PATH"])
    def run(*args):
        return subprocess.run([bm,*args],env=env,cwd=tmp,check=True,capture_output=True,timeout=15)
    try:
        run("config","set","wizard","done")
        for name,override in [("normal",None),("explicit","custom-browser")]:
            args=["-e","BROWSER="+override] if override else []
            run("detach","--name",name,*args,"--","sh","-c",'printf "%s" "$BROWSER" > "$HOME/'+name+'"; echo launched; exec cat')
            run("wait",name,"--match","launched","--timeout","5000")
            value=Path(tmp,name).read_text()
            assert value==(override or f"{bm} _open-url %s")
            if not override and bm.name=="backmux-test":
                link="https://example.org/auth?foo=a&bar=b"
                env["BACKMUX_TEST_OPENED"]=tmp+"/opened"
                run("_open-url",link)
                assert Path(tmp,"opened").read_text().strip()==link
        print("PASS terminal browser default and explicit override")
    finally:
        run("purge","all")
