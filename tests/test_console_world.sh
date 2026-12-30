#!/usr/bin/env bash
# One live weather world spans the display. Split, change focus, and cover part
# of it with the Window Panel while observing real rendered output and FBEH.
set -euo pipefail
. "$(dirname "$0")/as_test_user.sh"
bm="$(realpath "${BACKMUX_TEST_BIN:-./backmux-test}")"
root="$(mktemp -d)"
export HOME="$root" XDG_RUNTIME_DIR="$root/run" XDG_STATE_HOME="$root/state" XDG_CONFIG_HOME="$root/config" SHELL=/bin/sh
export BACKMUX_TEST_SYSTEM_STATE_DIR="$root/sys" BACKMUX_BEHAVIOR_SIDECAR="$root/scene.pinot"
mkdir -p "$root"/{run,state,config,sys}
trap '"$bm" purge all >/dev/null || true; python3 -c "import shutil,sys; shutil.rmtree(sys.argv[1])" "$root"' EXIT
"$bm" config set wizard skipped
"$bm" config set fx-location off
"$bm" config set slide off
"$bm" detach --size 100 30 --name host -- "$bm" shell --name source /bin/sh

python3 -BI - "$bm" "$root/scene.fbeh" <<'PY'
import json
import sys
import time
import zlib
from io import BytesIO
from pathlib import Path
from subprocess import check_output


bm, sidecar = sys.argv[1], Path(sys.argv[2])


def run(*args):
    return check_output([bm, *args], text=True, timeout=20)


def see(pattern, *flags):
    run("wait", "host", "--timeout", "12000", "--regex", pattern, *flags)


def send(keys):
    run("send", "host", "--keys", keys)


def marker(name, left):
    # Neither input echo nor a stale earlier screen can satisfy the wait.
    run("send", "host", "--text", f"echo {name}'_PANE'", "-k", "Enter")
    see(name + "_PANE")
    if left:
        run("wait", "source", "--match", name + "_PANE", "--timeout", "12000")
    row, = [row for row in run("screenshot", "host", "--text").splitlines()
            if name + "_PANE" in row]
    assert (row.index(name + "_PANE") < 49) == left, row


def varint(stream):
    value = 0
    for shift in range(0, 64, 7):
        byte = stream.read(1)
        if not byte:
            raise EOFError
        value |= (byte[0] & 127) << shift
        if byte[0] < 128:
            return value
    raise AssertionError("bad FBEH varint")


def signed(stream):
    n = varint(stream)
    return (n >> 1) ^ -(n & 1)


def records(stream):
    # The live producer flushes one record at a time. Consume each complete
    # chunk once, retaining the start of any in-flight write for the next frame.
    while True:
        start = stream.tell()
        try:
            header = stream.read(6)
            if len(header) != 6:
                raise EOFError
            assert header == b"FBEH\x01\x00", start
            identity = varint(stream), varint(stream)
            size = varint(stream)
            frame = BytesIO(stream.read(size))
            crc = stream.read(4)
            if len(crc) != 4:
                raise EOFError
        except EOFError:
            stream.seek(start)
            return
        assert zlib.crc32(frame.getbuffer()) == int.from_bytes(crc, "little")
        beat = signed(frame)
        assert varint(frame) == 1
        sequence, offset = signed(frame), signed(frame)
        tag, mode = frame.read(2)
        assert mode == 0 and varint(frame) == 1
        length = varint(frame)
        assert frame.tell() + length == size
        if tag == 3:
            # Check the entire CRC but don't expand millions of snapshot bytes
            # to Python integer objects just to verify the clock and identity.
            meta, sep, _ = frame.read(min(length, 16384)).partition(b',"snapshot_payload":[')
            assert sep
            record = json.loads(meta + b"}")
        else:
            record = json.loads(frame.read(length))
        yield start, identity, sequence, beat * 62_500_000 + offset, record


