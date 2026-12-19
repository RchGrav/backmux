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
draw("READY")
data = b""
while not data.endswith(b"PROBE" if mode == "draft" else b"\r"):
    data += os.read(0, 1)
text = data.decode().strip()
assert text.startswith("[msg from ") and text.endswith("PROBE"), text
if mode == "idle":
    draw("ACCEPTED\r\n> " + text)
else:
    earlier = "▸ My next task\r\n" if mode == "mixed" else ""
    row = "▸ " + text[:42] + "... (alt+m to send immediately)"
    bar = "─" * 79
    draw("ACCEPTED\r\n" + earlier + row + "\r\n" + bar + "\r\n>\r\n" + bar +
         "\r\n  Press up to edit queued messages")
keys = b""
while not keys.endswith(b"!"):
    keys += os.read(0, 1)
    if keys == b"\x1bm":
        os.write(1, b"  STEERED")
draw("RESULT " + keys.hex() + " END")
os.read(0, 1)
'''

binary = Path(os.getenv("BACKMUX_TEST_BIN", "./backmux-test")).resolve()
with tempfile.TemporaryDirectory() as tmp:
    home = Path(tmp)
    env = dict(HOME=tmp, XDG_STATE_HOME=str(home / ".local/state"),
               XDG_CONFIG_HOME=str(home / ".config"), TERM="xterm-256color",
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

    cli("config", "set", "wizard", "skipped")
    for program, mode in (("agy", "busy"), ("agy", "idle"), ("agy", "mixed"),
                          ("agy", "draft"), ("other", "busy")):
        script = home / program
        script.write_text(receiver)
        target = cli("detach", "--size", "80", "24", "--",
                     sys.executable, str(script), mode).strip()
        try:
            expect("READY")
            extra = ["--no-enter"] if mode == "draft" else []
            cli("msg", target, "PROBE", *extra)
            expect("ACCEPTED")
            steer = program == "agy" and mode == "busy"
            if steer:
                expect("STEERED")
            # The screen match orders this sentinel after the broker redraw.
            cli("send", target, "!")
            expect("RESULT 1b6d21 END" if steer else "RESULT 21 END")
        finally:
            cli("end", target)
print("Antigravity terminal message delivery passed")
