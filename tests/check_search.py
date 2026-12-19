"""Exercise a Backmux executable in a disposable store and save verification artifacts."""
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

sys.dont_write_bytecode = True
from search_workload import workload

binary = Path(shutil.which(sys.argv[1])).resolve()
output = Path(sys.argv[2]).resolve()
output.mkdir(exist_ok=True, parents=True)
root = Path(__file__).resolve().parents[1]
home = tempfile.TemporaryDirectory()
env = {k: v for k, v in os.environ.items() if not k.startswith("BACKMUX_")}
env.update(HOME=home.name, PATH=str(binary.parent) + ":" + env["PATH"])


def bm(*args):
    return subprocess.check_output([binary, *args], env=env, text=True, timeout=30).strip()


def wait(name, text):
    try:
        bm("wait", name, "--match", text, "--timeout", "10000")
    except subprocess.SubprocessError:
        print(bm("screenshot", name))
        raise


def send(name, *args):
    bm("send", name, *args)


def capture(name, file):
    bm("screenshot", name, "--image", output / (file + ".png"))
    (output / (file + ".txt")).write_text(bm("screenshot", name))


def start(name, *args, width=100):
    return bm("-dit", "--name", name, "--size", str(width), "24", "--", *args)


def play(name, target, width=100):
    start(name, "bash", "--norc", width=width)
    send(name, "backmux manager play " + target, "--enter")
    wait(name, "PAUSED")