class Timeline:
    def __init__(self):
        self.session = None
        self.sequence = self.clock = self.epoch = 0
        self.checkpoint_epoch = None

    def consume(self, stream, since):
        observed = {}
        for pos, identity, seq, stamp, rec in records(stream):
            assert seq == self.sequence + 1, (seq, self.sequence)
            self.sequence = seq
            kind = rec["kind"]
            if seq == 1:
                assert kind == "StreamStart"
                self.session = rec["session_id"]
                assert rec["timeline_id"] == self.session and rec["stream_epoch"] == 1
                dims = rec["world_dims"]
                assert (dims["cols"], dims["rows"]) == (100, 30)
            assert identity == (self.session, 1)
            if seq == 2:
                assert kind == "Checkpoint"
            if kind == "StreamStart":
                assert seq == 1
                continue
            if kind == "ActiveInput":
                assert rec["sequence"] == seq
                continue
            if kind == "Checkpoint":
                assert rec["cut_sequence"] == seq - 1
                clock = rec["clock_phase"]
                assert rec["cut_ns"] == stamp == clock["elapsed_sim_ns"]
                tick, remainder = divmod(stamp * clock["rate_num"], 10**9 * clock["rate_den"])
                assert clock["total_steps"] == rec["cut_tick"] == tick
                assert int(clock["remainder"]) == remainder
                source, = rec["source_refs"]
                self.checkpoint_epoch = source["buffer_epoch"]
            else:
                assert kind == "Progress" and rec["last_contiguous_seq"] == seq - 1
                assert rec["committed_ns"] == stamp
                source, = rec["required_sources"]
            assert source["pane_id"] == 0 and source["buffer_epoch"] >= self.epoch
            self.epoch = source["buffer_epoch"]
            assert self.epoch == self.checkpoint_epoch
            assert stamp >= self.clock, (kind, stamp, self.clock)
            self.clock = stamp
            digest = bytes(rec["simulation_digest"])
            assert len(digest) == 32 and any(digest)
            if kind == "Progress" and pos >= since:
                observed[stamp] = digest
        return observed


def snow(lines, start, end):
    return {(x, y) for y, row in enumerate(lines[1:-2])
            for x in range(start, min(end, len(row))) if row[x] in "⠁⠂⠄⡀⠈⠐⠠⢀"}


def observe(name, panel=False):
    # Only count new progress emitted after the requested UI state is visible.
    since = sidecar.stat().st_size
    cuts = {}
    deadline = time.monotonic() + 12
    first = None
    while time.monotonic() < deadline:
        screen = json.loads(run("screenshot", "host", "--json"))
        lines = screen["lines"]
        text = "\n".join(lines)
        assert "effects follower" not in text and ("Window Panel" in text) == panel, text
        flakes = [snow(lines, 0, 49), snow(lines, 50, 100)]
        if first is None:
            first = flakes
        cuts.update(world.consume(stream, since))
        if cuts and max(cuts) - min(cuts) >= 16_000_000 and all(
                f and f != old for f, old in zip(flakes, first)):
            assert len(set(cuts.values())) == len(cuts)
            print(f"{name}: {len(cuts)} cuts, {min(cuts)}..{max(cuts)} ns, layout {world.epoch}")
            return world.epoch
        # Wait on the host output event, never a fixed delay or an idle frame.
        see("Window Panel" if panel else "source", "--since", str(screen["output_seq"]))
    raise AssertionError((name, cuts.keys(), text))


try:
    see("≡")
    marker("FIRST", True)
    send("C-Space e")
    see("Weather.*Clear")
    send("Down Right Right Right Right")
    see("Weather.*Blizzard")
    send("Enter")
    see("[⠂⠄⡀⠈⠐⠠⢀].*[⠂⠄⡀⠈⠐⠠⢀].*[⠂⠄⡀⠈⠐⠠⢀]")
    world = Timeline()
    with sidecar.open("rb") as stream:
        initial = observe("one pane")
        send("C-Space Enter")
        see("1D")
        marker("SECOND", False)
        split = observe("split")
        assert split > initial
        send("C-Space Left")
        marker("LEFT", True)
        observe("left focus")
        send("C-Space Right")
        marker("RIGHT", False)
        observe("right focus")
        send("C-Space w")
        see("Window Panel")
        observe("panel open", panel=True)
        send("Escape")
        marker("CLOSED", False)
        final = observe("panel closed")
        assert final == split, "focus or panel changed the world layout"
        send("C-Space e")
        see("Reset world")
        send("x")
        marker("RESET", False)
        world.consume(stream, stream.tell())
        assert stream.tell() == sidecar.stat().st_size
        print(f"One world, session {world.session}, {world.sequence} contiguous records.")
except Exception:
    print(run("screenshot", "host", "--ruler"), file=sys.stderr)
    raise
PY
