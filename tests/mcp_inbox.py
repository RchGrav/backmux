"""Exercise the same outside sender from the host, CLI and operation stream."""
from pathlib import Path

from mcp_driver import Client, binary, cli

responder = r'''
echo READY
while IFS= read -r line; do
  case "$line" in
    "[msg from "*)
        name=${line#*from }
        name=${name%% *}
        text=${line#*] }
        "$1" msg "$name" "answer $text" && echo "DONE $text"
        ;;
  esac
done
'''


def check(host):
    def send(word):
        reply = host.action("message.send", target="responder", text=word)
        cli("wait", "responder", "--match", f"DONE {word}", "--timeout", "5000")
        return reply["data"]["delivery"]

    def event(job, cursor):
        read = host.action("operation.read", id=job, cursor=cursor, limit=1, wait_ms=5000)
        events = read["data"]["events"]
        assert len(events) == 1, read
        return events[0], read["cursor"]

    def monitor():
        job = host.action("message.monitor", expect="accepted")["data"]["id"]
        started, cursor = event(job, "1")
        assert started == {"phase": "monitoring", "inbox": result["inbox"]}, started
        return job, cursor

    def cancel(job):
        host.action("operation.cancel", id=job)
        end = host.follow(job)
        assert end["status"] == "cancelled", end

    missing = host.action("inbox.read", expect="error")
    assert missing["error"]["code"] == "not_found", missing
    sent = send("first")
    assert "answer first" in cli("inbox")
    result = host.action("inbox.read")["data"]
    assert result["messages"][0]["text"] == "answer first", result
    assert result["inbox"] == sent["reply_inbox"], sent
    assert result["stdout"].strip() == cli("inbox"), result
    assert result["count"] == 1 and result["messages"][0]["timestamp"] > 0, result

    send("second")
    job, cursor = monitor()
    reply, cursor = event(job, cursor)
    assert reply["message"]["text"] == "answer second", reply
    assert reply["stream"] == "stdout" and "answer second" in reply["text"], reply
    send("third")
    reply, cursor = event(job, cursor)
    assert reply["message"]["text"] == "answer third", reply
    cancel(job)

    send("fourth")
    job, cursor = monitor()
    reply, cursor = event(job, cursor)
    assert reply["message"]["text"] == "answer fourth", reply
    cancel(job)
    seen = Path.home() / ".local/state/backmux/inbox" / (result["inbox"] + ".seen")
    saved = seen.rename(seen.with_suffix(".saved"))
    seen.mkdir()
    try:
        failure = host.action("inbox.read", expect="error")
        assert failure["error"]["code"] == "mark_failed", failure
        assert failure["data"]["count"] == 4, failure
    finally:
        seen.rmdir()
        saved.rename(seen)

    token = "inbox-test-credential"
    send(token)
    cli("vault", "create", "reply-test", input=token)
    try:
        job, cursor = monitor()
        reply, cursor = event(job, cursor)
        assert token not in str(reply) and "[secret:reply-test]" in reply["message"]["text"]
        cancel(job)
        listing = host.action("inbox.read")["data"]
        assert token not in str(listing) and "[secret:reply-test]" in listing["stdout"]
    finally:
        cli("vault", "delete", "reply-test")



client = Client("--control")
try:
    cli("detach", "--name", "responder", "--", "sh", "-c", responder, "sh", binary)
    cli("wait", "responder", "--match", "READY", "--timeout", "5000")
    check(client)
finally:
    client.close()
    cli("end", "responder")
