"""Check message delivery through both MCP interfaces in an isolated store."""
import json

from mcp_driver import Client, cli


def check_tools(client, *, control):
    tools = client.request("tools/list")["result"]["tools"]
    for name, action in (("backmux_msg", "message.send"), ("backmux_delegate", "agent.delegate")):
        tool = next(t for t in tools if t["name"] == name)
        assert tool == json.loads(client.tool("backmux_describe", target=name))
        desc = json.loads(client.tool("backmux_describe", target="backmux", action=action))
        assert tool["inputSchema"] == desc["inputSchema"]
        if action == "agent.delegate":
            for key in ("cwd", "host"):
                assert (key in tool["inputSchema"]["properties"]) == control
    for args in (dict(message="", harness="agy"), dict(message="  ", harness="agy"),
                 dict(message="test", harness=False), dict(message="test", harness=""),
                 dict(message="test", harness="agy", extra=True), dict(message="test", cwd="/"),
                 dict(message="test", harness="agy", cwd="bad\x00input")):
        args["agent"] = "invalid-task"
        result = client.request("tools/call", name="backmux_delegate", arguments=args)
        assert result["error"]["code"] == -32602, result
        client.invalid(action="agent.delegate", arguments=args, background=True)
    for arg in ("as", "from", "unknown"):
        args = {"target": "invalid-task", "text": "test", arg: "sender"}
        result = client.request("tools/call", name="backmux_msg", arguments=args)
        assert result["error"]["code"] == -32602, result
        client.invalid(action="message.send", arguments=args)
    assert "invalid-task" not in cli("list", "all")
    for message_id in ("abc", "ABCDEF", "nogood"):
        client.invalid(action="message.received", arguments=dict(target="invalid-task", id=message_id))
    failure = client.action("message.send", target="invalid-task", text="test", expect="error")
    assert failure["error"]["phase"] == "message.send", failure


def collaboration(client):
    restricted = Client("--broker")
    try:
        check_tools(restricted, control=False)
    finally:
        restricted.close()
    check_tools(client, control=True)


def messages(client, broker):
    text = "--as\nline two 🚀\r\n"
    sent = client.action("message.send", target=broker, text=text)["data"]["delivery"]
    assert sent["status"] in ("sent", "queued"), sent
    assert len(sent["id"]) == 6
    received = client.action("message.received", target=broker, id=sent["id"])["data"]["stdout"]
    assert received.split("\n\n", 1)[1] == text + "\n", repr(received)
    handle = client.action("agent.delegate", agent="reviewer", message="second task",
                           expect="accepted", background=True)["data"]["id"]
    result = client.follow(handle)
    assert result["status"] == "ok", result
    assert "broker" not in result["data"], result
    second = result["data"]["delivery"]
    assert second["status"] in ("sent", "queued") and second["id"] != sent["id"], result
    assert cli("msg", "--received", second["id"], broker).endswith("\n\nsecond task")
    legacy = json.loads(client.tool("backmux_msg", target=broker, text="third task"))
    assert legacy["status"] in ("sent", "queued") and len(legacy["id"]) == 6
    assert cli("msg", "--received", legacy["id"], broker).endswith("\n\nthird task")
