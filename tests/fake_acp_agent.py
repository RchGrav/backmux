#!/usr/bin/env python3
"""A fake ACP (Agent Client Protocol) v1 agent for the interface tests.

It answers initialize, session/new, session/prompt, and
session/set_config_option on standard input and output, one JSON-RPC
message per line. A prompt gets one reasoning chunk and two message chunks,
then the response; when the prompt contains "slow", the message chunks
come after a pause of SLOW_SECONDS. It reports config options (model "opus", thought_level
"high", and a mode) and one command, "review". It starts no real agent.

The prompt "tools" runs a turn with tool calls instead: a read tool call
that completes with three lines of text, a plan with two entries, and an
execute tool call for "rm -rf build" that asks permission with
session/request_permission (options allow_once and reject_once). The turn
ends when the permission is answered or the turn is cancelled. With
--answers FILE, each answer's outcome is appended to FILE as one JSON line.

The prompt "edit" runs a turn with two completed edit tool calls that carry
ACP diff content: the first changes src/app.py; the second changes
src/app.py again and creates notes.md. The session's net change is +3 -2 for
src/app.py and +3 -0 for notes.md.
"""
import json
import os
import sys
import threading
import time

SESSION_LOG = sys.argv[sys.argv.index("--sessions") + 1] if "--sessions" in sys.argv else None
SESSION_MCP_SERVERS = []

OPTIONS = [
    {"id": "model", "name": "Model", "category": "model", "type": "select", "currentValue": "opus",
     "options": [{"value": "opus", "name": "opus"}, {"value": "sonnet", "name": "sonnet"}]},
    {"id": "effort", "name": "Thinking", "category": "thought_level", "type": "select", "currentValue": "high",
     "options": [{"value": "low", "name": "low"}, {"value": "high", "name": "high"}]},
    {"id": "mode", "name": "Mode", "category": "mode", "type": "select", "currentValue": "default",
     "options": [{"value": "default", "name": "Default"}, {"value": "plan", "name": "Plan"}]},
]
SESSION = "fake-session-1"
SLOW_SECONDS = 3
PERMISSION_ID = 900
ANSWERS = sys.argv[sys.argv.index("--answers") + 1] if "--answers" in sys.argv else None
PROMPT_LOG = sys.argv[sys.argv.index("--log") + 1] if "--log" in sys.argv else None
waiting = {}  # the "tools" prompt waiting for its permission answer: {"id": ...}
slow_cancel = threading.Event()
SEND_LOCK = threading.Lock()


def send(msg):
    with SEND_LOCK:
        sys.stdout.write(json.dumps(msg) + "\n")
        sys.stdout.flush()


def update(session_update, **fields):
    body = {"sessionUpdate": session_update}
    body.update(fields)
    send({"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": SESSION, "update": body}})


def text(t):
    return {"type": "text", "text": t}


def plan(first, second):
    update("plan", entries=[
        {"content": "Read the README", "priority": "high", "status": first},
        {"content": "Remove the build folder", "priority": "medium", "status": second}])


def start_tools(rid):
    update("tool_call", toolCallId="t1", title="README.md", kind="read", status="pending",
           locations=[{"path": "README.md", "line": 1}])
    update("tool_call_update", toolCallId="t1", status="completed",
           content=[{"type": "content", "content": text("# Fake project\nline two\nline three")}])
    plan("completed", "in_progress")
    update("tool_call", toolCallId="t2", title="Remove the build folder", kind="execute", status="pending",
           rawInput={"command": "rm -rf build"})
    waiting["id"] = rid
    send({"jsonrpc": "2.0", "id": PERMISSION_ID, "method": "session/request_permission", "params": {
        "sessionId": SESSION,
        "toolCall": {"toolCallId": "t2", "title": "Remove the build folder", "kind": "execute",
                     "rawInput": {"command": "rm -rf build"}},
        "options": [{"optionId": "allow-once", "name": "Allow once", "kind": "allow_once"},
                    {"optionId": "reject-once", "name": "Reject", "kind": "reject_once"}]}})


APP = ["import sys", "", "def main():", '    name = "world"', '    print("hello", name)', "    return 0",
       "", "", "def helper():", "    return 1", "", 'if __name__ == "__main__":', "    sys.exit(main())"]


def lines(rows):
    return "\n".join(rows) + "\n"


