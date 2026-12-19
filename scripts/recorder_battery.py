"""Compares Backmux builds' screen recorders, workload by workload.

    recorder_battery.py --build main=PATH --build branch=PATH
                        [--baseline main=PATH --baseline branch=PATH]
                        [--thst-text PATH] [--only NAME,...] [--seconds NAME=S]
                        [--size COLSxROWS] [--out DIR]

Each workload in scripts/recorder_workloads.py runs in a terminal of each
build at the same time, each build in its own scratch HOME. For each run
the battery compares the following measurements.

- Size includes the complete THST timeline (.thst) and THK6 screen
  recording (.th5) after exit.
- Capture CPU: the processor time of the process that holds the terminal
  and records it (the broker), less the workload's own time, less the same
  for a baseline build of the same source that records nothing. The
  battery makes itself a child subreaper (prctl), so the broker becomes its
  child when the launching command exits, and wait4 reports all of the
  broker's time, its compression thread and the end of the recording
  included.
- Checkpoints compare the live screen with thst_text playback at the
  same terminal size. Build target/release/examples/thst_text first.
- Changes kept counts distinct workload counter values observed in the
  exported HTML by the page reader under Node.js.

The baseline builds are the same sources with the broker's call to
backmux_recorder_open replaced by NULL. Without them, Capture CPU is the
broker's whole time less the workload's.
"""
import argparse
import ctypes
import json
import os
import re
import subprocess
import sys
import threading
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
WORKLOADS = Path(__file__).resolve().parent / "recorder_workloads.py"
SECONDS = {"idle": 60, "idle-clock": 60, "flood": 0}
SOLO = {"flood"}  # measured alone: a flood takes all the processor it can get
ORDER = ["spinner", "progress", "animation", "animation-60", "counter", "plasma", "editor", "build-log", "agent",
         "dashboard", "pager", "typing", "idle-clock", "idle", "flood"]
# Each workload's counter as it is drawn; the first group is the value. The
# others write lines of text, or change every cell, and have none.
WITNESS = {"spinner": r"step (\d+) ", "animation": r"frame (\d+) ", "animation-60": r"frame (\d+) ",
           "counter": r"scanned (\d+) files", "editor": r" (\d+) keys", "agent": r"↓ (\d+) tokens",
           "dashboard": r"refresh (\d+) ", "pager": r":step (\d+) ", "idle-clock": r"(\d\d:\d\d:\d\d)"}
# Plays an HTML export move by move: in each beat, the page's reader counts
# the beat's moves, and a moment i/total of the way through the beat shows
# the first i of them. Prints each counter value seen, once.
STEPS = r"""
const fs = require('fs'), path = require('path');
const [page, web, pattern, cols, rows] = process.argv.slice(1);
const thRecording = require(path.join(web, 'reader.js')), thLines = require(path.join(web, 'lines.js'));
const fzstd = require(path.join(web, 'fzstd.js'));
const html = fs.readFileSync(page, 'utf8');
const head = JSON.parse(/data-th-head>([^<]*)</.exec(html)[1]);
const blocks = new Map();
for (const [, start, data] of html.matchAll(/data-th-chunk="(\d+)">([^<]*)</g))
    blocks.set(Number(start), new Uint8Array(Buffer.from(data, 'base64')));
const recording = blocks.size ?
    new (thRecording(fzstd.decompress))([...blocks.keys()].sort((a, b) => a - b), s => blocks.get(s)) : null;
const block = /data-th-lines="(\w+)">([^<]*)</.exec(html);
let lines = null;
if (block) {
    const raw = new Uint8Array(Buffer.from(block[2], 'base64'));
    lines = new (thLines())(block[1] === 'zstd' ? fzstd.decompress(raw) : raw);
    lines.resize(Number(cols), Number(rows)); // the terminal's own size: no line wraps that did not
}
const BEAT = 0.0625, re = new RegExp(pattern), seen = new Set();
let hint = -1;
// What the page shows at t, as its player chooses (web/player.js).
function look(t) {
    const place = lines ? lines.place(t, recording ? recording.starts : []) : {lines: false, at: t};
    const source = place.lines ? lines : recording, f = source.show(place.at, true), cells = f.s[f.active][0];
    const row = r => { let s = ''; for (let c = 0; c < f.cols; c++) s += source.glyphs[cells[r * f.cols + c]] || ' '; return s; };
    let m = hint >= 0 && hint < f.rows ? re.exec(row(hint)) : null;
    for (let r = 0; !m && r < f.rows; r++) if ((m = re.exec(row(r)))) hint = r;
    if (m) seen.add(m[1]);
}
// Each beat at more moments than it has changes, screen moves and line
// edits together, so each change shows at one of them.
for (let k = Math.floor(head.from / BEAT); k * BEAT <= head.to; k++) {
    let total = 1;
    if (recording) {
        recording.show((k + 0.5) * BEAT, true);
        const top = recording.marks[recording.marks.length - 1]; // its beat counts within the slice
        if (top.total > 0) total += top.total;
    }
    if (lines) total += lines.count(k * BEAT, false) - (k > 0 ? lines.count((k - 1) * BEAT, false) : 0);
    for (let i = 0; i < 2 * total; i++) look((k + (i + 0.5) / (2 * total)) * BEAT);
}
console.log([...seen].join('\n'));
"""


