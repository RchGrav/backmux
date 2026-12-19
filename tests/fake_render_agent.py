#!/usr/bin/env python3
"""Scripted ACP v1 agent for tests/test_interface_render.sh.

Prompts:
  markdown       Streams headings, bold/italic, inline code, fenced code block,
                 wrapping bullet/numbered lists, a table, and a link.
  cmd-stream     Streams 10 lines of execute output via tool_call_update, then
                 completes so tests check both the live 5-line tail and the
                 3-line completion collapse.
  big-edit       Sends an edit with 16 diff lines to verify inline diff + Ctrl-G
                 overflow notice.
  many           Emits 30 consecutive completed read tool calls, then replies.
  hang           Waits for session/cancel and a signal from the test before
                 reporting cancellation.
  actions        Reports Backmux lookups, captures and a detached process launch.
  delivery       Reports compact and structured delivery results.
  which-session  Replies with the active sessionId (for /clear verification).
  <other>        Replies with "Render reply to <text>."

Advertises availableCommands: help, review.
"""
import json
import sys
import threading
import time

LOCK = threading.Lock()
SESSION_NUM = [0]
SESSION = ["render-session-1"]
CANCELLED = threading.Event()


def send(msg):
    with LOCK:
        sys.stdout.write(json.dumps(msg) + "\n")
        sys.stdout.flush()


def upd(update_kind, **fields):
    body = {"sessionUpdate": update_kind}
    body.update(fields)
    send({
        "jsonrpc": "2.0",
        "method": "session/update",
        "params": {"sessionId": SESSION[0], "update": body},
    })


def text_block(t):
    return {"type": "text", "text": t}


def stream(kind, text, step=24, pause=0.005):
    for i in range(0, len(text), step):
        upd(kind, content=text_block(text[i:i + step]))
        if pause > 0:
            time.sleep(pause)


MARKDOWN_DOC = """## Build Summary

The **build** failed with *italic* and _under_ plus `inline_fn()` in [docs](https://example.test/doc).

- First wrapped list item that is deliberately long enough to wrap across multiple terminal columns with hanging indent.
1. First numbered step that is also deliberately long enough to wrap across multiple terminal columns with hanging indent.

```rust
fn sample_code() -> i32 {
    42
}
```

| File | Delta |
|------|-------|
| main.c | +10 -2 |
| ui.rs | +5 -1 |

Done with markdown.
"""


def run_markdown(rid):
    upd("agent_thought_chunk", content=text_block("Preparing markdown answer."))
    stream("agent_message_chunk", MARKDOWN_DOC, step=20, pause=0.005)
    send({"jsonrpc": "2.0", "id": rid, "result": {"stopReason": "end_turn"}})


def run_cmd_stream(rid):
    upd("tool_call", toolCallId="cmd1", title="build-step", kind="execute",
        status="in_progress", rawInput={"command": "make build-step"})
    out = ""
    for n in range(1, 11):
        out += f"cmd-out-line-{n:02d}\n"
        upd("tool_call_update", toolCallId="cmd1",
            content=[{"type": "content", "content": text_block(out)}])
        time.sleep(0.18 if n >= 7 else 0.04)
    time.sleep(0.4)
    upd("tool_call_update", toolCallId="cmd1", status="completed")
    upd("agent_message_chunk", content=text_block("Command finished.\n"))
    send({"jsonrpc": "2.0", "id": rid, "result": {"stopReason": "end_turn"}})


def run_big_edit(rid):
    old_lines = [f"old_line_{i:02d} = {i}" for i in range(1, 19)]
    new_lines = [f"new_line_{i:02d} = {i * 2}" for i in range(1, 19)]
    upd("tool_call", toolCallId="ed1", title="Edit src/big.rs", kind="edit",
        status="completed", locations=[{"path": "src/big.rs"}],
        content=[{
            "type": "diff",
            "path": "src/big.rs",
            "oldText": "\n".join(old_lines) + "\n",
            "newText": "\n".join(new_lines) + "\n",
        }])
    upd("agent_message_chunk", content=text_block("Big edit done.\n"))
    send({"jsonrpc": "2.0", "id": rid, "result": {"stopReason": "end_turn"}})


def run_many(rid):
    for n in range(1, 31):
        upd("tool_call", toolCallId=f"r{n}", title=f"Read src/module_{n:02d}.c",
            kind="read", status="completed",
            locations=[{"path": f"src/module_{n:02d}.c"}],
            content=[{"type": "content", "content": text_block(f"contents of module_{n:02d}.c")}])
    upd("agent_message_chunk", content=text_block("All 30 reads complete.\n"))
    send({"jsonrpc": "2.0", "id": rid, "result": {"stopReason": "end_turn"}})


def run_hang(rid):
    CANCELLED.clear()
    upd("agent_thought_chunk", content=text_block("Starting slow uninterruptible work."))
    upd("tool_call", toolCallId="h1", title="slow-job", kind="execute",
        status="in_progress", rawInput={"command": "sleep 30"})
    # The test checks the pending state and queues the next prompt first.
    if not CANCELLED.wait(timeout=10.0):
        send({"jsonrpc": "2.0", "id": rid, "error": {"code": -32603, "message": "No cancellation received."}})
        return
    with open("finish-interrupt", "rb", buffering=0) as gate:
        if gate.read(1) != b"1":
            return
    send({"jsonrpc": "2.0", "id": rid, "result": {"stopReason": "cancelled"}})


