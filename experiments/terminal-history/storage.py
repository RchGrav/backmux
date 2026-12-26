"""Measure sealed Pinot v8 recordings made through the selected Backmux executable."""
import csv
import os
from pathlib import Path
from random import Random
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
    rng = Random(12345)
    control = bytearray()
    while len(control) < 3072:
        glyph = rng.randrange(33, 127)
        if not control or glyph != control[-1]:
            control.extend((13, glyph))
    yield "plain_random", bytes(control)
    yield "screen_random", b"\x1b[1;1H" + control


def measure(name, payload, home):
    env = dict(HOME=str(home), PATH=os.environ["PATH"], TERM="xterm-256color")

    def run(*args):
        return subprocess.check_output([BIN, *args], env=env, timeout=30)

    source = home / "input"
    source.write_bytes(payload)
    setup = "import tty; tty.setraw(1); " if b"\n" in payload else ""
    run("detach", "--name", name, "--size", str(COLS), str(ROWS), "--",
        sys.executable, "-c", setup + "import sys; sys.stdout.buffer.write(open(sys.argv[1],'rb').read())",
        str(source))
    assert run("wait", name, "--exit", "--timeout", "15000").strip() == b"0"
    store = home / ".local/state/backmux"
    pinot_dir, = store.glob("*.pinot")
    assert pinot_dir.is_dir(), f"expected .pinot dir: {pinot_dir}"
    for suffix in (".th6", ".th6.tail", ".th6.closing", ".runs.gap", ".pinot.gap"):
        assert not pinot_dir.with_suffix(suffix).exists(), suffix
    chunks = sorted(f for f in pinot_dir.rglob("*_*") if f.is_file())
    assert chunks, f"no PNCH008 chunks in {pinot_dir}"
    total_chunk_bytes = 0
    for c in chunks:
        data = c.read_bytes()
        assert data[:7] == b"PNCH008", f"bad magic in {c}: {data[:8]!r}"
        total_chunk_bytes += len(data)
    runs_bytes = pinot_dir.with_suffix(".runs").read_bytes()
    assert runs_bytes.startswith(b"THRUN006"), name
    log_bytes = pinot_dir.with_suffix(".log").stat().st_size
    out_path = pinot_dir.with_suffix(".output")
    index_bytes = out_path.stat().st_size if out_path.exists() else 0
    writer.writerow([name, len(payload), len(chunks), total_chunk_bytes, len(runs_bytes), log_bytes, index_bytes])


if __name__ == "__main__":
    if os.geteuid() == 0:
        raise RuntimeError("Use an unprivileged test account")
    print(subprocess.check_output([BIN, "--version"], text=True).strip(), file=sys.stderr)
    writer = csv.writer(sys.stdout, lineterminator="\n")
    writer.writerow("case PTY PNCH008_chunks stored_pinot stored_runs separate_log separate_output".split())
    for case, data in fixtures():
        with tempfile.TemporaryDirectory() as directory:
            measure(case, data, Path(directory))
