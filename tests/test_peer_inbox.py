"""Two isolated process stores using real peer stdio and a local SSH stand-in."""

import json
import os
from pathlib import Path
import secrets
import socket
import subprocess
import tempfile

BIN = Path(os.environ.get("BACKMUX_TEST_BIN", "./backmux-test")).resolve()


def run(home, *args, check=True, stdin=None):
    env = dict(
        HOME=str(home),
        BACKMUX_ACTOR_HOME=str(home),
        PATH=f"{home.parent}/bin:{os.environ['PATH']}",
        SHELL="/bin/sh",
        TERM="xterm-256color",
    )
    p = subprocess.run(
        [BIN, *args], env=env, cwd=home, text=True, input=stdin, capture_output=True, timeout=20
    )
    if check:
        assert p.returncode == 0, (args, p.stdout, p.stderr)
    return p


def send(home, sender, target, text):
    requests = [
        dict(id=1, method="initialize", params={}),
        dict(method="notifications/initialized"),
        dict(
            id=2,
            method="tools/call",
            params=dict(name="backmux_msg", arguments=dict(target=target, text=text)),
        ),
    ]
    stdin = "".join(json.dumps(dict(jsonrpc="2.0", **req)) + "\n" for req in requests)
    response = run(home, "mcp", "--session", sender, "--broker", stdin=stdin)
    return json.loads(response.stdout.splitlines()[-1])


