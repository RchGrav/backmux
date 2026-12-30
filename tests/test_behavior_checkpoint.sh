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
# The production static binary uses paths-static.o on Linux. This probe
# links like backmux-dynamic, so build its own full set including paths.o.
PROBE_OBJS := $(filter-out $(OBJ)/cli/main.o,$(OBJS))
behavior-probe: $(PROBE_OBJS) $(APP_LIB) $(TH_LIB)
	$(CC) $(ALL_CPPFLAGS) $(CFLAGS) $(LDFLAGS) -o "$(PROBE)" tests/behavior_checkpoint_test.c \
	  $(PROBE_OBJS) $(APP_LIB) $(TH_LIBS)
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

def records(path, session=42):
    # Read actual wire bytes independently of the native player.
    data = Path(path).read_bytes()
    stream = BytesIO(data)
    while stream.tell() < len(data):
        assert stream.read(6) == b'FBEH\x01\x00'
        assert (varint(stream), varint(stream)) == (session, 1)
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
                yield tag, dictionary[key]

def checkpoints(path):
    out = {}
    for tag, record in records(path):
        if tag != 3:
            continue
        ms = record['cut_ns'] // 1_000_000
        assert record['cut_ns'] == ms * 1_000_000
        assert record['cut_tick'] * 16 == ms
        assert record['clock_phase']['total_steps'] == record['cut_tick']
        assert record['source_refs']
        out[ms] = (bytes(record['snapshot_payload']), bytes(record['simulation_digest']).hex())
    return out

changes = []
snapshots = 0
for tag, rec in records('growth.fbeh', 44):
    if tag == 3:
        snapshots += 1
    elif tag == 1 and 'LayoutOrSupportChange' in rec['payload']:
        change = rec['payload']['LayoutOrSupportChange']
        assert len(change['edits']) == 1 and len(change['ops']) == 1
        assert rec['source_revision']['commit_seq'] == change['support_revision']
        changes.append(change['edits'][0][0])
assert snapshots == 1 and changes == list(range(1015, 1047))
retained = list(records('retained.fbeh', 45))
initial, = (r for tag, r in retained if tag == 3)
world = json.loads(bytes(initial['snapshot_payload']))
assert world['playable_bounds']['row_start'] == 1 and world['playable_bounds']['row_end'] == 29
assert [seed[:2] for seed in world['backmux_source'][1]] == [[1024, 'A']]
edit, = (r['payload']['LayoutOrSupportChange'] for tag, r in retained
         if tag == 1 and 'LayoutOrSupportChange' in r['payload'])
assert [seed[:2] for seed in edit['edits']] == [[1024, 'Z']]
protection = list(records('protection.fbeh', 46))
initial, = (r for tag, r in protection if tag == 3)
world = json.loads(bytes(initial['snapshot_payload']))
assert [seed[:2] for seed in world['backmux_source'][1]] == [[1024, 'T']]
assert world['backmux_barriers'] == [[0, 100]]  # solid name bar, no late UI
edits = [r['payload']['LayoutOrSupportChange']['edits'] for tag, r in protection
         if tag == 1 and 'LayoutOrSupportChange' in r['payload']]
assert [[seed[0] for seed in batch] for batch in edits] == [[1025], [1025], [1025]], edits
assert edits[0][0][1] == '|' and edits[1][0][1] == '\0'
assert edits[0][0][3] != edits[1][0][3] and edits[2][0][3] == 0
tracks = {stem: checkpoints(stem + '.fbeh') for stem in ('left', 'right')}
left, right = (track[4192] for track in tracks.values())
for payload, _ in (left, right):
    world = json.loads(payload)
    assert (world['viewport_cols'], world['viewport_rows']) == (100, 30)
    assert world['matter']['drive']['wind'] == 0
    assert world['driven']  # Unified FluiTTY serializes the driven particles outside Matter.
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
