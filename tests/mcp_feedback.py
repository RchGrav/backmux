"""Observe the live display from a second PTY, including intermediate drag frames."""
import os
from pathlib import Path
import subprocess

from mcp_capture import capture, pixel_reader
from mcp_driver import Client, binary, cli


def shown(pattern, regex=False):
    cli("wait", "host", "--regex" if regex else "--match", pattern, "--timeout", "4s")


def border():
    # Default rulers and scale 1 place the terminal at (34,42).
    pixel = pixel_reader(capture("host", "--scale", "1"))
    assert pixel(35, 90) == (132, 35, 37)
    assert any(pixel(200, y) == (255, 59, 48) for y in range(42, 58))


def direct():
    server = Client()
    try:
        server.tool("screenshot", argv=["inner"])
        assert server.image()
        server.tool("send", argv=["inner", "--mouse", "move,12,8"])
        assert not server.error
        shown("╶┤d├╴")
        border()
    finally:
        server.close()
    cli("send", "inner", "--mouse", "click,12,8")
    shown("╺┫d┣╸")
    cli("send", "inner", "--mouse", "press,12,8", "--mouse", "drag,25,8",
        "--mouse", "release,25,8")
    shown("╶┤q├╴")
    actual = (Path.home() / "received").read_bytes()
    expected = (b"\x1b[<35;13;9M\x1b[<0;13;9M\x1b[<0;13;9m"
                b"\x1b[<0;13;9M\x1b[<32;26;9M\x1b[<0;26;9m")
    assert actual == expected, actual


def console():
    cli("send", "--mux", "--mouse", "move,15,9")
    shown("╶┤g├╴")
    assert "abcdefghijklmnopqrstuvw" in cli("screenshot", "--mux", "--text")
    cli("send", "--mux", "--mouse", "click,18,9")
    shown("╺┫j┣╸")
    border()
    cli("open", "--name", "second", "--", "/bin/sh")
    shown(r"^ {49}┃", regex=True)
    with subprocess.Popen([binary, "send", "--mux", "--mouse", "drag,49,9,24,9"]) as drag:
        shown("╺┫┃┣╸")
        shown(r"^ {32,40}┃", regex=True)
        assert drag.wait(timeout=5) == 0
    shown(r"^ {24}┃", regex=True)
    # Releasing over the status bar must end the drag before the next action.
    cli("send", "--mux", "--mouse", "drag,24,9,42,26")
    cli("send", "--mux", "--mouse", "move,10,9")
    shown("╶┤b├╴")


cli("config", "set", "slide", "on")
cli("-dt", "--name", "host", "--size", "100", "27", "--", binary, "shell", "--name", "inner",
    "/bin/sh", "-c", r"""stty raw -echo
printf '\033[?1003h\033[?1006h\033[9;10Habcdefghijklmnopqrstuvw\033[2;1HReady'
exec cat >"$HOME/received" """)
shown("Ready")
if os.getenv("BACKMUX_CONSOLE_TRANSPORT") != "fifo":
    direct()
console()
