#!/usr/bin/env python3
"""Exercise the ACP v2 preview over stdio. The fixture never runs a command."""

import base64
import itertools
import json
import os
import sys

sid = "test-v2"
seq = itertools.count(1)
pending = {}
options = [
    dict(configId="engine", type="select", category="model", name="Model",
         options=[dict(groupId="small", name="Small", options=[
             dict(value="one", name="Model One"), dict(value="two", name="Model Two")])],
         currentValue="one"),
    dict(configId="checks", type="boolean", name="Run checks", currentValue=False),
]


def send(**body):
    print(json.dumps(dict(jsonrpc="2.0", **body)), flush=True)


def update(event, session=None, **data):
    send(method="session/update", params=dict(sessionId=session or sid,
         update=dict(sessionUpdate=event, **data)))


def state(name, **fields):
    update("state_update", state=name, **fields)


def text(value):
    return dict(type="text", text=value)


def encoded(value):
    return base64.b64encode(value).decode("ascii")


def work(counter):
    tid, call = f"build-{counter}", f"call-{counter}"
    update("agent_thought_chunk", messageId=counter, content=text("Checking the "))
    update("agent_thought_chunk", messageId=counter, content=text("workspace."))
    update("plan_update", plan=dict(type="items", planId=call, entries=[
        dict(content="Run tests", priority="high", status="in_progress")]))
    update("tool_call_update", toolCallId=call, kind="execute", title="Run checks",
           name="shell", status="in_progress", rawInput=dict(command="make test"))
    for part in ("Compiling ", "library"):
        update("tool_call_content_chunk", toolCallId=call,
               content=dict(type="content", content=text(part)))
    update("tool_call_content_chunk", toolCallId=call,
           content=dict(type="terminal", terminalId=tid))
    update("terminal_update", terminalId=tid, command="make test", cwd=os.getcwd(),
           size=dict(cols=80, rows=24), output=dict(data=encoded(b"obsolete output")))
    update("terminal_update", terminalId=tid, output=dict(data=encoded(b"Result ")))
    for data in (b"\xe2", b"\x9c\x93 ", b"\x1b[32mPassed\x1b[0m\r\n"):
        update("terminal_output_chunk", terminalId=tid, data=encoded(data))
    update("terminal_update", terminalId=tid, exitStatus=dict(exitCode=0))
    update("tool_call_update", toolCallId=call, status="completed")
    update("plan_update", plan=dict(type="items", planId=call, entries=[
        dict(content="Run tests", priority="high", status="completed")]))
    child = f"child-{counter}"
    update("subagent_update", sessionId=child, title="Reviewer", state=dict(state="running"))
    update("session_message", child, messageId="m", senderSessionId=sid, recipientSessionId=child,
           content=[text("Inspect the result.")])
    update("agent_message", child, messageId=counter, content=[text("Tests verified.")])
    update("state_update", child, state="idle", stopReason="end_turn")
    update("subagent_update", sessionId=child, state=dict(state="idle", stopReason="end_turn"))


def changes(counter):
    root = os.getcwd()
    call = f"edit-{counter}"
    path = f"{root}/a file.py"
    stale = dict(type="diff", changes=[dict(path=f"{root}/stale", operation="add")])
    update("tool_call_update", toolCallId=call, title="Update project files",
           name="edit", kind="edit", status="in_progress", content=[stale])
    update("tool_call_update", toolCallId=call, content=[])
    patch = (f"diff --git {path} {path}\n--- {path}\n+++ {path}\n"
             "@@ -11,2 +11,3 @@\n-old_value = 0\n+new_value = 1\n+enabled = True\n # end\n")
    update("tool_call_content_chunk", toolCallId=call, content=dict(
        type="diff", changes=[
            dict(operation="modify", path=path, fileType="text"),
            dict(operation="move", oldPath=f"{root}/old.svg", path=f"{root}/new.svg"),
            dict(operation="delete", path=f"{root}/obsolete.png", fileType="binary")],
        patch=dict(format="git_patch", text=patch)))
    update("tool_call_content_chunk", toolCallId=call, content=dict(
        type="diff", changes=[dict(operation="copy", oldPath=f"{root}/old.svg",
                                   path=f"{root}/archive.svg")]))
    update("tool_call_update", toolCallId=call, status="completed")


