"""Check the exact keys delivered to a foreground CLI on a real PTY."""

import os
from pathlib import Path
import subprocess
import sys
import tempfile

receiver = r'''
import os, sys, tty
tty.setraw(0)
mode = sys.argv[1]
def draw(s):
    os.write(1, ("\x1b[2J\x1b[H" + s).encode())
bar = "─" * (47 if mode == "narrow" else 79)
if mode == "live":
    draw("READY\r\n▸ My next task (alt+m to send immediately)\r\n⣟ Running command...\r\n"
         + bar + "\r\n>\r\n" + bar + "\r\nGoal active (/goal pause)\r\nesc to cancel")
else:
    draw("READY")
data = b""
end_marker = b"] \xe2\x94\x80\xe2\x94\x80\xe2\x94\x80" if mode == "draft" else b"\r"
while not data.endswith(end_marker):
    data += os.read(0, 1)
text = data.decode().strip()
assert text.startswith("[msg from ") and "PROBE ─── [end msg from " in text and text.endswith("] ───"), text
if mode == "burst":
    draw("FIRST ACCEPTED")
    data = b""
    while not data.endswith(b"\r"):
        data += os.read(0, 1)
    prior = text
    text = data.decode().strip()
    assert "PROBE" in text, text
if mode == "idle":
    draw("ACCEPTED\r\n> " + text)
else:
    earlier = "▸ My next task\r\n" if mode in ("mixed", "mixed-swarm", "live") else ""
    if mode == "burst":
        earlier = "▸ " + prior[:42] + "...\r\n"
    row = "▸ " + text[:42] + "... (alt+m to send immediately)"
    if mode == "live":
        row = "▸ " + text[:42] + "… (alt+m to send immediately)\r\n⠿ Reading file..."
    if mode == "narrow":
        row = "▸ " + text[:22] + "... (alt+m to sen…\r\n\r\n⣟ Running command..."
    if mode == "tip":
        row += ("\r\n⣾ Running command...\r\n"
                "└ Tip: Use /voice (or press f5) to record your prompt with your microphone.")
    if mode == "header-clipped":
        row = "▸ " + text[:22] + "…\r\n⠋ Reading file..."
    if mode == "transcript":
        row += "\r\nUnrelated response text\r\n⠿ Reading file..."
    composer = "> human draft" if mode == "composer-draft" else ">"
    if mode == "padding":
        composer = "\r\n" + composer + "\r\n\r\n"
    footer = "esc to cancel" if mode == "footer" else "Press up to edit queued messages"
    if mode == "live":
        footer = ("● Swarm(worker) Done · 95 posts · alt+s board · alt+x dismiss\r\n"
                  + bar + "\r\nGoal active (/goal pause)\r\n"
                  "esc to cancel                         auto · Gemini Carbon · high")
    if mode == "narrow":
        footer = "Goal paused (/goal resume)\r\n← for agents\r\n? for shortcuts       auto · high"
    frame = ("ACCEPTED\r\n" + earlier + row + "\r\n" + bar + "\r\n" + composer +
             "\r\n" + bar + "\r\n  " + footer)
    if mode in ("swarm", "mixed-swarm", "composer-draft"):
        frame += "\r\n● Swarm(3 agents) Done · 12 tools\r\n" + bar
    if mode == "task":
        frame += "\r\n● [12:34:56] background task running\r\n" + bar
    if mode == "stale":
        frame += "\r\nNew response\r\n" + bar + "\r\n>\r\n" + bar + "\r\nesc to cancel"
    draw(frame)
keys = b""
while not keys.endswith(b"!"):
    keys += os.read(0, 1)
    if keys == b"\x1bm":
        os.write(1, b"  STEERED")
draw("RESULT " + keys.hex() + " END")
os.read(0, 1)
'''

# Read exact user-input bytes through an attached client, then accept a message.
# Screen acknowledgements order each phase without readiness sleeps.
typing_receiver = r'''
import os, sys, tty
tty.setraw(0)
draft, key, clear = (bytes.fromhex(s) for s in sys.argv[1:])
def draw(s):
    os.write(1, ("\x1b[2J\x1b[H" + s).encode())
def read_exact(expected):
    data = b""
    while len(data) < len(expected):
        data += os.read(0, len(expected) - len(data))
    assert data == expected, (data, expected)
draw("READY")
read_exact(draft)
draw("DRAFT READ")
read_exact(key)
draw("KEY READ")
read_exact(clear)
data = b""
while not data.endswith(b"\r"):
    data += os.read(0, 1)
assert data.startswith(b"[msg from ") and b"PROBE" in data, data
draw("MESSAGE ACCEPTED")
os.read(0, 1)
'''

