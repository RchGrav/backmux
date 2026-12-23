"""Checks an exported HTML recording: its colours, its beat chunks,
and, when node is installed, the screen its player shows at the end of the
part it plays (tests/html_screens.py).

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
if head.get("format") == "pinot002":
    assert not chunks and ' data-th-lines="' not in html
    blobs = re.findall(r'data-pinot-archive=[^>]*>([^<]+)</script>', html)
    assert len(blobs) == 1
    payload = base64.b64decode(blobs[0], validate=True)
    assert payload[:9] == b"PINOT002\x06" and payload[-4:] == b"PNIX"
else:
    assert chunks, "the page holds no recording chunks"
    assert ' data-th-lines="' not in html, "the page contains a duplicate line recording"
    for _, data in chunks:
        assert base64.b64decode(data, validate=True)[:4] == b"THK6"

if len(sys.argv) > 2 and shutil.which("node"):
    tests = Path(__file__).resolve().parent
    frame = subprocess.check_output([sys.executable, str(tests / "html_screens.py"), sys.argv[1], "last"], text=True)
    assert sys.argv[2] in frame.splitlines(), frame
    if len(sys.argv) > 3:
        assert sys.argv[3] not in frame, frame
