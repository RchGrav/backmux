"""Run the credential tests under a live ACP broker in the caller's test store."""
import json
import os
from pathlib import Path
import socket
import subprocess
import sys
import tempfile
import traceback


def run(binary, suite):
    binary = str(Path(binary).resolve())
    with tempfile.TemporaryDirectory(dir="/tmp") as directory, socket.socket(socket.AF_UNIX) as listener:
        endpoint = directory + "/report.sock"
        listener.bind(endpoint)
        listener.listen()
        listener.settimeout(10)
        target = subprocess.check_output(
            [binary, "acp", "--serve", "--name", "vault-fixture", "--", sys.executable,
             "-B", str(Path(__file__).resolve()), binary, suite, endpoint],
            timeout=10, text=True).strip()
        try:
            connection, _ = listener.accept()
            with connection:
                connection.settimeout(120)
                with connection.makefile("r") as report:
                    result = json.loads(report.readline())
                    print(result["output"], end="")
                    assert result["ok"], "managed vault tests failed"
        except Exception:
            subprocess.run([binary, "logs", target], timeout=5)
            raise
        finally:
            subprocess.run([binary, "end", target], timeout=10, capture_output=True)


def agent(binary, suite, endpoint):
    for line in sys.stdin:
        request = json.loads(line)
        if "id" not in request:
            continue
        new = request["method"] == "session/new"
        result = {"sessionId": "vault-test"} if new else {"protocolVersion": 1, "agentCapabilities": {}}
        print(json.dumps(dict(jsonrpc="2.0", id=request["id"], result=result)), flush=True)
        if not new:
            continue
        with socket.socket(socket.AF_UNIX) as connection:
            connection.connect(endpoint)
            try:
                env = dict(os.environ, BACKMUX_TEST_BIN=binary)
                for name in ("BACKMUX_ID", "BACKMUX_NAME", "BACKMUX_ROLE"):
                    env.pop(name, None)
                page = subprocess.check_output([binary, "help", "vault"], env=env, text=True)
                assert "--secret ENV=NAME" in page and "Verify the sender" in page, page
                assert len(page.splitlines()) <= 24, page
                assert max(map(len, page.splitlines())) <= 80, page
                tasks = subprocess.check_output([binary, "help"], env=env, text=True)
                assert "backmux help vault" in tasks and "agent help" in tasks, tasks
                if suite == "mcp_actions.py":
                    command = [sys.executable, "-B", str(Path(__file__).with_name(suite)), binary]
                else:
                    assert suite in ("test_secret.sh", "test_secret_mask_write.sh")
                    command = ["bash", str(Path(__file__).with_name(suite))]
                test = subprocess.run([*command, "--managed"], env=env, text=True, timeout=110,
                                      stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
                response = dict(ok=test.returncode == 0, output=test.stdout)
            except Exception:
                response = dict(ok=False, output=traceback.format_exc())
            connection.sendall((json.dumps(response) + "\n").encode())
        return


if __name__ == "__main__":
    if len(sys.argv) == 4:
        agent(*sys.argv[1:])
    else:
        run(*sys.argv[1:])
