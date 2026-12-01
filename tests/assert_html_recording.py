import base64
import gzip
import re
import subprocess
import sys
from pathlib import Path

html = Path(sys.argv[1]).read_text(encoding="utf-8")
archive_path = Path(sys.argv[2])
reader = sys.argv[3]


def data_blocks(name):
    blocks = re.findall(rf'<script type="application/octet-stream" {name}="(\d+)">([^<]*)</script>', html)
    assert blocks, name
    for size, data in blocks:
        raw = base64.b64decode(data, validate=True)
        assert len(raw) == int(size), name
        yield raw


assert "data:image/png" not in html
palette, = data_blocks("data-palette")
assert palette[6 + 2 * 3:6 + 3 * 3] == bytes.fromhex("0dbc79")
assert palette[6 + 4 * 3:6 + 5 * 3] == bytes.fromhex("2472c8")
decoder, = data_blocks("data-decoder")
assert gzip.decompress(decoder).startswith(b"\0asm")
with archive_path.open("wb") as archive:
    for block in data_blocks("data-archive-block"):
        archive.write(block)
with archive_path.open("rb") as archive:
    assert archive.read(8) == b"THST0001"
if len(sys.argv) > 4:
    frame = subprocess.check_output([reader, archive_path], text=True)
    assert sys.argv[4] in frame.splitlines(), frame
    if len(sys.argv) > 5:
        assert sys.argv[5] not in frame, frame