def prompt(rid, blocks):
    # Respond to the request. Echo all blocks below, as a real adapter may do.
    asked = "".join(block.get("text", "") for block in blocks
                    if not block.get("text", "").startswith(("[Backmux operator context]\n",
                                                             "[Backmux project instructions]\n")))
    counter = str(next(seq))

    def inserted():
        send(id=rid, result=dict(messageId=counter))

    if asked != "late":
        inserted()
    update("user_message", messageId=counter, content=blocks)
    state("running")
    if asked == "work":
        work(counter)
    elif asked == "long review":
        rows = "".join(f"row-{n:03d} " + "x" * 55 + "\n" for n in range(100))
        update("tool_call_update", toolCallId=f"review-{counter}", title="Write long.txt",
               name="edit", kind="edit", status="completed",
               content=[dict(type="diff", path="long.txt", newText=rows)])
    elif asked == "changes":
        changes(counter)
    elif asked == "background":
        update("terminal_update", terminalId="tests", command="make check", cwd=os.getcwd(),
               capabilities=dict(cancel={}), output=dict(data=encoded(b"Tests started")))
        state("idle", stopReason="end_turn", background=[dict(type="terminal", terminalId="tests")])
        return
    elif asked == "pause":
        return
    elif asked == "permission":
        state("requires_action")
        send(method="session/request_permission", id=counter,
             params=dict(sessionId=sid, title="Run tests now?", description="Checks the project.",
                         subject=dict(type="command", command="make test", cwd=os.getcwd()),
                         options=[dict(optionId="yes", name="Run tests", kind="allow_once"),
                                  dict(optionId="no", name="Skip tests", kind="reject_once")]))
        pending[counter] = sid
        return
    update("agent_message_chunk", messageId=counter, content=text("draft"))
    update("agent_message", messageId=counter, content=[text("**Final** ")])
    update("agent_message_chunk", messageId=counter, content=text(asked + ".\n"))
    state("idle", stopReason="end_turn")
    if asked == "late":
        inserted()


def configure(rid, params):
    for option in options:
        if option["configId"] != params.get("configId"):
            continue
        kind = "boolean" if option["type"] == "boolean" else "id"
        if params.get("type") == kind and isinstance(params.get("value"), bool if kind == "boolean" else str):
            option["currentValue"] = params["value"]
            update("config_option_update", configOptions=options)
            send(id=rid, result=dict(configOptions=options))
            return
    send(id=rid, error=dict(code=-32602, message="Invalid option type or configId."))


for line in sys.stdin:
    msg = json.loads(line)
    method, rid, params = msg.get("method"), msg.get("id"), msg.get("params", {})
    if method == "initialize":
        if params.get("protocolVersion") != 2:
            send(id=rid, error=dict(code=-32022, message="Unsupported version", data=dict(supported=[2])))
        else:
            send(id=rid, result=dict(protocolVersion=2, info=dict(name="fixture", version="2"),
                                     capabilities=dict(session={})))
    elif method in ("session/new", "session/resume"):
        assert not params.get("mcpServers"), "This fixture does not advertise stdio."
        if method == "session/new":
            sid = "test-v2-" + str(next(seq))
        else:
            sid = params["sessionId"]
            if params.get("replayFrom"):
                if "--history" in sys.argv:
                    update("agent_message", messageId="1", content=[text("Replayed output")])
                update("replay_complete")
        state("idle")
        send(id=rid, result=dict(sessionId=sid, configOptions=options))
    elif method == "session/list":
        send(id=rid, result=dict(sessions=[dict(sessionId=sid, title="Fixture", cwd=os.getcwd())]))
    elif method == "session/set_config_option":
        configure(rid, params)
    elif method == "session/prompt":
        prompt(rid, params["prompt"])
    elif method == "terminal/cancel":
        assert params == dict(sessionId=sid, terminalId="tests")
        send(id=rid, result={})
        update("terminal_update", terminalId="tests", exitStatus=dict(signal="SIGTERM"))
        state("idle", background=[])
    elif method == "session/cancel":
        for req in list(pending):
            send(method="$/cancel_request", params=dict(requestId=req))
            del pending[req]
        state("idle", stopReason="cancelled")
    elif method == "session/close":
        send(id=rid, result={})
    elif method is None and rid in pending:
        del pending[rid]
        outcome = msg["result"]["outcome"]
        state("running")
        update("agent_message", messageId=rid, content=[text("Decision " + outcome.get("optionId", "cancelled"))])
        state("idle", stopReason="end_turn")
    elif method and rid is not None:
        send(id=rid, error=dict(code=-32601, message="Method not found"))
