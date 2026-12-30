#!/usr/bin/env python3
"""Linux continuous-output benchmark. Compare binaries in alternating order.

Example: python3 scripts/bench_tui_output.py --pairs 3 /tmp/before ./backmux
The outer terminal is another Backmux holder. No user panes are used.
"""
import argparse
import asyncio
import hashlib
import json
import os
from pathlib import Path
import platform
import re
import select
import subprocess
import sys
import tempfile
import termios
import time
import tty


def produce(count, rate, payload, pointer):
    """Use absolute timer deadlines. Input starts the measurement after attach."""
    arrivals = []
    buf = bytearray()
    if pointer:
        original = termios.tcgetattr(0)
        tty.setcbreak(0)
        print("\033[?1000h\033[?1006h", end="")
    print("BM-producer-ready", flush=True)
    input()
    loop = asyncio.new_event_loop()
    started = loop.time()
    late = []

    def emit(i):
        if i == count:
            loop.stop()
            return
        late.append(round((loop.time() - started - i / rate) * 1e6))
        print(i, chr(65 + i % 26) * 180 if payload is None else payload, flush=True)
        loop.call_at(started + (i + 1) / rate, emit, i + 1)

    if pointer:
        def received():
            buf.extend(os.read(0, 4096))
            while (match := re.search(rb"\x1b\[<0;(\d+);\d+M", buf)):
                arrivals.append([int(match[1]), time.monotonic_ns()])
                del buf[:match.end()]
        loop.add_reader(0, received)
    loop.call_soon(emit, 0)
    loop.run_forever()
    elapsed = loop.time() - started
    loop.close()
    if pointer:
        print("\033[?1006l\033[?1000l", end="")
        termios.tcsetattr(0, termios.TCSANOW, original)
    (Path.home() / "timing.json").write_text(json.dumps(dict(arrivals=arrivals, lines=len(late), elapsed=elapsed,
                                                    max_late_us=max(late))))
    print("BM-producer-finished", flush=True)
    input()


def counters(pid):
    proc = Path("/proc") / str(pid)
    stat = (proc / "stat").read_text().rsplit(")", 1)[1].split()
    io = dict(line.split(": ") for line in (proc / "io").read_text().splitlines())
    return (int(stat[19]), int(stat[11]), int(stat[12]), int(io["wchar"]), int(io["syscw"]))


