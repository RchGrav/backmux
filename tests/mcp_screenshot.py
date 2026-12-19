"""Check the captured markers against the same unmarked screen in an isolated store."""
import os
from pathlib import Path
import struct
import subprocess
import zlib

from mcp_driver import Client, binary, cli


def pixel_reader(data):
    assert data.startswith(b"\x89PNG\r\n\x1a\n")
    width, height = struct.unpack(">II", data[16:24])
    pos, compressed = 8, bytearray()
    while pos < len(data):
        size, = struct.unpack_from(">I", data, pos)
        if data[pos+4:pos+8] == b"IDAT":
            compressed.extend(data[pos+8:pos+8+size])
        pos += size + 12
    raw = zlib.decompress(compressed)
    stride = 3 * width + 1
    assert len(raw) == stride * height
    assert set(raw[::stride]) == {1}, "Expected the PNG Sub filter"

    def pixel(x, y):
        start = y * stride + 1
        return tuple(sum(raw[start + c:start + 3 * (x + 1):3]) % 256 for c in range(3))
    return pixel


def capture(target, *flags):
    return subprocess.check_output([binary, "screenshot", target, "--image", "-", *flags], timeout=10)


def half(actual, original, color):
    expected = tuple((a + b + 1) // 2 for a, b in zip(original, color))
    assert actual == expected, (actual, expected, original, color)


def check(target, cursor=False):
    # Use an 80 x 24 screen at the default scale of two, including rulers.
    marked = pixel_reader(capture(target))
    bare = pixel_reader(capture(target, "--no-cursor-ring", "--no-mouse-marker"))
    x, y = 68 + 29 * 16, 84 + 4 * 32
    for dx, dy in [(-2, -2), (8, -8), (16, 16), (8, 33)]:
        half(marked(x + dx, y + dy), bare(x + dx, y + dy), (0, 229, 255))
    assert marked(x + 8, y + 16) == bare(x + 8, y + 16)
    if cursor:
        cx = 68 + 32 * 16 + 8
        half(marked(cx + 24, y + 16), bare(cx + 24, y + 16), (255, 59, 48))
        assert marked(cx, y + 16) == bare(cx, y + 16)


def check_agent(target):
    png = capture(target)
    text = subprocess.check_output([binary, "screenshot", target, "--text"], text=True)
    assert len(text.splitlines()) == 24
    assert all(len(row) == 80 for row in text.splitlines())
    footer = "MOUSE: col 29, row 4"
    shell = subprocess.run([binary, "screenshot", target], text=True, capture_output=True,
                           env=dict(os.environ, BACKMUX_TEST_HELP_READER="agent"), check=True)
    assert shell.stdout.startswith(text) and footer in shell.stdout.splitlines()[-1]
    path = Path(shell.stderr.strip().split("Image: ")[1])
    assert path.read_bytes() == png and path.stat().st_mode & 0o777 == 0o600
    for mode in [[], ["--control"], ["--broker"]]:
        host = Client(*mode)
        try:
            def invoke(flags):
                if mode:
                    return host.tool("backmux_call", target="backmux", args=["screenshot", target, *flags])
                return host.tool("screenshot", argv=[target, *flags])
            assert invoke([]) == shell.stdout
            assert host.image() == png
            assert invoke(["--text"]) == text and len(host.blocks) == 1
            if mode and target != "--mux":
                assert host.tool("screenshot", target=target) == shell.stdout
                assert host.image() == png
                assert host.tool("screenshot", target=target, format="text") == text
                data = host.action("screenshot", target=target)["data"]
                assert data["format"] == "png" and data["text"] == shell.stdout
                assert host.image() == png
                data = host.action("screenshot", target=target, format="json")["data"]
                assert data["lines"][4].endswith("agents") and len(host.blocks) == 1
        finally:
            host.close()


cli("-dt", "--name", "editor", "--size", "80", "24", "--", "sh", "-c",
    r"stty raw -echo; printf '\033[?1003h\033[?1006h\033[5;28Hagents\033[5;33H'; exec cat >/dev/null")
cli("wait", "editor", "--match", "agents", "--timeout", "5s")
cli("send", "editor", "--mouse", "move,29,4")
check("editor", cursor=True)
check_agent("editor")
cli("-dt", "--name", "host", "--size", "80", "24", "--", binary, "shell", "--name", "inner", "/bin/sh")
cli("wait", "host", "--match", "inner", "--timeout", "5s")
cli("send", "--mux", "--mouse", "move,29,4")
check("--mux")