binary = Path(os.getenv("BACKMUX_TEST_BIN", "./backmux-test")).resolve()
with tempfile.TemporaryDirectory() as tmp:
    home = Path(tmp)
    (home / "run").mkdir(mode=0o700)
    env = dict(HOME=tmp, XDG_RUNTIME_DIR=str(home / "run"), XDG_STATE_HOME=str(home / ".local/state"),
               XDG_CONFIG_HOME=str(home / ".config"), TERM="xterm-256color",
               BACKMUX_TEST_SYSTEM_STATE_DIR=str(home / "system"),
               PATH=os.environ["PATH"])
    if "BACKMUX_CONSOLE_TRANSPORT" in os.environ:
        env["BACKMUX_CONSOLE_TRANSPORT"] = os.environ["BACKMUX_CONSOLE_TRANSPORT"]

    def cli(*args):
        result = subprocess.run([binary, *args], cwd=home, env=env, text=True,
                                capture_output=True, timeout=12)
        assert result.returncode == 0, (args, result.stderr)
        return result.stdout

    def expect(text):
        cli("wait", target, "--match", text, "--timeout", "4000")

    def finish(process):
        cli("end", process)
        # Wait for the holder to finish its screen snapshot before deleting the store.
        cli("wait", process, "--exit", "--timeout", "4000")

    cli("config", "set", "wizard", "skipped")
    modes = ("busy", "idle", "mixed", "draft", "swarm", "task", "padding",
             "footer", "composer-draft", "mixed-swarm", "stale", "burst",
             "live", "tip", "narrow", "header-clipped", "transcript")
    for program, mode in [("agy", mode) for mode in modes] + [("other", "busy")]:
        script = home / program
        script.write_text(receiver)
        cols = "48" if mode == "narrow" else "80"
        target = cli("detach", "--size", cols, "24", "--",
                     sys.executable, str(script), mode).strip()
        try:
            expect("READY")
            extra = ["--no-enter"] if mode == "draft" else []
            cli("msg", target, "PROBE", *extra)
            if mode == "burst":
                expect("FIRST ACCEPTED")
                cli("msg", target, "PROBE TWO")
            expect("ACCEPTED")
            steer = program == "agy" and mode in (
                "busy", "swarm", "task", "padding", "footer", "burst", "mixed",
                "mixed-swarm", "live", "tip", "narrow", "header-clipped",
            )
            if steer:
                expect("STEERED")
            # The screen match orders this sentinel after the broker redraw.
            cli("send", target, "!")
            expect("RESULT 1b6d21 END" if steer else "RESULT 21 END")
        finally:
            finish(target)
    script = home / "agy"
    script.write_text(typing_receiver)
    submissions = (b"\x1b[13u", b"\x1b[13;1u", b"\x1b[13;1:1u",
                   b"\x1b[13;:1u", b"\x1b[27;1;13~")
    protected = (b"\x1b[13;2u", b"\x1b[13;1:3u", b"\x1bm")
    cases = [(b"draft", key, b"") for key in submissions]
    cases += [(b"draft", key, b"\r") for key in protected]
    cases += [(b"", key, b"") for key in (b"\x1bm", b"\x1bs", b"\x1bx", b"\x1b[13;1:3u")]
    for draft, key, clear in cases:
        target = cli("detach", "--size", "80", "24", "--", sys.executable,
                     str(script), draft.hex(), key.hex(), clear.hex()).strip()
        view = None
        try:
            expect("READY" if draft else "DRAFT READ")
            view = cli("detach", "--size", "80", "24", "--", str(binary), "attach", target).strip()
            cli("wait", view, "--match", "READY" if draft else "DRAFT READ", "--timeout", "4000")
            queued = home / ".local/state/backmux/console" / (target + ".queued")
            if draft:
                cli("send", view, "--text", draft.decode())
                expect("DRAFT READ")
                cli("msg", target, "PROBE")
                # The receipt precedes badge persistence; a broker request
                # orders this assertion after the delivery pump finishes.
                expect("DRAFT READ")
                assert queued.exists(), (key, "draft must hold incoming message")
            cli("send", view, "--text", key.decode())
            if clear:
                expect("KEY READ")
                assert queued.exists(), (key, "shortcut/release must preserve draft")
                cli("send", view, "--text", clear.decode())
            if not draft:
                expect("KEY READ")
                cli("msg", target, "PROBE")
            expect("MESSAGE ACCEPTED")
            assert not queued.exists(), (key, "message must not wait for 180s hold")
        finally:
            if view:
                finish(view)
            finish(target)
print("Antigravity terminal message delivery passed")
