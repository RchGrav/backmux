"""Drive the injected MCP server from an ACP harness and check its live status."""
import json
import os
from pathlib import Path
import sys

from fake_acp_msg_agent import wait_log_events, wait_sock
from mcp_driver import Client, binary, cli


def harness(log):
    mcp = None
    for line in sys.stdin:
        request = json.loads(line)
        method = request.get("method")
        params = request.get("params", {})
        if method == "initialize":
            result = {"protocolVersion": 1, "agentCapabilities": {}}
        elif method == "session/new":
            server = params["mcpServers"][0]
            assert server["args"][0] == "mcp"
            # Observe the connection even if the harness blocks session/new on MCP.
            mcp = Client(*server["args"][1:])
            result = {"sessionId": "observer"}
        elif method == "session/prompt":
            text = params["prompt"][0]["text"]
            if text.endswith("discover"):
                mcp.request("tools/list")
                prior = params["_meta"]["backmux"]["msg"]["id"]
            elif text.endswith("disconnect"):
                # Listing messages and an unrelated process reading the body
                # do not establish retrieval by this agent.
                assert "discover" in cli("msg", "--received")
                assert "acknowledged" in cli("msg", "--received", prior)
                mcp.close()
                # A general server in the same process tree has no session binding.
                mcp = Client("--control")
                mcp.request("tools/list")
            clean = {k: v for k, v in os.environ.items() if k not in {"BACKMUX_ID","BACKMUX_NAME"}}
            brief = cli("help", env=clean)
            assert "Observed (observed)" in brief, brief
            if text.endswith("discover"):
                assert "MCP connected. Use backmux_msg" in brief, brief
            else:
                assert "MCP offered but disconnected. Use backmux msg" in brief, brief
            snapshot = mcp.action("access.self")["data"]
            with log.open("a") as out:
                print(json.dumps(dict(text=text, snapshot=snapshot)), file=out)
            result = {"stopReason": "end_turn"}
        else:
            continue
        print(json.dumps(dict(jsonrpc="2.0", id=request["id"], result=result)), flush=True)


log = Path.home() / "mcp-observation.jsonl"
if sys.argv[2:] == ["harness"]:
    sys.exit(harness(log))

broker = cli("acp", "--serve", "--name", "observed", "--", sys.executable, "-B",
             str(Path(__file__).resolve()), binary, "harness")
sock = Path.home() / ".local/state/backmux/console" / f"{broker}.acp.sock"
observer = Client("--control")


def check(connected, listed):
    expected = dict(configured=True, connected=connected, message_tool=listed)
    status = observer.action("agent.status", broker=broker)["data"]
    assert status["controller"] is None, status
    assert status["mcp"] == expected, status
    peers = observer.action("agent.list")["data"]["peers"]
    peer = next(p for p in peers if p["id"] == broker)
    assert peer["mcp"] == expected, peer
    return expected


def deliver(index, text, tool):
    cli("msg", broker, text)
    assert wait_log_events(str(log), lambda m: "text" in m, index)
    event = json.loads(log.read_text().splitlines()[index - 1])
    hint = "reply with the backmux_msg tool to" if tool else "reply: backmux msg "
    assert hint in event["text"] and "--as" not in event["text"], event
    return event["snapshot"]


try:
    assert wait_sock(str(sock))
    check(True, False)
    caller = deliver(1, "discover", False)
    assert caller["participant"]["process"] == broker, caller
    assert caller["mcp"] == check(True, True), caller
    first = observer.action("message.received", target=broker)["data"]["messages"][0]
    observed = observer.action("message.received", target=broker, id=first["id"])["data"]["message"]
    assert not observed["fetched"], observed
    general = deliver(2, "disconnect", True)
    fetched = observer.action("message.received", target=broker, id=first["id"])["data"]["message"]
    assert fetched["status"] == "acknowledged" and fetched["fetched"], fetched
    assert "fetched: yes" in cli("msg", broker, "--received", first["id"])
    assert general["mcp"] == check(False, False), general
    # A matching --session label from a process outside the harness cannot register.
    other = Client("--session", broker)
    try:
        other.request("tools/list")
        check(False, False)
        deliver(3, "offline", False)
    finally:
        other.close()
finally:
    observer.close()
    cli("end", broker)
