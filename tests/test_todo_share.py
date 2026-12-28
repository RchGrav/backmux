"""Test the remote Todo listener and client in isolation from either live store."""
import json
import os
import selectors
from pathlib import Path
import subprocess
import sys
import tempfile
import uuid

root = Path(__file__).resolve().parents[1]
binary = root / "backmux-test"
helper = root / "scripts/symphony_remote.py"

with tempfile.TemporaryDirectory() as directory:
    home = Path(directory).resolve()
    key = str(uuid.uuid4())
    env = dict(os.environ, HOME=str(home), XDG_STATE_HOME=str(home / "state"),
               XDG_CONFIG_HOME=str(home / "config"), BACKMUX_ACTOR_HOME=str(home))
    for name in ("BACKMUX_STORE", "BACKMUX_ID", "BACKMUX_PARENT", "BACKMUX_NAME"):
        env.pop(name, None)
    workspace = home / ".local/state/backmux/todo-links" / key
    env["BACKMUX_TODO_WORKSPACE"] = str(workspace)
    request = json.dumps(dict(op="share", project=key)) + "\n"
    with subprocess.Popen([sys.executable, helper], cwd=home, env=env, text=True,
                          stdin=subprocess.PIPE, stdout=subprocess.PIPE) as server:
        try:
            server.stdin.write(request)
            server.stdin.flush()
            address = Path(json.loads(server.stdout.readline())["address"])
            assert address.is_socket()
            duplicate = subprocess.run([sys.executable, helper], input=request, env=env,
                                       text=True, capture_output=True, timeout=5)
            assert duplicate.returncode != 0 and address.is_socket()
            with subprocess.Popen([binary, "api", "todo.show", '{"id":92}'], cwd=home,
                                  env=env, stdout=subprocess.PIPE, text=True) as client:
                try:
                    with selectors.DefaultSelector() as selector:
                        selector.register(server.stdout, selectors.EVENT_READ)
                        assert selector.select(timeout=5), "No Todo request received"
                    query = json.loads(server.stdout.readline())
                    assert query == {"name": "todo.show", "args": {"id": 92}}, query
                    server.stdin.write('{"status":"ok","data":{"title":"shared ticket"}}\n')
                    server.stdin.flush()
                    result, _ = client.communicate(timeout=5)
                    assert json.loads(result)["data"]["title"] == "shared ticket"
                finally:
                    if client.poll() is None:
                        client.kill()
        finally:
            server.stdin.close()
            server.wait(timeout=5)
    assert not address.exists()
    disconnected = subprocess.run([binary, "todo", "list"], cwd=home, env=env,
                                  timeout=5, capture_output=True)
    assert disconnected.returncode != 0, "Unexpected fallback to local tickets"
