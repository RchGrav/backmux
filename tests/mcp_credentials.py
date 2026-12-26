"""Check credential changes on existing MCP clients and ACP attachments."""
import json
from pathlib import Path

from mcp_driver import Client, cli


def credentials(client):
    formatted_frames(client)
    action = client.action
    secret = "test-only-credential"
    cli("vault", "create", "demo", input=secret)
    masked = Client("--control")
    try:
        desc = json.loads(masked.tool("backmux_describe", target="backmux", action="credentials.list"))["description"]
        assert "confirm with the user" in desc and "last five characters" in desc
        assert desc in masked.tool("backmux_catalog", group="access")
        listing = masked.action("credentials.list")["data"]
        assert listing == action("credentials.list")["data"]
        assert "demo" in listing["names"]
        assert listing["masked"]["demo"] == "*" * (len(secret) - 5) + secret[-5:]
        assert secret not in json.dumps(listing)
        images = []
        for key, value in [("credentials", "demo"), ("env", "*" * len(secret))]:
            target = masked.action("process.launch", mode="pty", cols=60, rows=15,
                                   argv=["sh", "-c", 'echo "$TOKEN"; echo READY; exec cat'],
                                   **{key: {"TOKEN": value}})["data"]["target"]
            masked.action("wait", target=target, when=dict(match="READY", timeout_ms=3000))
            assert masked.action("screenshot", target=target, format="json")["data"]["lines"][0] == "*" * len(secret)
            masked.action("screenshot", target=target, format="png", no_footer=True)
            images.append(masked.image())
            masked.action("process.end", target=target)
            page = action("logs.search", target=target)
            assert secret not in json.dumps(page) and "READY" in json.dumps(page), page
            # The first client opened before this vault existed.
            run = action("record.runs", target=target)["data"]["runs"][0]
            elapsed = int(run["duration_ns"]) // 1_000_000
            observed = action("recording.screenshot", target=target, run=1, at_ms=elapsed)
            expected_rec = "[secret:demo]" if key == "credentials" else "*" * len(secret)
            assert observed["data"]["lines"][0] == expected_rec, observed
            assert secret not in json.dumps(observed)
        assert images[0] == images[1]
    finally:
        masked.close()
        cli("vault", "delete", "demo")


def attached_session(client, broker):
    action = client.action
    previous = "previous-example-test-token"
    current = "rotated-example-test-token"

    def prompt(text):
        handle = action("agent.prompt", broker=broker, text=text, expect="accepted")["data"]["id"]
        return handle, client.follow(handle)

    handle, result = prompt(f"{previous} {current}")
    assert previous in result["data"]["text"] and current in result["data"]["text"]
    try:
        for value in [previous, current]:
            cli("vault", "create" if value == previous else "update", "example", input=value)
            saved = json.dumps(action("agent.events", broker=broker))
            assert value not in saved and "[secret:example]" in saved
            stale = action("operation.read", id=handle, expect="error")
            assert stale["error"]["code"] == "vault_changed"
            assert stale["data"]["state"] == "completed" and value not in json.dumps(stale)
            done = action("operation.cancel", id=handle)["data"]
            assert not done["cancel_requested"] and done["state"] == "completed"
            assert done["output_error"]["code"] == "vault_changed" and value not in json.dumps(done)
            assert "result" not in done and "events" not in done
            assert "example" in action("credentials.list")["data"]["names"]
            _, live = prompt(value)
            assert value not in json.dumps(live)
            assert "[secret:example]" in live["data"]["text"]
        # The fake harness sends the reply prefix and the input in separate updates.
        cli("vault", "update", "example", input="reply to streamed-test")
        _, live = prompt("streamed-test")
        assert "reply to streamed-test" not in live["data"]["text"]
    finally:
        cli("vault", "delete", "example")
    assert "example" not in action("credentials.list")["data"]["names"]


def formatted_frames(client):
    secret = 'demo-"quoted"-secret'
    images = []
    targets = []
    try:
        # Neither launch requests a credential. A later vault write must
        # cover captures of a value already visible on a running screen.
        for index, value in enumerate([secret, "*" * len(secret)]):
            target = f"wrapped{index}"
            cli("detach", "--name", target, "--size", "12", "8", "--",
                "sh", "-c", 'echo "$1"; echo READY; exec cat', "sh", value)
            targets.append(target)
            cli("wait", target, "--match", "READY", "--timeout", "5000")
        cli("vault", "create", "quoted", input=secret)
        for target in targets:
            lines = json.loads(cli("screenshot", target, "--json"))["lines"]
            assert lines[:2] == ["*" * 12, "*" * (len(secret) - 12)], lines
            ruler = cli("screenshot", target, "--ruler")
            assert all(f"{i}|{line}" in ruler for i, line in enumerate(lines[:2])), ruler
            path = Path.home() / f"{target}.png"
            cli("screenshot", target, "--image", str(path), "--scale", "1", "--no-footer")
            images.append(path.read_bytes())
            client.action("screenshot", target=target, format="png", scale=1, no_footer=True)
            assert client.image() == images[-1]
        assert images[0] == images[1]
        assert "[secret:quoted]" in cli("screenshot", targets[0])
    finally:
        for target in targets:
            cli("end", target)
        if len(targets) == 2:
            cli("vault", "delete", "quoted")
