"""Checks an exported HTML recording: its colours, its chunks, and, when
node is installed, the screen its own reader shows at the end of the part
it plays.

    assert_html_recording.py PAGE.html [TEXT_ON_SCREEN [TEXT_NOT_ON_SCREEN]]
"""
import base64
import json
import re
import shutil
import subprocess
import sys
from pathlib import Path

html = Path(sys.argv[1]).read_text(encoding="utf-8")
assert "data:image/png" not in html
head = json.loads(re.search(r'<script type="application/json" data-th-head>([^<]*)</script>', html).group(1))
assert head["to"] > head["from"] >= 0, head
theme = base64.b64decode(head["theme"], validate=True)
assert len(theme) == 774
assert theme[6 + 2 * 3:6 + 3 * 3] == bytes.fromhex("0dbc79")
assert theme[6 + 4 * 3:6 + 5 * 3] == bytes.fromhex("2472c8")
chunks = re.findall(r'<script type="application/octet-stream" data-th-chunk="(\d+)">([^<]*)</script>', html)
assert chunks, "the page holds no chunk"
for _, data in chunks:
    assert base64.b64decode(data, validate=True)[:4] == b"THK5"

SCREEN = r"""
const fs = require('fs'), path = require('path');
const [page, web] = process.argv.slice(1);
const thRecording = require(path.join(web, 'reader.js')), fzstd = require(path.join(web, 'fzstd.js'));
const html = fs.readFileSync(page, 'utf8');
const head = JSON.parse(/data-th-head>([^<]*)</.exec(html)[1]);
const blocks = new Map();
for (const [, start, data] of html.matchAll(/data-th-chunk="(\d+)">([^<]*)</g))
    blocks.set(Number(start), new Uint8Array(Buffer.from(data, 'base64')));
const Recording = thRecording(fzstd.decompress);
const recording = new Recording([...blocks.keys()].sort((a, b) => a - b), start => blocks.get(start));
const f = recording.show(head.to, false), cells = f.s[f.active][0];
for (let row = 0; row < f.rows; row++) {
    let line = '';
    for (let col = 0; col < f.cols; col++) line += recording.glyphs[cells[row * f.cols + col]] || ' ';
    console.log(line.trimEnd());
}
"""
if len(sys.argv) > 2 and shutil.which("node"):
    web = Path(__file__).resolve().parent.parent / "crates" / "libth" / "web"
    frame = subprocess.check_output(["node", "-e", SCREEN, sys.argv[1], str(web)], text=True)
    assert sys.argv[2] in frame.splitlines(), frame
    if len(sys.argv) > 3:
        assert sys.argv[3] not in frame, frame
