"""Compare synthetic PTY output with the two production recording files.

Run from the repository root. Set BACKMUX_TEST_BIN to select a build.
Only the screen chunk is expanded for the raw size column. The separate
span and logical text file is always reported as stored.
"""
import os
from pathlib import Path
import struct
import subprocess
import sys
import tempfile

BIN = os.environ.get("BACKMUX_TEST_BIN", "backmux")
COLS, ROWS = 80, 16


def fixtures():
    yield "lines", b"".join(
        f"entry {n:04d} abcdefghijklmnopqrstuvwxyz 0123456789\r\n".encode()
        for n in range(128)
    )
    yield "plainspin", b"\r|\r/\r-\r\\" * 384
    yield "unchanged", b"\r|" * 1536
    yield "screenspin", b"\x1b[1;1H" + b"\r|\r/\r-\r\\" * 384
    for case in ("redraw", "dense"):
        data = bytearray()
        for beat in range(128):
            for row in range(ROWS):
                data.extend(f"\x1b[{row + 1};1Hrow {row:02d} event {beat:04d} ".encode())
                t = beat if case == "dense" else 0
                data.extend(33 + (t * 17 + row * 23 + c * 13) % 90
                            for c in range(COLS - len("row 00 event 0000 ")))
        yield case, bytes(data)


def raw_size(data):
    assert data.startswith(b"THREC005")
    pos = 16
    size = len(data)
    while data[pos:pos + 4] == b"THK6":
        raw, codec, stored = struct.unpack_from("<IBI", data, pos + 23)
        assert codec in (0, 1, 2)
        size += raw - stored
        pos += 32 + stored
    assert pos <= len(data)
    return size


def text_indexes(data):
    """Count complete line and timeline index records in a THST v4 archive."""
    assert data[:10] == b"THST0001\x04\0"
    i, total = 32, 0
    while i < len(data):
        if data[i:i + 8] == b"THEND001":
            i += 32
            continue
        magic, kind, _, _, length = struct.unpack_from("<4sHHQQ", data, i)
        assert magic == b"THR1"
        if kind == 6 and data[i + 32] in (3, 4):
            total += 32 + length
        i += 32 + length
    assert i == len(data)
    return total


def measure(name, payload, home):
    env = dict(HOME=str(home), PATH=os.environ["PATH"], TERM="xterm-256color")

    def run(*args):
        return subprocess.check_output([BIN, *args], env=env, timeout=30)

    source = home / "input"
    source.write_bytes(payload)
    # Only the CRLF fixture needs newline expansion disabled.
    setup = "import tty; tty.setraw(1); " if b"\n" in payload else ""
    run("detach", "--name", name, "--size", str(COLS), str(ROWS), "--",
        sys.executable, "-c", setup + "import sys; sys.stdout.buffer.write(open(sys.argv[1],'rb').read())",
        str(source))
    assert run("wait", name, "--exit", "--timeout", "15000").strip() == b"0"
    store = home / ".local/state/backmux"
    screen, = store.glob("*.th5")
    archive = screen.with_suffix(".thst").read_bytes()
    spans = len(archive)
    data = screen.read_bytes()
    log = screen.with_suffix(".log").stat().st_size
    print(name, len(payload), raw_size(data), len(data), spans, len(data) + spans, log, text_indexes(archive))


if __name__ == "__main__":
    print("case PTY raw_th5 stored_th5 stored_thst combined stored_log line_index_subset")
    for case, data in fixtures():
        with tempfile.TemporaryDirectory() as directory:
            measure(case, data, Path(directory))