def lines_of(text):
    rows = [r.rstrip() for r in text.split("\n")]
    while rows and not rows[-1]:
        rows.pop()
    return rows


def stat_field(pid, n):
    return open("/proc/%d/stat" % pid).read().rsplit(")", 1)[1].split()[n - 3]


def run_one(binary, workload, seconds, home, size):
    """Runs one workload under one build; returns what was measured."""
    home.mkdir(parents=True)
    sync = home / "sync"
    sync.mkdir()
    env = dict(os.environ, HOME=str(home))
    cols, rows = size
    before = time.monotonic_ns()
    launch = subprocess.run(
        [binary, "-dt", "--size", str(cols), str(rows), "--name", "wl", "--", sys.executable, str(WORKLOADS),
         workload, "--seconds", str(seconds), "--sync", str(sync)], env=env, capture_output=True, text=True)
    found = re.search(r"PID (\d+)", launch.stdout + launch.stderr)
    if not found:
        raise RuntimeError("%s did not start: %s" % (binary, launch.stderr.strip()))
    # The broker opens the recording before it reports the program's PID,
    # so the recording begins while the launch runs. Moments are measured on
    # the monotonic clock from the middle of the launch: the wall clock can
    # jump (WSL2 sets it from the host), and the recorder counts on the
    # monotonic clock too.
    opened = (before + time.monotonic_ns()) // 2
    broker = int(stat_field(int(found.group(1)), 4))
    (sync / "go").write_text("")
    checks, k = [], 1
    while not (sync / "cpu").exists():
        cp = sync / ("cp-%d" % k)
        if not cp.exists():
            time.sleep(0.005)
            continue
        live = subprocess.run([binary, "screenshot", "wl"], env=env, capture_output=True, text=True).stdout
        ack = time.monotonic_ns()
        (sync / ("ack-%d" % k)).write_text("")
        checks.append({"k": k, "ack_s": (ack - opened) / 1e9, "live": lines_of(live)})
        k += 1
    try:
        _, _, usage = os.wait4(broker, 0)
        broker_cpu = usage.ru_utime + usage.ru_stime
    except ChildProcessError:
        raise RuntimeError("the broker of %s is not a child of the battery" % binary)
    wall = (time.monotonic_ns() - opened) / 1e9
    files = {}
    for f in (home / ".local/state/backmux").iterdir():
        suffix = f.name.split(".", 1)[1] if "." in f.name else f.name
        if f.is_file():
            files[suffix] = f.stat().st_size
            if suffix in ("thst", "th5"):
                files.setdefault("_paths", {})[suffix] = str(f)
    witness = (sync / "witness").read_text().split()
    return {"broker_cpu": broker_cpu, "workload_cpu": float((sync / "cpu").read_text()), "wall": wall,
            "files": files, "checks": checks, "witness": witness, "binary": binary, "env": env}


def recorded_screens(result, size, thst_text):
    """Read both representations with the same version of libth."""
    paths = result["files"].get("_paths", {})
    if "thst" not in paths or "th5" not in paths:
        raise ValueError("Expected a complete terminal recording")
    with open(paths["thst"], "rb") as archive:
        if archive.read(10) != b"THST0001\x05\0":
            raise ValueError("Unsupported recording format")
    screens = []
    for c in result["checks"]:
        # The workload holds its screen for 250 ms after acknowledgement.
        moment = "%.4f" % (c["ack_s"] + 0.1)
        text = subprocess.check_output([thst_text, paths["thst"], moment,
                                        "--size", "%dx%d" % size], text=True)
        screens.append(lines_of(text.partition("\n")[2]))
    return screens


def changes_kept(result, name, size):
    """Count distinct counter values in the exported player."""
    pattern = WITNESS.get(name)
    if not pattern:
        return None
    paths = result["files"]["_paths"]
    page = Path(paths["thst"]).with_suffix(".html")
    subprocess.run([result["binary"], "manager", "export", "wl", "html", str(page)],
                   env=result["env"], check=True)
    steps = subprocess.check_output(["node", "-e", STEPS, str(page), str(ROOT / "crates/libth/web"),
                                     pattern, str(size[0]), str(size[1])], text=True)
    seen = set(steps.split())
    shown = set(result["witness"])
    return {"shown": len(shown), "kept": len(shown & seen)}