def run(binary, args, home):
    env = {k: v for k, v in os.environ.items() if not k.startswith(("BACKMUX_", "XDG_"))}
    (home / "run").mkdir(mode=0o700)
    (home / "sys").mkdir()
    env.update(HOME=str(home), SHELL="/bin/sh", XDG_STATE_HOME=str(home / "state"),
               XDG_RUNTIME_DIR=str(home / "run"), XDG_CONFIG_HOME=str(home / "config"),
               BACKMUX_TEST_SYSTEM_STATE_DIR=str(home / "sys"), TERM="xterm-256color")

    if args.workers:
        env["BACKMUX_FLUITTY_WORKERS"] = str(args.workers)
    if args.uncapped:
        env["BACKMUX_UNCAPPED"] = "1"

    def bm(*argv, check=True):
        return subprocess.run([binary, *argv], cwd=home, env=env, text=True, check=check,
                              stdout=subprocess.PIPE, timeout=args.seconds + 20).stdout.strip()

    bm("config", "set", "fx", "off")
    if bm("config", "get", "fx") != "off":
        raise RuntimeError("effects still enabled")
    sample = dict(version=bm("--version"), sha256=hashlib.sha256(binary.read_bytes()).hexdigest(),
                  size=binary.stat().st_size, hz=os.sysconf("SC_CLK_TCK"), kernel=platform.release(),
                  workers=args.workers or "auto", uncapped=args.uncapped, rate=args.rate, seconds=args.seconds, payload=args.payload)
    holders = []
    try:
        bm("detach", "--name", "benchhost", "--size", str(args.cols), str(args.rows), "--",
           binary, "shell", "--no-record-compositor", "--name", "benchsource",
           sys.executable, Path(__file__).resolve(), "--produce", str(args.seconds * args.rate),
           str(args.rate), args.payload, str(int(args.pointer)))
        bm("wait", "benchhost", "--match", "BM-producer-ready", "--timeout", "10000")
        outer, inner = (json.loads(bm("inspect", name))[0] for name in ("benchhost", "benchsource"))
        sample["terminal"] = [outer["terminal"]["cols"], outer["terminal"]["rows"]]
        sample["pane"] = [inner["terminal"]["cols"], inner["terminal"]["rows"]]
        if sample["terminal"] != [args.cols, args.rows]:
            raise RuntimeError("unexpected terminal size")
        pids = dict(client=outer["pid"], broker=inner["broker_pid"],
                    outer=outer["broker_pid"], producer=inner["pid"])
        if len(set(pids.values())) != 4:
            raise RuntimeError("ambiguous process roles")
        # Register before ending either program. A holder can still be
        # flushing recording metadata when the managed child has exited.
        for role in ("broker", "outer"):
            holders.append(os.pidfd_open(pids[role]))
        sample["effect"] = args.effect
        if args.handoff:
            bm("send", "benchhost", "-k", "C-Space", "e")
            bm("wait", "benchhost", "--match", "Living Type", "--timeout", "3000")
            start = time.monotonic_ns()
            bm("send", "benchhost", "-k", "l")
            bm("wait", "benchhost", "--regex", "^[" + "".join(map(chr, range(0x2801, 0x2900))) + "]", "--timeout", "2000")
            sample["first_dot_ms"] = (time.monotonic_ns() - start) / 1e6
            snapshot = bm("screenshot", "benchhost", "--text")
            if "BM-producer-ready" in snapshot:
                raise RuntimeError(f"source text visible on first sample {snapshot[:320]!r}")
            bm("wait", "benchhost", "--match", "BM-producer-ready", "--timeout", "3000")
            sample["handoff_ms"] = (time.monotonic_ns() - start) / 1e6
            print(json.dumps(sample), flush=True)
            return
        if args.effect != "off":
            bm("send", "benchhost", "-k", "C-Space", "e")
            bm("wait", "benchhost", "--match", "Living Type", "--timeout", "3000")
            bm("send", "benchhost", "-k", "b" if args.effect == "blizzard" else "s")
            bm("wait", "benchhost", "--regex", "[⠂⠄⡀⠈⠐⠠⢀].*[⠂⠄⡀⠈⠐⠠⢀].*[⠂⠄⡀⠈⠐⠠⢀].*[⠂⠄⡀⠈⠐⠠⢀]", "--timeout", "5000")
        if args.idle:
            # Keep the managed producer blocked on input. One observation
            # interval, with no polling or synthetic redraws in the window.
            sample["idle"] = True
            sample["focus_out"] = args.focus_out
            if args.focus_out:
                bm("send", "benchhost", "--text", "\033[O")
            time.sleep(2)  # exclude the initial 1.6 second front
            if args.end_front:
                bm("send", "benchhost", "-k", "C-Space", "e")
                bm("wait", "benchhost", "--match", "End precipitation", "--timeout", "3000")
                bm("send", "benchhost", "-k", "o")
                sample["end_precipitation"] = True
        profiler = None
        if args.perf:
            profiler = subprocess.Popen([args.perf, "record", "-e", "cpu-clock:u", "-F", "997",
                                         "-p", str(pids["client"]), "-o", args.profile,
                                         "--", "sleep", str(args.seconds)])
        try:
            before = {k: counters(pid) for k, pid in pids.items()}
            start = time.monotonic()
            if args.idle:
                time.sleep(args.seconds)
            else:
                bm("send", "benchhost", "-k", "Enter")
                if args.pointer:
                    # Absolute scheduled inputs are independent of producer deadlines.
                    async def inject():
                        loop = asyncio.get_running_loop()
                        t0 = loop.time()
                        sent = []
                        for i in range(1, args.seconds * 5):
                            await asyncio.sleep(max(0, t0 + i / 5 - loop.time()))
                            x = 5 + i % (args.cols - 10)
                            sent.append((x, time.monotonic_ns()))
                            await asyncio.to_thread(bm, "send", "benchhost",
                                                    "--mouse", f"press,{x},5,1",
                                                    "--mouse", f"release,{x},5,1")
                        return sent
                    sent = asyncio.run(inject())
                bm("wait", "benchhost", "--match", "BM-producer-finished",
                   "--timeout", str((args.seconds + 10) * 1000))
            duration = time.monotonic() - start
            after = {k: counters(pid) for k, pid in pids.items()}
        finally:
            if profiler:
                try:
                    if profiler.wait(timeout=args.seconds + 5):
                        raise RuntimeError("perf failed")
                finally:
                    if profiler.poll() is None:
                        profiler.kill()
                        profiler.wait()
        if args.idle:
            sample.update(lines=0, rate=0, wall=duration)
        else:
            sample.update(json.loads((home / "timing.json").read_text()), wall=duration)
        if args.pointer:
            arrivals = sample.pop("arrivals")
            if len(arrivals) != len(sent) or any(y != x + 1 for (x, _), (y, _) in zip(sent, arrivals)):
                raise RuntimeError(f"lost/reordered pointer reports {sent=} {arrivals=}")
            sample["cli_to_pty_us"] = [(end - start) // 1000
                                       for (_, start), (_, end) in zip(sent, arrivals)]
        if sample["lines"] != sample["rate"] * args.seconds:
            raise RuntimeError("producer did not finish")
        for k, pid in pids.items():
            identity, user, system, written, writes = (a - b for a, b in zip(after[k], before[k]))
            if identity:
                raise RuntimeError("PID reused")
            sample[k] = dict(pid=pid, user_ticks=user, system_ticks=system, wchar=written,
                             writes=writes, cpu=round((user + system) * 100 / sample["hz"] / duration, 3))
        sample["profiled"] = bool(profiler)
        print(json.dumps(sample), flush=True)
    finally:
        try:
            bm("end", "benchsource", check=False)
            bm("end", "benchhost", check=False)
            for fd in holders:
                if not select.select([fd], [], [], 10)[0]:
                    raise TimeoutError("holder did not finish recording teardown")
        finally:
            for fd in holders:
                os.close(fd)


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("binary", nargs="+", type=Path)
    for key, value in dict(cols=252, rows=70, seconds=10, rate=60, pairs=1).items():
        p.add_argument("--" + key, type=int, default=value)
    p.add_argument("--idle", action="store_true", help="leave the producer blocked on input")
    p.add_argument("--focus-out", action="store_true", help="inject a focus-out report before idle")
    p.add_argument("--effect", choices=["off", "snow", "blizzard"], default="off")
    p.add_argument("--payload", choices=["ascii", "unicode", "changing"], default="ascii")
    p.add_argument("--perf", help="path to Linux perf for a single diagnostic run")
    p.add_argument("--profile", default="perf.data")
    p.add_argument("--workers", type=int, choices=range(1, 17))
    p.add_argument("--uncapped", action="store_true")
    p.add_argument("--pointer", action="store_true", help="time 5 clicks/s through the CLI to the PTY")
    p.add_argument("--handoff", action="store_true", help="measure Living Type release via the outer PTY")
    p.add_argument("--end-front", action="store_true", help="end precipitation before measuring the tail")
    args = p.parse_args()
    if args.end_front and (not args.idle or args.effect == "off"):
        p.error("--end-front needs an idle storm")
    if args.handoff and (args.pointer or args.idle or args.effect != "off"):
        p.error("--handoff runs alone")
    if args.pointer and (args.idle or args.cols <= 10 or args.rows <= 8):
        p.error("pointer requires active output and at least 11x9")
    if args.focus_out and not args.idle:
        p.error("--focus-out needs --idle")
    if min(args.cols, args.rows, args.seconds, args.rate, args.pairs) < 1:
        p.error("positive values required")
    if args.perf and (len(args.binary) != 1 or args.pairs != 1):
        p.error("profile a single run")
    for i in range(args.pairs):
        for binary in args.binary[::1 if i % 2 == 0 else -1]:
            with tempfile.TemporaryDirectory(prefix="bm-tui-", dir="/tmp") as tmp:
                run(binary.resolve(strict=True), args, Path(tmp))


if __name__ == "__main__":
    if sys.argv[1:2] == ["--produce"]:
        text = "abcdef0123" * 18 if sys.argv[4] == "ascii" else "\033[38;5;45m中e\u0301" * 60 + "\033[0m"
        produce(int(sys.argv[2]), int(sys.argv[3]), None if sys.argv[4] == "changing" else text, sys.argv[5:] == ["1"])
    else:
        main()
