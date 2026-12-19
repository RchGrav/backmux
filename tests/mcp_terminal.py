"""Check the broker counters, delivery evidence and native frame for the same terminal."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tty


def program():
    tty.setraw(0)
    with open(sys.argv[2], "wb", buffering=0) as log:
        os.write(1, b"READY\r\n")
        data = b""
        while True:
            chunk = os.read(0, 512)
            if not chunk:
                return 2
            log.write(chunk)
            data += chunk
            while b"\r" in data:
                word, data = data.split(b"\r", 1)
                if word == b"first":
                    os.chdir(Path(sys.argv[2]).parent)
                    os.write(1, b"first confirmation!\r\n")
                elif word == b"second":
                    os.write(1, b"next step\r\n")
                elif word == b"armed":
                    os.write(1, b"waiting for cancellation\r\n")
                elif word == b"switch":
                    os.write(1, b"\x1b[?1049h\x1b[2J\x1b[Halternate frame\x1b[?1049lprimary frame\r\n")
                elif word == b"done":
                    os.write(1, b"final marker\r\n")
                    return 7
                else:
                    os.write(1, b"unexpected: " + word + b"\r\n")


if sys.argv[1] == "fixture":
    sys.exit(program())

from mcp_driver import Client, binary, cli


def enter(text):
    return [{"text": text}, {"key": "Enter"}]


def check_png(image, target):
    raw = subprocess.check_output([binary, "screenshot", target, "--image", "-", "--scale", "1"], timeout=10)
    assert image == raw, "The native command and application returned different PNGs."


def exercise(host):
    received = Path.home() / "received.bin"
    name = "sequence"
    target = cli("detach", "--name", name, "--size", "64", "15", "--",
                 sys.executable, str(Path(__file__).resolve()), "fixture", str(received))
    cli("wait", target, "--match", "READY", "--timeout", "5s")
    assert host.action("screenshot", target=name)["data"]["output_seq"] == 7
    bad = host.action("send", target=name, events=[{"text": "wrong"}, {"key": "Unknown_Key"}], expect="error")
    assert bad["data"]["delivery"] == "undelivered", bad
    invalid = host.action("step", target=name, events=enter("wrong"), when={"regex": "["}, expect="error")
    assert invalid["data"]["delivery"] == "undelivered" and invalid["error"]["phase"] == "validate"
    first = host.action("step", target=name, events=enter("first"),
                        when={"match": "first confirmation!", "timeout_ms": 5000},
                        observe={"format": "png", "scale": 1})["data"]
    assert (first["target"], first["delivery"], first["condition"]) == (target, "sent", "match")
    assert (first["before_seq"], first["after_seq"], first["output_seq"]) == (7, 28, 28), first
    png = host.image()
    record = host.action("process.inspect", target=name)["data"]["record"]
    native = json.loads(cli("inspect", target))[0]
    assert record["terminal"]["cwd"] == native["terminal"]["cwd"] == str(received.parent.resolve())
    check_png(png, target)
    assert first["execution"] == host.action("process.observe", target=target)["data"]["execution"]
    second = host.action("step", target=name, events=enter("second"), expect="timeout",
                         when={"match": "absent", "timeout_ms": 500},
                         observe={"format": "json"})
    data = second["data"]
    assert data["delivery"] == "sent" and second["error"]["phase"] == "wait"
    assert (data["before_seq"], data["after_seq"], data["output_seq"]) == (28, 39, 39), second
    assert data["lines"][2] == "next step" and received.read_bytes() == b"first\rsecond\r"
    hit = host.action("wait", target=name, when={"regex": "next [a-z]+", "since": 28})["data"]
    assert hit["condition"] == "match" and hit["after_seq"] == 39

    mixed = host.action("step", target=name, events=[{"text": "ar"}, {"mouse": "click", "col": 0, "row": 0}],
                        expect="partial")
    assert mixed["data"]["delivery"] == "partial" and mixed["error"]["cli_status"] == 9, mixed
    op = host.action("step", target=name, events=enter("med"), background=True, expect="accepted",
                     when={"match": "impossible", "timeout_ms": 60000})["data"]["id"]
    cli("wait", target, "--match", "waiting for cancellation", "--timeout", "5s")
    host.action("operation.cancel", id=op)
    result = host.follow(op)
    assert result["status"] == "cancelled" and result["data"]["delivery"] == "sent", result
    host.action("resize", target=name, cols=56, rows=12)
    alt = host.action("step", target=name, events=enter("switch"),
                      when={"match": "primary frame", "timeout_ms": 5000},
                      observe={"format": "text", "last_alt": True})["data"]
    assert "alternate frame" in alt["text"] and alt["cols"] == 56 and alt["rows"] == 12, alt
    done = host.action("step", target=name, events=enter("done"), when={"exit": True, "timeout_ms": 5000},
                       observe={"format": "png", "scale": 1})["data"]
    assert done["exit_code"] == 7 and done["condition"] == "exit" and not done["running"], done
    check_png(host.image(), target)
    assert done["execution"] == first["execution"]
    assert received.read_bytes() == b"first\rsecond\rarmed\rswitch\rdone\r"
    final = host.action("wait", target=name, when={"match": "final marker"})["data"]
    assert final["condition"] == "match" and final["after_seq"] == done["output_seq"]
    missed = host.action("wait", target=name, expect="error", when={"match": "final marker", "since": final["after_seq"]})
    assert missed["error"]["cli_status"] == 8, missed
    latest = host.action("screenshot", target=target, last_alt=True, format="json")["data"]
    assert latest["lines"] == json.loads(cli("screenshot", target, "--last-alt", "--json"))["lines"]


def list_width(host):
    target = cli("detach", "--name", "ledger", "--size", "110", "12", "--", "sh", "-c",
                 '"$1" list sequence; echo list-ready; read -r line', "sh", binary)
    cli("wait", target, "--match", "list-ready", "--timeout", "5s")
    lines = host.action("screenshot", target=target, format="json")["data"]["lines"]
    cli("send", target, "--enter")
    cli("wait", target, "--exit", "--timeout", "5s")
    assert lines[0].endswith("NAME") and lines[1].endswith("sequence") and lines[2] == "list-ready", lines


def soft_wraps(host):
    target = cli("detach", "--name", "wrapped", "--size", "20", "10", "--", "sh", "-c",
                 r"""printf '0123456789abcdefNEEDLEword\n123456789012345 abc def\n'; read -r line""")
    for running in (True, False):
        if not running:
            cli("send", target, "--enter")
            cli("wait", target, "--exit", "--timeout", "5s")
        cli("wait", target, "--match", "NEEDLEword", "--timeout", "5s")
        hit = host.action("wait", target=target, when={"regex": "abc d[e]f", "timeout_ms": 5000})
        assert hit["data"]["condition"] == "match", hit
        frame = host.action("screenshot", target=target, format="json")["data"]
        assert frame["running"] == running and frame["lines"][1:4] == ["LEword", "123456789012345 abc", "def"]
    missed = host.action("wait", target=target, when={"match": "word123"}, expect="error")
    assert missed["error"]["cli_status"] == 8


def concurrent_captures():
    secret = "temporary-test-credential"
    target = cli("detach", "--name", "private", "--size", "32", "8", "--", "sh", "-c",
                 r"""printf '\033]2;%s\007line-prefix %s\nREADY\n' "$1" "$1"; exec cat""", "sh", secret)
    cli("wait", target, "--match", "READY", "--timeout", "5s")
    host = Client("--broker")
    try:
        unmasked = host.action("screenshot", target=target, format="json")["data"]
        assert unmasked["title"] == secret and secret in "".join(unmasked["lines"])
        prior = subprocess.check_output([binary, "screenshot", target, "--image", "-", "--scale", "1"], timeout=10)
        cli("vault", "create", "frame-test", input=secret)
        current = host.action("screenshot", target=target, format="json")["data"]
        assert secret not in current["title"] and secret not in "".join(current["lines"]), current
        assert current["output_seq"] == unmasked["output_seq"]
        # Concurrent first PNG renders in this host also initialize the checksum table.
        handles = [host.action("screenshot", target=target, format="png", scale=1, background=True,
                               expect="accepted")["data"]["id"] for _ in range(8)]
        reference = subprocess.check_output([binary, "screenshot", target, "--image", "-", "--scale", "1"], timeout=10)
        assert reference != prior
        for handle in handles:
            result = host.follow(handle)
            assert result["status"] == "ok" and host.image() == reference, result
        cli("vault", "delete", "frame-test")
    finally:
        host.close()
        cli("end", target)


control = Client("--control")
try:
    exercise(control)
    list_width(control)
    soft_wraps(control)
finally:
    control.close()

concurrent_captures()