def run_edits(rid):
    first = APP[:3] + ['    name = "Backmux"'] + APP[4:]
    second = first[:5] + ['    print("bye")'] + first[5:9] + ["    return 2"] + first[10:]
    update("tool_call", toolCallId="e1", title="Edit src/app.py", kind="edit", status="completed",
           locations=[{"path": "src/app.py"}],
           content=[{"type": "diff", "path": "src/app.py", "oldText": lines(APP), "newText": lines(first)}])
    update("tool_call", toolCallId="e2", title="Edit src/app.py and notes.md", kind="edit", status="completed",
           locations=[{"path": "src/app.py"}],
           content=[{"type": "diff", "path": "src/app.py", "oldText": lines(first), "newText": lines(second)},
                    {"type": "diff", "path": "notes.md", "oldText": None,
                     "newText": lines(["# Notes", "", "Renamed the greeting."])}])
    update("agent_message_chunk", content=text("Edited two files.\n"))
    send({"jsonrpc": "2.0", "id": rid, "result": {"stopReason": "end_turn"}})


LONG_PARAGRAPH = (
    "This paragraph is deliberately long so that it wraps across several rows of the "
    "terminal at both eighty and one hundred twenty columns, which is how a real agent "
    "explanation reads when describing a change, its reasons, and every check run after "
    "it, without hard line breaks of its own."
)


def run_long(rid):
    update("agent_thought_chunk", content=text("Analyzing the full details before replying."))
    body = (
        "## Summary\n\n"
        + LONG_PARAGRAPH
        + "\n\n"
        + "\n".join(
            f"- Detail line {n:03d}: the answer keeps going so the transcript must scroll."
            for n in range(1, 46)
        )
        + "\n\nThat is everything.\n"
    )
    for i in range(0, len(body), 32):
        update("agent_message_chunk", content=text(body[i:i + 32]))
    send({"jsonrpc": "2.0", "id": rid, "result": {"stopReason": "end_turn"}})


def run_work(rid):
    update("agent_thought_chunk", content=text("Checking files and running the build."))
    update("tool_call", toolCallId="w1", title="src/foo.c", kind="read", status="in_progress",
           locations=[{"path": "src/foo.c", "line": 10}])
    time.sleep(1.3)
    many_lines = "\n".join(f"build output line {i:02d}" for i in range(1, 21))
    update("tool_call_update", toolCallId="w1", status="completed",
           content=[{"type": "content", "content": text(many_lines)}])
    update("tool_call", toolCallId="w2", title="make test", kind="execute", status="in_progress",
           rawInput={"command": "make test"})
    time.sleep(1.3)
    update("tool_call_update", toolCallId="w2", status="completed",
           content=[{"type": "content", "content": text("all tests passed")}])
    update("agent_message_chunk", content=text("Work turn complete.\n"))
    send({"jsonrpc": "2.0", "id": rid, "result": {"stopReason": "end_turn"}})


def run_delayed_perm(rid):
    def worker():
        time.sleep(0.8)
        start_tools(rid)
    threading.Thread(target=worker, daemon=True).start()


def finish_tools(outcome):
    if ANSWERS:
        with open(ANSWERS, "a") as f:
            f.write(json.dumps(outcome) + "\n")
    rid = waiting.pop("id", None)
    if rid is None:
        return
    allowed = outcome.get("optionId") == "allow-once"
    update("tool_call_update", toolCallId="t2", status="completed" if allowed else "failed",
           content=[{"type": "content", "content": text("Removed." if allowed else "Not run: permission refused.")}])
    plan("completed", "completed")
    stop = "cancelled" if outcome.get("outcome") == "cancelled" else "end_turn"
    send({"jsonrpc": "2.0", "id": rid, "result": {"stopReason": stop}})


