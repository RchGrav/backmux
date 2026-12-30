#!/usr/bin/env python3
"""Show consecutive retained weather samples on an isolated Backmux terminal.

After running the weather tests with BACKMUX_MOTION_DIR set, pass one or
more of their JSON files here. Each PNG is a native terminal screenshot.
"""
import argparse
import json
import os
from pathlib import Path
import re
import subprocess
from tempfile import TemporaryDirectory

ROOT = Path(__file__).resolve().parents[1]
BM = Path(os.environ.get("BACKMUX_TEST_BIN", ROOT / "backmux-test")).resolve()
RESET = "\033[0m"
COLOR = re.compile(r"\033\[[0-9;]+m")
READY = "Motion samples"


def bm(*args):
    return subprocess.check_output([BM, *args], timeout=15)


def caption(text, width, rgb):
    if not text.isprintable():
        raise ValueError("control character in caption")
    return f"\033[1;38;2;{rgb};48;2;30;37;48m{text[:width]:<{width}}{RESET}"


def sheet(name, frames, across):
    width = max(f["cols"] for f in frames)
    lines = []
    total = (width + 2) * across - 2
    lines.append(caption("  " + name.replace("-", " ").title(), total, "221;235;250"))
    first = frames[0]["ns"]
    for start in range(0, len(frames), across):
        group = frames[start:start + across]
        titles = []
        for i, f in enumerate(group, start + 1):
            ms = (f["ns"] - first) // 1_000_000
            titles.append(caption(f" {i:02d}   +{ms:04d} ms    {f['caption']}", width, "108;219;200"))
        lines.extend(["", "  ".join(titles)])
        for y in range(max(f["rows"] for f in group)):
            row = []
            for f in group:
                if y >= f["rows"]:
                    row.append(" " * width)
                    continue
                content = f["lines"][y]
                plain = COLOR.sub("", content)
                if len(plain) != f["cols"] or not plain.isprintable():
                    raise ValueError("invalid motion row")
                row.append(content + " " * (width - f["cols"]))
            lines.append("  ".join(row))
    return total, lines


def capture(root, stem, pages):
    # One PTY for all samples of a given size. The child prints the marker
    # last. Enter after capture advances to the next page.
    width = max(cols for cols, _ in pages)
    height = max(len(lines) for _, lines in pages) + 1
    directory = root / stem
    directory.mkdir()
    for index, (_, lines) in enumerate(pages):
        assert all(len(COLOR.sub("", line)) <= width for line in lines)
        seq = "".join(f"\033[{i};1H{line}" for i, line in enumerate(lines, 1))
        payload = f"\033[?25l\033[2J{seq}\033[{height};1H{READY} {index:03d}"
        (directory / f"{index:03d}").write_text(payload)
    program = 'stty -echo; for page in "$1"/*; do cat "$page"; read -r step || exit; done'
    who = bm("detach", "--size", str(width), str(height), "--", "/bin/sh", "-c",
             program, "show", str(directory)).strip().decode()
    for i, (_, lines) in enumerate(pages):
        if i:
            bm("send", who, "-k", "Enter")
        marker = f"{READY} {i:03d}"
        bm("wait", who, "--match", marker, "--timeout", "8000")
        filename = stem if len(pages) == 1 else f"{stem}-{i:02d}"
        png = root.parent / (filename + ".png")
        text = bm("screenshot", who, "--image", str(png), "--scale", "1", "--text").decode()
        actual = text.splitlines()
        assert marker in actual[-1], filename
        for y, line in enumerate(lines):
            assert actual[y].rstrip() == COLOR.sub("", line).rstrip(), (filename, y)
        print(png, flush=True)
    bm("send", who, "-k", "Enter")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("files", type=Path, nargs="+")
    parser.add_argument("--frames", action="store_true", help="also save one PNG per frame")
    args = parser.parse_args()
    with TemporaryDirectory() as home:
        os.environ.update(HOME=home, XDG_RUNTIME_DIR=home+"/run", XDG_STATE_HOME=home+"/state",
                          XDG_CONFIG_HOME=home+"/config", BACKMUX_TEST_SYSTEM_STATE_DIR=home+"/sys",
                          TERM="xterm-256color", SHELL="/bin/sh")
        for key in ("BACKMUX_ID", "BACKMUX_NAME", "BACKMUX_PARENT", "BACKMUX_BEHAVIOR_SIDECAR"):
            os.environ.pop(key, None)
        for subdir in ("run", "state", "config", "sys"):
            (Path(home) / subdir).mkdir(mode=0o700)
        try:
            for path in args.files:
                frames = json.loads(path.read_text())
                assert len(frames) >= 2
                assert all(a["ns"] <= b["ns"] for a, b in zip(frames, frames[1:])), path
                assert len({tuple(f["lines"]) for f in frames}) > 1, path
                with TemporaryDirectory(dir=path.resolve().parent) as work:
                    root = Path(work)
                    across = 3 if len(frames) % 3 == 0 and frames[0]["cols"] <= 88 else 2
                    capture(root, path.stem, [sheet(path.stem, frames, across)])
                    if args.frames:
                        capture(root, path.stem+"-frame", [(f["cols"],f["lines"]) for f in frames])
        finally:
            bm("purge", "all")


if __name__ == "__main__":
    main()
