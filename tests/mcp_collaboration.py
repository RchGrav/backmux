"""Check message delivery through both MCP interfaces in an isolated store."""
import fcntl
import json
from pathlib import Path
import signal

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
    for args in (dict(targets=[]), dict(targets=["a", "a"]), dict(targets=["a", " "]),
                 dict(targets=["a", "--help"]), dict(targets=["a"], cc=["a"]),
                 dict(targets=["a"], target="b"), dict(target="b", cc=["a"]),
                 dict(targets=["a"], channel="bad channel")):
        client.invalid(action="message.send", arguments=dict(text="test", **args))
    assert "invalid-task" not in cli("list", "all")
    for message_id in ("abc", "ABCDEF", "nogood"):
        client.invalid(action="message.received", arguments=dict(target="invalid-task", id=message_id))
    failure = client.action("message.send", target="invalid-task", text="test", expect="error")
    assert failure["error"]["phase"] == "message.send", failure


def collaboration(client):
    broker = Client("--broker")
    try:
        check_tools(broker, control=True)
    finally:
        broker.close()
    check_tools(client, control=True)


def messages(client, broker):
    empty = client.action("message.received", target="reviewer")["data"]
    assert empty["process"] == broker and empty["messages"] == [] and empty["stdout"] == "", empty
    missing = client.action("message.received", target=broker, id="000000", expect="error")
    assert missing["error"]["code"] == "not_found" and missing["error"]["cli_status"] == 1, missing
    text = "--as\nline two 🚀\r\n"
    reply = client.action("message.send", target=broker, text=text)
    sent = reply["data"]["delivery"]
    direct = client.linked_action("message.send", reply, "message.received", "process")
    assert direct["data"]["message"]["text"] == text, direct
    assert sent["status"] in ("sent", "queued"), sent
    assert len(sent["id"]) == 6
    assert sent["process"] == broker and sent["store"] == empty["store"], sent
    listed = client.action("message.received", target="reviewer")
    row = listed["data"]["messages"][0]
    assert row["id"] == sent["id"] and row["timestamp"] > 0, row
    assert row["preview"] == "--as line two 🚀  " and not row["truncated"], row
    assert row["status"] in ("acknowledged", "queued", "sending") and not row["fetched"] and "text" not in row, row
    inbox = row["from"]
    assert inbox and inbox == sent["reply_inbox"], sent
    accepted = client.action("message.send", target=inbox, text="z" * 65536)
    assert accepted["data"]["delivery"] == {"status": "inbox", "reply_inbox": inbox}, accepted
    oversized = client.action("message.send", target=inbox, text="z" * 65537, expect="error")
    assert oversized["error"]["code"] == "message_too_large", oversized
    detail = client.linked_action("message.received", listed, "message.received", "process")["data"]
    assert detail["message"]["text"] == text and "preview" not in detail["message"], detail
    assert detail["store"] == empty["store"] and "execution" not in detail, detail
    received = detail["stdout"]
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

    # Even if one target fails, the other recipients keep their receipts.
    result = client.action("message.send", targets=["missing-receiver", broker], cc=[inbox],
                           channel="picker", text="review", expect="error")["data"]
    missing, sent, copied = result["deliveries"]
    assert result["failed"] == 1 and missing["status"] == "failed", result
    assert sent["process"] == broker and sent["role"] == "to", result
    assert copied["role"] == "cc" and copied["status"] == "inbox", result
    body = cli("msg", broker, "--received", sent["id"])
    assert f"[#picker | To: missing-receiver, {broker} | Cc: {inbox}] review" in body, body
    partial = json.loads(client.tool("backmux_msg", targets=[broker, "missing-receiver"], text="check"))
    assert client.error and partial["failed"] == 1 and partial["deliveries"][0]["id"], partial
    batch = json.loads(cli("msg", "--to", f"{broker},{inbox}", "--stdin", input="shared text\n"))
    assert batch["failed"] == 0 and len(batch["deliveries"]) == 2, batch
    assert cli("msg", broker, "--received", batch["deliveries"][0]["id"]).endswith("] shared text")


def stopped_history(client, broker):
    store = Path.home() / ".local/state/backmux"
    queue = store / f"{broker}.acp.queue"
    lock = store / f"{broker}.acp.queue.lock"
    assert not queue.exists()
    queue.mkdir()
    try:
        failure = client.action("message.received", target=broker, expect="error")
        assert failure["error"]["code"] == "history_read" and not failure["data"], failure
    finally:
        queue.rmdir()
    history = client.action("message.received", target=broker)["data"]["messages"]
    ids = {row["id"] for row in history}
    unused = next(f"{i:06x}" for i in range(len(ids) + 1) if f"{i:06x}" not in ids)
    secret = "example-test-token-12345"
    cli("vault", "create", "history-key", input=secret)
    text = "z" * 59 + "🚀" + secret
    with lock.open("a") as writer:
        fcntl.flock(writer, fcntl.LOCK_EX)
        entry = dict(id=unused, text=text, state="sending", ts_ms=1234567890000)
        queue.write_text(json.dumps(entry) + "\n")
        try:
            signal.alarm(10)
            data = client.action("message.received", target=broker)["data"]
            last = data["messages"][-1]
            assert last["preview"] == "z" * 59 and last["truncated"], last
            assert last["status"] == "sending" and last["timestamp"] == 1234567890, last
            assert data["stdout"].strip() == cli("msg", broker, "--received")
            detail = client.action("message.received", target=broker, id=entry["id"])["data"]
            assert secret not in json.dumps(detail) and secret not in json.dumps(data)
            assert detail["message"]["text"] == text.replace(secret, "[secret:history-key]"), detail
            assert data["messages"][0]["status"] == "acknowledged", data
        finally:
            signal.alarm(0)
            queue.unlink()
            cli("vault", "delete", "history-key")

    # Order cancellation between submission and the durable queue write.
    with lock.open("a") as writer:
        fcntl.flock(writer, fcntl.LOCK_EX)
        job = client.action("message.send", target=broker, text="offline task", background=True,
                            expect="accepted")["data"]["id"]
        event = client.action("operation.read", id=job, cursor="1", wait_ms=5000)
        assert event["data"]["events"] == [{"phase": "delivering"}], event
        requested = client.action("operation.cancel", id=job)["data"]
        assert requested["cancel_requested"] and requested["state"] == "running", requested
    result = client.follow(job)
    assert result["status"] == "ok", result
    delivery = result["data"]["delivery"]
    assert delivery["reason"] == "broker_unavailable" and delivery["position"] == 1, delivery
    assert delivery["status"] == "queued" and delivery["process"] == broker, delivery
    detail = client.action("message.received", target=broker, id=delivery["id"])["data"]
    assert detail["message"]["text"] == "offline task" and detail["message"]["status"] == "queued"
    queue.unlink()
