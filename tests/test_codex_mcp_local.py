"""Optional Linux smoke test with installed codex-acp, Codex CLI and a local Responses endpoint."""
import ctypes
import json
import os
from pathlib import Path
import shlex
import shutil
import subprocess
import sys
import tempfile
import threading
from http.server import BaseHTTPRequestHandler, HTTPServer


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        body = self.rfile.read(int(self.headers["Content-Length"]))
        if self.headers.get("Content-Encoding") == "zstd":
            lib = ctypes.CDLL("libzstd.so.1")
            out = ctypes.create_string_buffer(8 * 1024 * 1024)
            n = lib.ZSTD_decompress(out, len(out), body, len(body))
            assert 0 <= n <= len(out)
            body = out.raw[:n]
        data = json.loads(body)
        names = [x.get("name", "") for x in data.get("tools", [])]
        broker = next((name for name in names if name.startswith("mcp__backmux_session_")), None)
        if not broker:
            self.send_response(204)
            self.end_headers()
            return
        fast = next(name for name in names if name.startswith("mcp__bm_fast_"))
        assert not any(n.startswith(("mcp__other", "mcp__backmux__", "mcp__bm_off")) for n in names)
        assert not (self.server.home / "off.started").exists()
        results = [it["output"] for it in data["input"] if it.get("type") == "function_call_output"]
        index = len(results)
        turns = [
            (fast, "fast__ping", {}),
            (broker, "backmux_catalog", {}),
            (broker, "backmux_describe", {"target": "shared"}),
            (broker, "backmux_call", {"target": "shared/ping", "arguments": {}}),
        ]
        if index <= 2:
            assert not (self.server.home / "shared.started").exists()
            assert b"shared instructions" not in body
        if index:
            assert ["fast-pong", "shared purpose", "shared instructions", "shared-pong"][index-1] in str(results[-1])
        if index < len(turns):
            ns, tool, arguments = turns[index]
            item = dict(type="function_call", id=f"fc_{index}", namespace=ns, name=tool,
                        arguments=json.dumps(arguments), call_id=f"call_{index}")
        else:
            item = dict(type="message", id="msg_test", role="assistant",
                        content=[dict(type="output_text", text="local-test-done")])
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()

        def event(t, **args):
            self.wfile.write(("data: " + json.dumps(dict(type=t, **args)) + "\n\n").encode())

        event("response.created", response=dict(id=f"resp_{index}"))
        event("response.output_item.added", item=item, output_index=0)
        event("response.output_item.done", item=item, output_index=0)
        event("response.completed", response=dict(id=f"resp_{index}", status="completed", output=[item]))


def exercise(home, port):
    bm = Path(os.environ.get("BACKMUX_TEST_BIN", "./backmux")).resolve()
    adapter = os.environ.get("CODEX_ACP_BIN") or shutil.which("codex-acp")
    codex = shutil.which("codex")
    assert adapter and codex, "Set CODEX_ACP_BIN and put codex on PATH."
    config = home / ".codex/config.toml"
    config.parent.mkdir()
    original = f'''approvals_reviewer = "user"
approval_policy = "on-request"
sandbox_mode = "workspace-write"
model_provider = "localtest"
model = "gpt-5.4"
[model_providers.localtest]
name = "Testing"
base_url = "http://127.0.0.1:{port}/v1"
wire_api = "responses"
[mcp_servers.backmux]
enabled = true
command = "{bm}"
args = ["mcp"]
[mcp_servers.other]
command = "{bm}"
args = ["mcp","--broker"]
'''
    config.write_text(original)
    wrapper = home / "adapter"
    wrapper.write_text(f'#!/bin/sh\nexport CODEX_HOME="$HOME/.codex" CODEX_PATH={shlex.quote(codex)}\n'
                       f'exec {shlex.quote(adapter)}\n')
    wrapper.chmod(0o700)
    env = dict(HOME=str(home), PATH=os.environ["PATH"], TERM="xterm-256color",
               XDG_STATE_HOME=str(home / ".local/state"), XDG_CONFIG_HOME=str(home / ".config"))

    def run(*args):
        return subprocess.run([bm, *args], env=env, cwd=home, capture_output=True,
                              text=True, timeout=40, check=True).stdout

    def expect(text):
        run("wait", "pane", "--match", text, "--timeout", "30000")

    def send(text):
        run("send", "pane", text, "--enter")

    run("config", "set", "wizard", "done")
    for name, mode in [("shared", "brokered"), ("fast", "direct"), ("off", "disabled")]:
        run("mcp", "add", name, "--desc", name + " purpose", "--", sys.executable,
            str(Path(__file__).resolve().with_name("test_agent_mcp.py")), "serve", name)
        run("mcp", "mode", name, mode)
    run("detach", "--name", "pane", "--size", "140", "40", "-e", "PATH=" + env["PATH"],
        "--", str(bm), "interface")
    try:
        expect("idle · no agent")
        send("/agent codex -- " + str(wrapper))
        expect("Agent via Codex · Connected")
        send("/mode workspace-write")
        expect("Workspace access")
        send("Report available tools")
        expect("local-test-done")
        assert "already defines" not in run("screenshot", "pane")
        send("/mcp")
        expect("shared purpose")
        send("/mcp harness")
        expect("backmux_session_")
        assert "other: 5 tools" not in run("screenshot", "pane")
        assert config.read_text() == original
        assert not (home / "off.started").exists()
    finally:
        run("purge", "all")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as root, HTTPServer(("127.0.0.1", 0), Handler) as http:
        http.home = Path(root).resolve()
        threading.Thread(target=http.serve_forever, daemon=True).start()
        try:
            exercise(http.home, http.server_port)
        finally:
            http.shutdown()
    print("PASS: Codex ACP direct tool, deferred discovery, selection, call and disabled registration")