def exercise(base):
    desk, mac = base / "desktop", base / "studio"
    (base / "bin").mkdir()
    ssh = base / "bin/ssh"
    ssh.write_text("""#!/bin/sh
set -eu
if [ "$1" = "-T" ]; then shift 2; fi
case "$1" in desktop|studio) ;; *) exit 1 ;; esac
export HOME="$(dirname "$HOME")/$1"
export BACKMUX_ACTOR_HOME="$HOME"
cd "$HOME"
exec /bin/sh -c "$2"
""")
    ssh.chmod(0o700)
    for home in (desk, mac):
        (home / ".local/bin").mkdir(parents=True)
        (home / ".local/bin/backmux").symlink_to(BIN)
        run(home, "config", "set", "wizard", "skipped")
        run(home, "peer", "alias", home.name)
    run(desk, "peer", "join", "--ssh", "studio", "--caps", "messaging")
    run(mac, "peer", "join", "--ssh", "desktop", "--caps", "messaging")
    run(desk, "remote", "add", "mac", "--", "ssh", "studio")
    run(desk, "config", "set", "chat-name", "reader")
    run(desk, "config", "set", "bar-layout", "L:counters,chat,info,windows,zones;R:records")
    run(
        desk,
        "-dt",
        "--size",
        "120",
        "32",
        "--name",
        "term",
        "--",
        str(BIN),
        "shell",
        "--name",
        "inside",
        "/bin/sh",
    )
    run(desk, "wait", "term", "--match", "≡", "--timeout", "6000")
    store = desk / ".local/state/backmux"
    links = store / "links"
    links.mkdir(exist_ok=True)
    agent = base / "bin/gemini"
    agent.write_text("#!/bin/sh\nstty -echo\necho ready\nexec cat\n")
    agent.chmod(0o700)
    proc = run(mac, "-dt", "--name", "early_name", "--", str(agent)).stdout.strip()
    assert len(proc) == 12, proc
    listing = links / "mac.list"

    def publish(name):
        listing.write_text(
            f"pid {os.getpid()}\nmachine 1234567812345678\np {proc} tty 0 {name} codex sh\n"
        )

    publish("early_name")
    # An older receiver appended the raw ID under the peer alias directly
    # to history. Reading it should recover the name without rewriting it.
    legacy = store / "chat/old.log"
    legacy.write_text(f"1 < {proc}@studio 6869\n")
    old = json.loads(run(desk, "api", "chat.history", '{"peer":"early_name"}').stdout)["data"]["messages"]
    assert old[0]["from"] == "early_name@mac" and old[0]["address"] == proc + "@mac", old
    assert legacy.read_text() == f"1 < {proc}@studio 6869\n"
    legacy.unlink()
    run(desk, "send", "term", "-k", "C-Space", "-k", "c")
    run(desk, "wait", "term", "--match", "early_name@mac", "--timeout", "5000")
    run(desk, "send", "term", "--text", "early_name", "-k", "Enter")
    run(desk, "wait", "term", "--match", "-> early_name@mac", "--timeout", "5000")
    r = send(mac, proc, "reader@desktop", "first_inbox_note")
    assert not r.get("error") and not r["result"].get("isError"), r
    assert "inbox" in r["result"]["content"][0]["text"], r
    run(desk, "wait", "term", "--match", "first_inbox_note", "--timeout", "5000")
    run(mac, "rename", proc, "late_name")
    run(mac, "-dt", "--name", "early_name", "--", "/bin/sh")
    publish("late_name")
    r = send(mac, proc, "reader@desktop", "second_inbox_note")
    assert not r.get("error") and not r["result"].get("isError"), r
    run(desk, "wait", "term", "--match", "second_inbox_note", "--timeout", "5000")
    screen = run(desk, "screenshot", "term", "--text").stdout
    assert "late_name@mac" in screen and "first_inbox_note" in screen and proc not in screen, screen
    run(desk, "send", "term", "--text", "reply_to_original", "-k", "Enter")
    run(mac, "wait", proc, "--match", "reply_to_original", "--timeout", "5000")
    assert "reply_to_original" not in run(mac, "screenshot", "early_name", "--text").stdout
    retained = run(desk, "inbox", "reader").stdout
    assert retained.count("late_name@mac") == 2 and "second_inbox_note" in retained, retained
    assert proc not in retained, retained
    history = json.loads(run(desk, "api", "chat.history", '{"peer":"late_name"}').stdout)["data"][
        "messages"
    ]
    assert len(history) == 3 and all(row["address"] == proc + "@mac" for row in history), history
    run(desk, "-dt", "--name", "nearby", "--", str(agent))
    run(desk, "wait", "nearby", "--match", "ready", "--timeout", "5000")
    r = send(mac, proc, "nearby@desktop", "local_agent_input")
    assert not r.get("error") and not r["result"].get("isError"), r
    receipt = json.loads(r["result"]["content"][0]["text"])["receipt"]
    assert receipt["from"] == "late_name@studio", receipt
    assert receipt["sender_display_name"] == "late_name", receipt
    assert receipt["receipt"]["delivery"]["reply_inbox"] == "late_name@studio", receipt
    run(desk, "wait", "nearby", "--match", "local_agent_input", "--timeout", "5000")
    assert proc + "@mac" in run(desk, "screenshot", "nearby", "--text").stdout
    # Dotted peer aliases (e.g. studio.local) must keep authenticated sender identity
    # in broker.c rather than being stripped to anonymous when no SSH link maps them.
    listing.unlink()
    run(mac, "peer", "alias", "studio.local")
    run(desk, "peer", "join", "--ssh", "studio", "--caps", "messaging")
    r = send(mac, proc, "nearby@desktop", "dotted_alias_note")
    assert not r.get("error") and not r["result"].get("isError"), r
    run(desk, "wait", "nearby", "--match", "dotted_alias_note", "--timeout", "5000")
    assert "late_name@studio.local" in run(desk, "screenshot", "nearby", "--text").stdout
    run(mac, "peer", "alias", "studio")
    run(desk, "peer", "join", "--ssh", "studio", "--caps", "messaging")
    publish("late_name")
    expired = store / "inbox/expired_name.who"
    expired.write_text("operator uid 0\n")
    os.utime(expired, (1, 1))
    for target in ("unknown_name", "expired_name", "other@host"):
        r = send(mac, proc, target + "@desktop", "should_fail")
        assert r.get("error") or r["result"].get("isError"), r
        assert not (store / "chat" / (target + ".log")).exists()
    print("PASS peer inbox, rename, reply routing, display, missing and expired destinations")
    # Exercise the managed TLS receiver as well as the stdio receiver above.
    web = store / "web"
    web.mkdir(exist_ok=True)
    run(desk, "web", "password", stdin=secrets.token_hex(16) + "\n")
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        addr = "127.0.0.1:%d" % sock.getsockname()[1]
    (web / "config.json").write_text(
        json.dumps(
            dict(
                local_enabled=False,
                remote_enabled=True,
                proxy_enabled=False,
                https_addr=addr,
                self_signed=True,
            )
        )
    )
    try:
        run(desk, "web", "start")
        run(mac, "peer", "join", "--ssh", "desktop", "--caps", "messaging")
        r = send(mac, proc, ":user@desktop", "secure_peer_note")
        assert not r.get("error") and not r["result"].get("isError"), r
        receipt = json.loads(r["result"]["content"][0]["text"])
        assert receipt["transport"] == "wss", receipt
        run(desk, "wait", "term", "--match", "secure_peer_note", "--timeout", "5000")
        assert run(desk, "inbox", "reader").stdout.count("secure_peer_note") == 1
        print("PASS managed TLS peer delivery to :user")
    finally:
        run(desk, "web", "stop", check=False)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as tmp:
        base = Path(tmp)
        try:
            exercise(base)
        finally:
            for home in (base / "desktop", base / "studio"):
                if home.exists():
                    run(home, "purge", "all", check=False)