def exercise():
    start("audit", "python3", root / "tests/search_workload.py")
    assert bm("wait", "audit", "--timeout", "10000") == "0"
    data = list(workload())
    (output / "oracle.json").write_text(json.dumps(data))
    for kind in ("audit", "guide"):
        cues = ["--presentation", root / "docs/search/presentation.json"] if kind == "guide" else []
        bm("manager", "export", "audit", "html", output / (kind + ".html"), "--no-crt", *cues)
    play("player", "audit")
    for edge in ("Home", "End"):
        send("player", "-k", edge, "f", "-k", "C-r", "marker")
        wait("player", "marker  Ready")
        rows = bm("screenshot", "player").splitlines()
        assert [r for r in rows if r.startswith("marker")] == [r for r in data if "marker" in r], rows
        send("player", "-k", "Escape")
        wait("player", "PAUSED")
    send("player", "f", "-k", "C-r", "--text", "CHECKSUM, mismatch")
    wait("player", "CHECKSUM, mismatch  Ready")
    wait("player", "ledger-07")
    send("player", "-k", "C-c")
    wait("player", "PAUSED")
    send("player", "f", "-k", "C-r")
    for ch in "errors":
        send("player", ch)
    wait("player", "errors  No matches")
    send("player", "-k", "Backspace", "-k", "Backspace", "r", "-k", "Home")
    wait("player", "error  Ready")
    wait("player", "#0000")
    send("player", "-k", "C-z")
    wait("player", "Nothing to undo")
    send("player", "-k", "C-g", "999999", "--enter")
    wait("player", "Match unavailable")
    send("player", "-k", "Home")
    wait("player", "error  Ready")
    capture("player", "native-results")
    send("player", "--mouse", "click,6,0,1")
    wait("player", "Exclusions 1")
    send("player", "-k", "Insert")
    wait("player", "Exclusions 2")
    wait("player", "checksum mismatch")
    capture("player", "native-filter")
    send("player", *(["-k", "Backspace"] * 4))
    wait("player", "Find e  Ready  Exclusions 2")
    send("player", "rror")
    wait("player", "Find error  Ready  Exclusions 2")
    wait("player", "checksum mismatch")
    send("player", "--enter")
    wait("player", "PAUSED")
    wait("player", "comparing destination")
    capture("player", "native-seek")
    send("player", "f")
    wait("player", "Exclusions 2")
    send("player", "-k", "C-z")
    wait("player", "Exclusions 1")
    send("player", "-k", "C-h")
    wait("player", "Search controls")
    capture("player", "help100")
    send("player", "-k", "C-h", "-k", "Escape")
    wait("player", "PAUSED")
    send("player", "-k", "End")
    wait("player", "transfer audit complete")
    seq = bm("send", "player", "f", "-k", "C-r", "checksum", "--enter", "--seq")
    bm("wait", "player", "--since", seq, "--match", "PAUSED", "--timeout", "10000")
    wait("player", "comparing destination")
    send("player", "-k", "End")
    wait("player", "transfer audit complete")
    send("player", "--mouse", "click,6,5,3")
    wait("player", "History")
    send("player", "complete")
    wait("player", "complete  Ready")
    send("player", "-k", "C-b")
    wait("player", "complete  No matches")
    send("player", "-k", "C-p")
    wait("player", "complete  Ready")
    start("side", "python3", root / "tests/adjacent_regions.py", width=60)
    wait("side", "DONE")
    send("side", "--enter")
    bm("wait", "side", "--timeout", "5000")
    bm("manager", "export", "side", "html", output / "side.html", "--no-crt")
    play("regions", "side", width=80)
    send("regions", "fL3")
    wait("regions", "L3  Ready")
    assert [s.split() for s in bm("screenshot", "regions").splitlines()[:10]] == [[f"L{i}",f"R{i}"] for i in range(30,40)]
    assert bm("screenshot", "regions").count("L35") == 1
    send("regions", "-k", "Escape")
    wait("regions", "PAUSED")
    send("regions", "-k", "End")
    wait("regions", "R30")
    send("regions", "--mouse", "click,53,12,3")
    wait("regions", "History")
    send("regions", "-k", "C-h")
    wait("regions", "Search controls")
    send("regions", "-k", "C-h", "-k", "C-f")
    wait("regions", "Find   Ready")
    send("regions", "-k", "Escape")
    wait("regions", "PAUSED")
    send("regions", "--mouse", "click,4,5,3")
    wait("regions", "History")
    send("regions", "L35")
    wait("regions", "L35  Ready")
    for token in ("L35", "R35"):
        assert token in bm("screenshot", "regions"), token
    capture("regions", "native-region")
    send("regions", "--enter")
    wait("regions", "PAUSED")
    wait("regions", "L39")
    send("regions", "f")
    wait("regions", "History L35")
    send("regions", "-k", "C-h")
    wait("regions", "Search controls")
    capture("regions", "help80")
    start("live", "bash", "--norc")
    send("live", "echo FIRST_MARK", "--enter")
    wait("live", "FIRST_MARK")
    start("outer", "bash", "--norc")
    send("outer", "backmux attach live", "--enter")
    wait("outer", "FIRST_MARK")
    send("outer", "-k", "C-Space", "f")
    wait("outer", "Find ")
    send("outer", "MARK")
    wait("outer", "MARK  Ready")
    send("live", "echo NEXT_MARK", "--enter")
    wait("outer", "NEXT_MARK")
    capture("outer", "native-live")
    send("outer", "-k", "Home")
    wait("outer", "MARK  Ready")
    send("live", "for n in {1..50}; do echo ARRIVAL_MARK$n; done", "--enter")
    wait("live", "ARRIVAL_MARK50")
    wait("outer", "ARRIVAL_MARK10")
    assert "FIRST_MARK" in bm("screenshot", "outer")
    send("outer", "-k", "End")
    wait("outer", "ARRIVAL_MARK50")
    start("logterm", "bash", "--norc")
    send("logterm", "backmux logs --view audit", "--enter")
    wait("logterm", "Log viewer")
    send("logterm", "checksum")
    wait("logterm", "1 match")
    send("logterm", *(["-k", "Backspace"] * 6))
    wait("logterm", "Filter: ch")
    expected = sum("ch" in row.lower() for row in data)
    wait("logterm", f"{expected} matches")
    send("logterm", "ecksum")
    wait("logterm", "1 match")
    send("logterm", "--enter")
    wait("logterm", "PAUSED")
    wait("logterm", "checksum mismatch")
    send("logterm", "-k", "Escape")
    wait("logterm", "Filter: checksum")
    start("following", "bash", "--norc")
    send("following", "backmux logs --view --follow live", "--enter")
    wait("following", "Log viewer")
    send("following", "LATER")
    wait("following", "Filter: LATER")
    send("live", "echo LATER_RECORD", "--enter")
    wait("following", "LATER_RECORD")
    pids = []
    for proc in Path("/proc").glob("[0-9]*"):
        try:
            if f"HOME={home.name}".encode() not in (proc/"environ").read_bytes().split(b"\0"):
                continue
            exe = proc/"exe"
            if "backmux" in str(exe.readlink()):
                assert exe.samefile(binary), exe
                pids.append(proc.name)
        except (FileNotFoundError, PermissionError, ProcessLookupError):
            continue
    assert pids
    print(binary, bm("--version"), "verified PIDs", *pids)


try:
    exercise()
finally:
    for name in ("following", "logterm", "outer", "live", "regions", "side", "player", "audit"):
        subprocess.run([binary, "end", name], env=env, capture_output=True, timeout=10)
        # A broker can still be sealing its last beat when the end request
        # returns. Wait for the exit event before removing the temporary store.
        subprocess.run([binary, "wait", name, "--exit", "--timeout", "5000"],
                       env=env, capture_output=True, timeout=10)
    home.cleanup()
