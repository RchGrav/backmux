"""Measure sealed recordings made through the selected Backmux executable.

Run with BACKMUX_TEST_BIN set to the executable. Expand each THK6 chunk
with libzstd and include the entire run directory. Keep all framing and indexes in the total.
The output log and its index are separate from these two files.
"""
import ctypes as ct
from ctypes.util import find_library
import csv
import os
from pathlib import Path
from random import Random
import shutil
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
    # A nonperiodic control separates the cost of a single overwrite
    # from the savings when a short glyph sequence repeats.
    rng = Random(12345)
    control = bytearray()
    while len(control) < 3072:
        glyph = rng.randrange(33, 127)
        if not control or glyph != control[-1]:
            control.extend((13, glyph))
    yield "plain_random", bytes(control)
    yield "screen_random", b"\x1b[1;1H" + control
    for case in ("redraw", "dense"):
        data = bytearray()
        for beat in range(128):
            for row in range(ROWS):
                data.extend(f"\x1b[{row + 1};1Hrow {row:02d} event {beat:04d} ".encode())
                t = beat if case == "dense" else 0
                data.extend(33 + (t * 17 + row * 23 + c * 13) % 90
                            for c in range(COLS - len("row 00 event 0000 ")))
        yield case, bytes(data)


zstd = ct.CDLL(find_library("zstd") or "libzstd.so.1")
decode = zstd.ZSTD_decompress
decode.argtypes = [ct.c_void_p, ct.c_size_t, ct.c_char_p, ct.c_size_t]
decode.restype = ct.c_size_t


def expanded(codec, data, raw):
    if codec == 0:
        assert len(data) == raw
        return data
    else:
        assert codec == 1 and raw <= 64 * 1024 * 1024
        out = ct.create_string_buffer(raw)
        assert decode(out, raw, data, len(data)) == raw
    return out.raw


def raw_size(data):
    assert data.startswith(b"THREC006")
    chunks = 0
    pos = 16
    size = len(data)
    while data[pos:pos + 4] == b"THK6":
        raw, codec, stored = struct.unpack_from("<IBI", data, pos + 23)
        size += len(expanded(codec, data[pos+32:pos+32+stored], raw)) - stored
        chunks += 1
        pos += 32 + stored
    assert data[pos:pos+4] == data[-4:] == b"THIX"
    assert len(data) == pos + 20 + chunks * 18
    assert struct.unpack_from("<I", data, len(data) - 8)[0] == chunks
    return size, chunks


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
    screen, = store.glob("*.th6")
    for suffix in (".th6.tail", ".th6.closing", ".runs.gap", ".th6.gap"):
        assert not screen.with_suffix(suffix).exists(), suffix
    archive = screen.with_suffix(".runs").read_bytes()
    spans = len(archive)
    data = screen.read_bytes()
    log = screen.with_suffix(".log").stat().st_size
    output = screen.with_suffix(".output")
    index = output.stat().st_size if output.exists() else 0
    screen_raw, chunks = raw_size(data)
    assert archive.startswith(b"THRUN006") and spans == 69, (name, spans)
    raw = screen_raw + spans
    if name in ("plainspin", "unchanged", "screenspin", "plain_random", "screen_random"):
        assert chunks == 1
        if name in ("plainspin", "screenspin", "unchanged"):
            assert raw < len(payload), (name, raw, len(payload))
        steps = home / "expected"
        expected = bytes(part[0] for part in payload.split(b"\r")[1:])
        steps.write_bytes(expected if name != "unchanged" else b"|")
        if len(sys.argv) > 1:
            if shutil.which("node"):
                page = home / "spinner.html"
                run("manager", "export", name, "html", str(page), "1")
                subprocess.run(["node", Path(__file__).with_name("spin.js"), page, name, steps],
                               check=True, stdout=sys.stderr, timeout=60)
            else:
                print("HTML check skipped because Node.js is unavailable", file=sys.stderr)
            subprocess.run([sys.argv[1], "--spin", screen, steps], check=True, timeout=60)
    writer.writerow([name, len(payload), chunks, screen_raw, spans, raw,
                     round(raw / len(payload), 4), len(data), spans, len(data) + spans, log, index])


if __name__ == "__main__":
    if os.geteuid() == 0:
        raise RuntimeError("Use an unprivileged test account")
    if not __debug__:
        raise RuntimeError("Run Python without -O to enable verification")
    print(subprocess.check_output([BIN, "--version"], text=True).strip(), file=sys.stderr)
    writer = csv.writer(sys.stdout, lineterminator="\n")
    writer.writerow("case PTY THK6_chunks expanded_th6 run_bytes expanded_total raw_ratio stored_th6 stored_runs stored_total separate_log separate_output".split())
    for case, data in fixtures():
        with tempfile.TemporaryDirectory() as directory:
            measure(case, data, Path(directory))
