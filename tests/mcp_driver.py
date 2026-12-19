"""Exercise the direct server and broker in the test runner's temporary store."""
import base64
import json
import os
from pathlib import Path
import subprocess
import sys

PREFERENCE = ("You are an agent operating within Backmux. Prefer Backmux MCP tools for tasks they support, "
              "falling back to your harness's native tools when necessary.")
binary = str(Path(sys.argv[1]).resolve())
if "TEST_ROOT" not in os.environ or Path.home() != Path(os.environ["BACKMUX_ACTOR_HOME"]):
    sys.exit("Run this test through tests/test_backmux.sh in a temporary home.")


def cli(*args, **options):
    return subprocess.run([binary, *args], check=True, capture_output=True,
                          timeout=10, text=True, **options).stdout.strip()


class Client:
    def __init__(self, *args, env=None):
        self.proc = subprocess.Popen([binary, "mcp", *args], stdin=subprocess.PIPE,
                                     stdout=subprocess.PIPE, text=True, env=env)
        self.seq = 0
        init = self.request("initialize")["result"]
        assert init["instructions"].startswith(PREFERENCE + "\n\n"), init
        self.proc.stdin.write('{"jsonrpc":"2.0","method":"notifications/initialized"}\n')
        self.request("ping")

    def request(self, method, **params):
        self.seq += 1
        req = dict(jsonrpc="2.0", id=self.seq, method=method, params=params)
        self.proc.stdin.write(json.dumps(req) + "\n")
        self.proc.stdin.flush()
        msg = json.loads(self.proc.stdout.readline())
        assert msg["id"] == self.seq, msg
        return msg

    def tool(self, tool, **args):
        msg = self.request("tools/call", name=tool, arguments=args)
        assert "result" in msg, msg
        result = msg["result"]
        self.blocks = result["content"]
        self.error = result.get("isError", False)
        return self.blocks[0]["text"]

    def action(self, action, /, *, expect="ok", background=None, **args):
        params = dict(target="backmux", action=action, arguments=args)
        if background is not None:
            params["background"] = background
        r = json.loads(self.tool("backmux_call", **params))
        assert r["status"] == expect, (action, r)
        assert self.error == (expect not in ("ok", "accepted", "queued")), r
        return r

    def invalid(self, **args):
        msg = self.request("tools/call", name="backmux_call",
                           arguments=dict(target="backmux", **args))
        assert msg["error"]["code"] == -32602, msg
        return msg["error"]["message"]

    def image(self):
        _, block = self.blocks
        assert block["type"] == "image" and block["mimeType"] == "image/png"
        png = base64.b64decode(block["data"], validate=True)
        assert png.startswith(b"\x89PNG\r\n\x1a\n") and png.endswith(b"IEND\xaeB`\x82")
        return png

    def linked_action(self, source, reply, destination, lifetime, index=0, **options):
        spec = json.loads(self.tool("backmux_describe", target="backmux", action=source))
        link = next(item for item in spec["resultLinks"]
                    if item["action"] == destination and item["lifetime"] == lifetime)
        if link.get("scope") == "local":
            assert "machine" not in reply["data"], link
        for key, path in link.get("optionalArguments", {}).items():
            value = reply
            for field in path.split("."):
                value = value.get(field)
                if value is None:
                    break
            if value is not None:
                options[key] = value
        for key, path in link["arguments"].items():
            value = reply
            for field in path.split("."):
                if field.endswith("[]"):
                    value = value[field[:-2]][index]
                else:
                    value = value[field]
            assert value is not None, path
            options[key] = value
        return self.action(link["action"], **options)

    def follow(self, handle):
        cursor = "1"
        while True:
            r = self.action("operation.read", id=handle, cursor=cursor, wait_ms=5000)
            assert r["cursor"] != cursor, r
            cursor = r["cursor"]
            if r["data"]["state"] != "running" and not r["data"]["has_more"]:
                return r["data"]["result"]

    def close(self):
        self.proc.stdin.close()
        assert self.proc.wait(timeout=5) == 0
