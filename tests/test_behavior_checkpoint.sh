#!/usr/bin/env bash
# Run after make backmux. Reuse the built objects and substitute the CLI callback,
# as in history-test, so this exercises the actual application ABI.
set -euo pipefail
cd "$(dirname "$0")/.."
fixtures=${BACKMUX_BEHAVIOR_FIXTURES:-}
if [[ -n "$fixtures" ]]; then fixtures=$(cd "$fixtures" && pwd); fi
root=$(mktemp -d)
trap 'rm -rf "$root"' EXIT
make -s -f Makefile -f - behavior-probe PROBE="$root/check" <<'MAKE'
behavior-probe:
	$(CC) $(ALL_CPPFLAGS) $(CFLAGS) $(LDFLAGS) -o "$(PROBE)" tests/behavior_checkpoint_test.c \
	  $(filter-out $(OBJ)/cli/main.o,$(OBJS)) $(APP_LIB) $(TH_LIBS)
MAKE
cd "$root"
./check >rendered
python3 - <<'PY'
import json
from io import BytesIO
from pathlib import Path

def varint(stream):
    value = 0
    for shift in range(0, 64, 7):
        byte = stream.read(1)[0]
        value |= (byte & 127) << shift
        if byte < 128:
            return value
    raise AssertionError("invalid varint")

def records(path):
    # Read actual wire bytes independently of the native player.
    data = Path(path).read_bytes()
    stream = BytesIO(data)
    while stream.tell() < len(data):
        assert stream.read(6) == b'FBEH\x01\x00'
        assert (varint(stream), varint(stream)) == (42, 1)
        dictionary = {}
        while stream.tell() < len(data) and not data.startswith(b'FBEH', stream.tell()):
            frame = BytesIO(stream.read(varint(stream)))
            assert len(stream.read(4)) == 4  # CRC is verified by the player
            varint(frame)  # beat delta
            for _ in range(varint(frame)):
                varint(frame)  # sequence delta
                varint(frame)  # offset delta
                tag, mode = frame.read(2)
                key = varint(frame)
                if mode == 0:
                    dictionary[key] = json.loads(frame.read(varint(frame)))
                if tag == 3:
                    yield dictionary[key]

def checkpoints(path):
    out = {}
    for record in records(path):
        ms = record['cut_ns'] // 1_000_000
        assert record['cut_ns'] == ms * 1_000_000
        assert record['cut_tick'] * 16 == ms
        assert record['clock_phase']['total_steps'] == record['cut_tick']
        assert record['source_refs']
        out[ms] = (bytes(record['snapshot_payload']), bytes(record['simulation_digest']).hex())
    return out

tracks = {stem: checkpoints(stem + '.fbeh') for stem in ('left', 'right')}
left, right = (track[4192] for track in tracks.values())
for payload, _ in (left, right):
    world = json.loads(payload)
    assert (world['viewport_cols'], world['viewport_rows']) == (100, 30)
    assert world['matter']['drive']['wind'] == 0
    assert world['matter']['tracers']
assert left[0] != right[0], 'opposite winds have identical checkpoint payloads'
assert left[1] != right[1], 'opposite winds have identical simulation digests'
for line in Path('rendered').read_text().splitlines():
    name, ms, digest = line.split()
    if int(ms) in (4192, 4384):
        assert digest == tracks[Path(name).stem][int(ms)][1], line
print('PASS: 4192 ms / tick 262, live follower, reverse seek and exact continuation')
PY
# Optional fixtures for web/tests/behavior-browser.js.
if [[ -n "$fixtures" ]]; then cp -n left.fbeh right.fbeh "$fixtures/"; fi