def pairs(values):
    out = {}
    for v in values or []:
        label, _, path = v.partition("=")
        out[label] = os.path.abspath(path)
    return out


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--build", action="append", required=True, help="LABEL=BINARY, a build that records")
    ap.add_argument("--baseline", action="append", help="LABEL=BINARY, the same source recording nothing")
    ap.add_argument("--thst-text", default=ROOT / "target/release/examples/thst_text",
                    help="Path to the current libth thst_text executable")
    ap.add_argument("--only", help="workloads to run, by name, separated by commas")
    ap.add_argument("--seconds", action="append", default=[], help="NAME=S, or S for every workload")
    ap.add_argument("--size", default="120x40")
    ap.add_argument("--out", default="recorder-battery")
    args = ap.parse_args()
    if ctypes.CDLL(None, use_errno=True).prctl(36, 1, 0, 0, 0) != 0:  # PR_SET_CHILD_SUBREAPER
        sys.exit("recorder_battery.py: prctl(PR_SET_CHILD_SUBREAPER) failed")
    builds, baselines = pairs(args.build), pairs(args.baseline)
    size = tuple(int(n) for n in args.size.split("x"))
    seconds = dict(SECONDS)
    for s in args.seconds:
        if "=" in s:
            seconds[s.split("=")[0]] = float(s.split("=")[1])
        else:
            seconds.update({w: float(s) for w in ORDER if w not in ("flood",)})
    names = args.only.split(",") if args.only else ORDER
    out = Path(args.out).resolve()
    out.mkdir(parents=True, exist_ok=True)
    report = {"size": size, "builds": builds, "baselines": baselines, "workloads": {}}
    for name in names:
        jobs = [(label, path, False) for label, path in builds.items()]
        jobs += [(label, path, True) for label, path in baselines.items()]
        results = {}

        def work(label, path, base):
            home = out / "homes" / ("%s-%s%s-%d" % (name, label, "-baseline" if base else "", os.getpid()))
            results[(label, base)] = run_one(path, name, seconds.get(name, 30), home, size)

        threads = [threading.Thread(target=work, args=j) for j in jobs]
        for th in threads:
            th.start()
            if name in SOLO:
                th.join()
        for th in threads:
            th.join()
        entry = report["workloads"][name] = {}
        for label in builds:
            r = results[(label, False)]
            own = r["broker_cpu"] - r["workload_cpu"]
            b = results.get((label, True))
            screens = recorded_screens(r, size, args.thst_text)
            matched = sum(
                1 for c, s in zip(r["checks"], screens) if c["live"] == s)
            entry[label] = {
                "log": r["files"].get("log", 0), "thst": r["files"].get("thst", 0), "th5": r["files"].get("th5", 0),
                "left_over": sorted(s for s in r["files"] if s.endswith(("tail", "closing"))),
                "broker_cpu": own, "baseline_cpu": None if b is None else b["broker_cpu"] - b["workload_cpu"],
                "checkpoints": len(r["checks"]), "matched": matched, "wall": r["wall"],
                "changes": changes_kept(r, name, size)}
            if matched < len(r["checks"]):
                for c, s in zip(r["checks"], screens):
                    if c["live"] != s:
                        entry[label].setdefault("first_mismatch", {"k": c["k"], "live": c["live"], "recorded": s})
                        break
        print(row_text(name, entry, list(builds)), flush=True)
    (out / "report.json").write_text(json.dumps(report, indent=1))
    print("\nreport: %s" % (out / "report.json"))


def capture(e):
    return e["broker_cpu"] - (e["baseline_cpu"] or 0.0)


def row_text(name, entry, labels):
    parts = ["%-11s" % name]
    for label in labels:
        e = entry[label]
        rec = e["thst"] + e["th5"]
        check = "-" if e["matched"] is None else "%d/%d" % (e["matched"], e["checkpoints"])
        kept = e.get("changes")
        kept = ", changes kept %d/%d" % (kept["kept"], kept["shown"]) if kept else ""
        parts.append("%s: %9s B (thst %s, th5 %s) capture %6.3f s, screens %s%s%s" % (
            label, format(rec, ","), format(e["thst"], ","), format(e["th5"], ","), capture(e), check, kept,
            " LEFT " + ",".join(e["left_over"]) if e["left_over"] else ""))
    if len(labels) == 2:
        a, b = (entry[label] for label in labels)
        size_a, size_b = a["thst"] + a["th5"], b["thst"] + b["th5"]
        ratio = size_b / size_a if size_a else float("nan")
        cpu = capture(b) / capture(a) if capture(a) > 0 else float("nan")
        parts.append("%s/%s: size %.2f, capture CPU %.2f" % (labels[1], labels[0], ratio, cpu))
    return "\n  ".join(parts)


if __name__ == "__main__":
    main()