def run_r2_r3(rid):
    import os
    home = os.environ.get("HOME", "/tmp")
    rel_dotdot = os.path.relpath(f"{home}/.config/backmux/backmux_msg.json", os.getcwd())
    # Deep relative path in title & duplicate location
    upd("tool_call", toolCallId="p1", title=f"Read {rel_dotdot}", kind="read",
        status="completed", locations=[{"path": rel_dotdot}])
    # backmux_msg MCP tool returning {"status":"sent"}
    upd("tool_call", toolCallId="m1", title="backmux_msg", kind="other",
        status="completed",
        content=[{"type": "content", "content": text_block('{"status":"sent"}')}])
    upd("agent_message_chunk", content=text_block("Path and msg formatting complete.\n"))
    send({"jsonrpc": "2.0", "id": rid, "result": {"stopReason": "end_turn"}})


def handle_prompt(rid, asked):
    if asked == "markdown":
        run_markdown(rid)
    elif asked == "cmd-stream":
        run_cmd_stream(rid)
    elif asked == "big-edit":
        run_big_edit(rid)
    elif asked == "many":
        run_many(rid)
    elif asked == "hang":
        run_hang(rid)
    elif asked == "actions":
        output = [{"type": "content", "content": text_block("internal-output-marker")}]
        for key, title, kind, raw in (
            ("docs", "run_commands: backmux help run", "execute", {"commands": ["backmux help run"]}),
            ("capture", "View screen", "execute", {"CommandLine": "backmux screenshot t --image /tmp/trace.png"}),
            ("image", "Read /tmp/trace.png", "read", {"file_path": "/tmp/trace.png"}),
            ("lookup", "MCP Tool backmux_describe", "other", {"action": "process.launch"}),
        ):
            upd("tool_call", toolCallId=key, title=title, rawInput=raw, kind=kind,
                status="completed", content=output)
        upd("tool_call", toolCallId="bg", title="Bash", kind="execute", status="in_progress",
            rawInput={"command": "backmux run -d -- build-worker"}, content=output)
        with open("release-actions") as gate:
            gate.read()
        upd("tool_call_update", toolCallId="bg", status="completed")
        upd("tool_call", toolCallId="fail", title="backmux send", kind="execute", status="failed",
            content=[{"type": "content", "content": text_block("permission denied: internal-output-marker")}])
        upd("agent_message_chunk", content=text_block("Action checks finished.\n"))
        send({"jsonrpc": "2.0", "id": rid, "result": {"stopReason": "end_turn"}})
    elif asked == "delivery":
        for key, title, reply in (
            ("inbox", "backmux_msg", dict(status="inbox", note="delivered to inbox")),
            ("held", "backmux_msg", dict(status="queued", reason="link_down")),
            ("waiting", "backmux_call", dict(status="ok", data=dict(
                delivery=dict(status="queued", position=3)))),
            ("delegate", "backmux_call", dict(status="ok", data=dict(
                broker="abcdef012345", pane=dict(opened=False),
                delivery=dict(status="sent", id="acbdef")))),
        ):
            upd("tool_call", toolCallId=key, title=title, kind="other", status="completed",
                content=[{"type": "content", "content": text_block(json.dumps(reply))}])
        upd("agent_message_chunk", content=text_block("Finished message checks.\n"))
        send({"jsonrpc": "2.0", "id": rid, "result": {"stopReason": "end_turn"}})
    elif asked == "r2-r3":
        run_r2_r3(rid)
    elif "[msg from " in asked and "Reply with exactly: got it" in asked:
        upd("agent_message_chunk", content=text_block("got it\n"))
        send({"jsonrpc": "2.0", "id": rid, "result": {"stopReason": "end_turn"}})
    elif asked == "which-session":
        upd("agent_message_chunk", content=text_block(f"Active session: {SESSION[0]}\n"))
        send({"jsonrpc": "2.0", "id": rid, "result": {"stopReason": "end_turn"}})
    else:
        upd("agent_thought_chunk", content=text_block(f"Thinking about {asked}."))
        upd("agent_message_chunk", content=text_block(f"Render reply to {asked}.\n"))
        send({"jsonrpc": "2.0", "id": rid, "result": {"stopReason": "end_turn"}})


for line in sys.stdin:
    try:
        msg = json.loads(line)
    except ValueError:
        continue
    method, rid = msg.get("method"), msg.get("id")
    params = msg.get("params") or {}
    if method == "initialize":
        send({"jsonrpc": "2.0", "id": rid, "result": {
            "protocolVersion": 1,
            "agentCapabilities": {"loadSession": False},
            "agentInfo": {"name": "renderfake", "version": "1"},
            "authMethods": [],
        }})
    elif method == "session/new":
        SESSION_NUM[0] += 1
        SESSION[0] = f"render-session-{SESSION_NUM[0]}"
        send({"jsonrpc": "2.0", "id": rid, "result": {"sessionId": SESSION[0]}})
        upd("available_commands_update", availableCommands=[
            {"name": "help", "description": "Agent help command"},
            {"name": "review", "description": "Review the diff", "input": {"hint": "path"}},
        ])
    elif method == "session/cancel":
        CANCELLED.set()
    elif method == "session/prompt":
        # An operator session's first prompt starts with the primer block: answer the person's text.
        asked = " ".join(
            b.get("text", "") for b in params.get("prompt", [])
            if b.get("type") == "text" and not b.get("text", "").startswith(("[Backmux operator context]\n", "[Backmux project instructions]\n"))
        )
        threading.Thread(target=handle_prompt, args=(rid, asked), daemon=True).start()
    elif rid is not None and method is not None:
        send({"jsonrpc": "2.0", "id": rid, "result": {}})