for line in sys.stdin:
    try:
        msg = json.loads(line)
    except ValueError:
        continue
    method, rid = msg.get("method"), msg.get("id")
    params = msg.get("params") or {}
    if method == "initialize":
        agent_name = "fake"
        if "--as-codex" in sys.argv:
            agent_name = "codex-acp"
        if "--as-claude" in sys.argv:
            agent_name = "@agentclientprotocol/claude-agent-acp"
        caps = {"loadSession": True}
        if "--system-prompts" in sys.argv:
            caps["sessionCapabilities"] = {"systemPrompt": {}}
        send({"jsonrpc": "2.0", "id": rid, "result": {
            "protocolVersion": 1, "agentCapabilities": caps,
            "agentInfo": {"name": agent_name, "version": "1"}, "authMethods": []}})
    elif method in ("session/new", "session/load", "session/resume"):
        if "--todo-driver" in sys.argv:
            assert os.getenv("BACKMUX_ROLE") == "symphony", params
            assert "systemPrompt" not in params, params
            for server in params["mcpServers"]:
                if server["name"] == "backmux":
                    assert {"name": "BACKMUX_ROLE", "value": "symphony"} in server["env"]
        if "--close-on-attach" in sys.argv:
            import subprocess
            from pathlib import Path
            issue = Path(params["cwd"]).name.removeprefix("BM-")
            subprocess.run([sys.argv[-1], "todo", "state", issue, "Done"],
                           stdout=subprocess.DEVNULL, check=True)
        if "--skills-log" in sys.argv:
            from pathlib import Path
            cwd = Path(params["cwd"])
            discovered = {str(p.relative_to(cwd)): p.read_text().splitlines()[1]
                          for p in cwd.glob(".*/skills/*/SKILL.md")}
            with open(sys.argv[sys.argv.index("--skills-log") + 1], "a") as file:
                print(json.dumps({"cwd": str(cwd), "skills": discovered}), file=file)
        if SESSION_LOG:
            with open(SESSION_LOG, "a") as log:
                print(json.dumps(params.get("systemPrompt")), file=log)
        if "--test-modes" in sys.argv:
            broker, direct = params["mcpServers"]
            assert direct["command"] == broker["command"]
            assert direct["args"] == broker["args"] + ["--expose", "fast"]
            assert direct["name"].startswith("bm_fast")
            assert "shared" not in str(params["mcpServers"]) and "off" not in str(params["mcpServers"])
            if "--as-claude" in sys.argv:
                assert params["_meta"]["claudeCode"]["options"]["strictMcpConfig"] is True
            else:
                assert "claudeCode" not in str(params)
        if params.get("mcpServers"):
            SESSION_MCP_SERVERS[:] = params["mcpServers"]
        sid = params.get("sessionId") or SESSION
        send({"jsonrpc": "2.0", "id": rid, "result": {"sessionId": sid, "configOptions": OPTIONS}})
        update("available_commands_update", availableCommands=[
            {"name": "review", "description": "Review the changes", "input": {"hint": "path"}}])
    elif method is None and rid == PERMISSION_ID:
        finish_tools((msg.get("result") or {}).get("outcome") or {})
    elif method == "session/cancel":
        slow_cancel.set()
        if "id" in waiting:
            finish_tools({"outcome": "cancelled"})
    elif method == "session/prompt":
        blocks = params.get("prompt", [])
        if "--todo-driver" in sys.argv:
            assert len(blocks) == 1 and "Record each confirmed defect directly" not in str(blocks), blocks
        if PROMPT_LOG:
            with open(PROMPT_LOG, "a") as f:
                f.write(json.dumps({"env_role": os.environ.get("BACKMUX_ROLE"), "prompt": blocks}) + "\n")
        user_blocks = [
            b for b in blocks
            if not b.get("text", "").startswith(("[Backmux operator context]\n", "[Backmux project instructions]\n"))
        ]
        asked = " ".join(b.get("text", "") for b in user_blocks)
        if "--context-only" in sys.argv:
            for used in (35, 42):
                update("usage_update", used=used, size=1000)
        if "--todo-usage" in sys.argv:
            for _ in range(2):
                update("usage_update", used=42, size=1000, inputTokens=70, outputTokens=30,
                       totalTokens=100, rateLimits={"remaining": 9})
        if "--test-link" in sys.argv:
            from todo_reconnect import worker
            answer = worker(sys.argv[-2], sys.argv[-1], asked, lambda s: update(
                "agent_message_chunk", messageId="same", content=text(s)))
            update("agent_message_chunk", messageId="same", content=text(answer))
            send({"jsonrpc": "2.0", "id": rid, "result": {"stopReason": "end_turn"}})
            continue
        if "--todo-driver" in sys.argv:
            from todo_driver import advance
            try:
                result = advance(sys.argv[sys.argv.index("--todo-driver") + 1], asked)
            except Exception as exc:
                send({"jsonrpc": "2.0", "id": rid, "error": {"code": -32000, "message": repr(exc)}})
                continue
            update("agent_message_chunk", messageId="progress", content=text("Working."))
            update("agent_message_chunk", messageId="final", content=text(result))
            send({"jsonrpc": "2.0", "id": rid, "result": {"stopReason": "end_turn"}})
            continue
        if asked.strip().startswith("report-test "):
            # Progress and final answers have different IDs in a Codex turn.
            update("agent_message_chunk", messageId="progress", content=text("Checking evidence."))
            report = asked.strip().removeprefix("report-test ")
            for part in (report[:4], report[4:]):
                update("agent_message_chunk", messageId="final", content=text(part))
            send({"jsonrpc": "2.0", "id": rid, "result": {"stopReason": "end_turn"}})
            continue
        if asked.strip() == "continue-test":
            update("agent_message_chunk", content=text("TODO_CONTINUE one more turn"))
            send({"jsonrpc": "2.0", "id": rid, "result": {"stopReason": "end_turn"}})
            continue
        if asked == "tools":
            start_tools(rid)
            continue
        if asked == "edit":
            run_edits(rid)
            continue
        if asked == "long":
            run_long(rid)
            continue
        if asked == "work":
            run_work(rid)
            continue
        if asked == "delayed-perm":
            run_delayed_perm(rid)
            continue
        if asked.startswith("mcp-call "):
            import subprocess
            _, out_path, req_line = asked.split(" ", 2)
            srv = SESSION_MCP_SERVERS[0]
            if "--as-codex" in sys.argv:
                assert srv["name"] == "backmux_session_" + srv["args"][2]
                assert json.loads(os.environ["CODEX_CONFIG"])["mcp_servers"]["backmux"]["enabled"] is False
            else:
                assert srv["name"] == "backmux"
            env = dict(os.environ)
            for item in srv.get("env") or []:
                env[item["name"]] = item["value"]
            init = '{"jsonrpc":"2.0","id":0,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"fake","version":"1"}}}'
            p = subprocess.run([srv["command"], *(srv.get("args") or [])],
                               input=f"{init}\n{req_line}\n", text=True,
                               stdout=subprocess.PIPE, stderr=subprocess.PIPE, env=env)
            lines_out = [l for l in p.stdout.splitlines() if l.strip()]
            with open(out_path, "w") as f:
                f.write((lines_out[-1] if lines_out else "") + "\n")
            done = "CODEX" if "--as-codex" in sys.argv else "CLAUDE" if "--as-claude" in sys.argv else "MCP"
            update("agent_message_chunk", content=text(done + "_CALL_DONE\n"))
            send({"jsonrpc": "2.0", "id": rid, "result": {"stopReason": "end_turn"}})
            continue
        update("agent_thought_chunk", content=text("Weighing the question before answering it"))
        if asked.strip() in ("progress-test", "mark-done-test"):
            if asked.strip() == "mark-done-test":
                import subprocess
                subprocess.run([sys.argv[-1], "todo", "state", "1", "Done"],
                               stdout=subprocess.DEVNULL, check=True)
            for _ in range(15):
                update("agent_message_chunk", content=text("progress"))
                threading.Event().wait(0.1)
        if "slow" in asked:
            slow_cancel.clear()
            def finish_slow(req_id=rid, prompt_text=asked):
                if slow_cancel.wait(SLOW_SECONDS):
                    send({"jsonrpc": "2.0", "id": req_id, "result": {"stopReason": "cancelled"}})
                    return
                update("agent_message_chunk", content=text("Fake reply to "))
                update("agent_message_chunk", content=text(prompt_text + ".\n"))
                send({"jsonrpc": "2.0", "id": req_id, "result": {"stopReason": "end_turn"}})
            threading.Thread(target=finish_slow, daemon=True).start()
            continue
        update("agent_message_chunk", content=text("Fake reply to "))
        update("agent_message_chunk", content=text(asked + ".\n"))
        send({"jsonrpc": "2.0", "id": rid, "result": {"stopReason": "end_turn"}})
    elif method == "session/set_config_option":
        for opt in OPTIONS:
            if opt["id"] == params.get("configId"):
                opt["currentValue"] = params.get("value")
        send({"jsonrpc": "2.0", "id": rid, "result": {"configOptions": OPTIONS}})
    elif rid is not None and method is not None:
        send({"jsonrpc": "2.0", "id": rid, "error": {"code": -32601, "message": "method not found"}})
