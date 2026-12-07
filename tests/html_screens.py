"""Reads an exported HTML recording as its player does (tests/html_page.js,
with the page's own scripts in crates/libth/web), under node.

    html_screens.py PAGE last [COLSxROWS]   the last screen, one line a row;
                                            lines of text laid out at the
                                            size given, or at 80x25
    html_screens.py PAGE steps ROW COL      each character the cell shows,
                                            in order, as the page plays it
    html_screens.py PAGE spans              each span of lines or of a
                                            screen, one a line: "lines" or
                                            "screen", and how far into its
                                            beat it starts, in ms

While the page plays, it spreads a beat's changes across the beat's
62.5 ms. "steps" plays the whole recording that way, a quarter of a
millisecond at a time, and prints the cell's characters on one line, each
once where it follows a different one; an empty cell is a space.
"""
import shutil
import subprocess
import sys
from pathlib import Path

READ = r"""
const path = require('path');
const [file, tests, web, mode, a, b] = process.argv.slice(1);
const page = require(path.join(tests, 'html_page.js'))(file, web, mode === 'last' ? a : undefined);
const glyph = ({f, glyphs}, r, c) => glyphs[f.s[f.active][0][r * f.cols + c]] || ' ';
if (mode === 'spans') {
    for (const [start, , kind] of page.lines.spans)
        console.log((kind ? 'screen ' : 'lines ') + ((start - page.lines.beat(start)) / 1e6).toFixed(3));
} else if (mode === 'last') {
    const shown = page.show(page.head.to, false);
    for (let r = 0; r < shown.f.rows; r++) {
        let line = '';
        for (let c = 0; c < shown.f.cols; c++) line += glyph(shown, r, c);
        console.log(line.trimEnd());
    }
} else {
    let seen = '', last = null;
    for (let t = page.head.from; t <= page.head.to; t += 0.00025) {
        const g = glyph(page.show(t, true), Number(a), Number(b));
        if (g !== last) seen += g;
        last = g;
    }
    console.log(seen);
}
"""

if not shutil.which("node"):
    sys.exit("html_screens.py: node is not installed")
tests = Path(__file__).resolve().parent
web = tests.parent / "crates" / "libth" / "web"
sys.exit(subprocess.call(["node", "-e", READ, sys.argv[1], str(tests), str(web), *sys.argv[2:]]))
