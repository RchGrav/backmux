"""Observe real supervisor effects without timer-based polling."""
import ctypes
import json
import os
from pathlib import Path
import select
import subprocess
import sys
import time


def until(predicate):
    directories = list(Path(os.environ["XDG_STATE_HOME"]).rglob("tasks"))
    assert directories
    if sys.platform.startswith("linux"):
        libc = ctypes.CDLL(None)
        fd = libc.inotify_init1(os.O_NONBLOCK | os.O_CLOEXEC)
        assert fd >= 0
        for path in directories:
            assert libc.inotify_add_watch(fd, bytes(path), 0x000003C6) >= 0
        def consume():
            os.read(fd, 65536)
        close = lambda: os.close(fd)
    else:
        queue = select.kqueue()
        handles = [os.open(d, os.O_RDONLY) for d in directories]
        queue.control([select.kevent(h, filter=select.KQ_FILTER_VNODE,
                       flags=select.KQ_EV_ADD | select.KQ_EV_CLEAR,
                       fflags=select.KQ_NOTE_WRITE) for h in handles], 0)
        fd = queue.fileno()
        def consume():
            queue.control(None, 10, 0)
        def close():
            queue.close()
            for h in handles:
                os.close(h)
    try:
        end = time.monotonic() + 15
        while not predicate():
            assert select.select([fd], [], [], max(0, end - time.monotonic()))[0], "Missing journal event"
            consume()
    finally:
        close()


def supervise(binary, api, expected, **args):
    baseline = len(api("todo.runs")["runs"])
    proc = subprocess.Popen([binary, "api", "todo.run", json.dumps(args)],
                            stdout=subprocess.PIPE, text=True)
    def finished():
        assert proc.poll() is None
        rows = api("todo.runs")["runs"][baseline:]
        if not expected:
            status = api("todo.status")
            return status["supervisor"]["active"] and (Path.cwd().name != "cleanup" or all(
                row["status"] == "removed" for row in status["workspaces"]))
        return sorted(row["status"] for row in rows) == sorted(expected)
    try:
        until(finished)
        api("todo.stop")
        out, _ = proc.communicate(timeout=10)
        assert not proc.returncode, out
        return json.loads(out)["data"]
    except Exception:
        print([(r["id"],r["status"],r["output"] and r["output"][:100])
               for r in api("todo.runs")["runs"][baseline:]], file=sys.stderr)
        raise
    finally:
        if proc.poll() is None:
            proc.kill()
            proc.wait()


def check_companions(binary, api, checkout, issue):
    import base64
    skills = checkout / ".agents/skills"
    checker = skills / "backmux-push/pr_body.py"
    body = Path("body.md").resolve()
    valid = "#### Context\n\nContext\n\n#### TL;DR\n\nChange\n\n#### Summary\n\n- Item\n\n#### Alternatives\n\n- Other\n\n#### Test Plan\n\n- [x] Checked"
    for sample in [valid, valid.replace("#### Summary", "### Summary"), valid + "\n<!-- -->",
                   valid.replace("- Item", "Item"), valid.replace("[x] ", ""),
                   valid.replace("\n\nContext", "\n\n"), valid.replace("#### Summary", "#### Alternatives")
                   .replace("#### Alternatives\n\n- Other", "#### Summary\n\n- Other")]:
        body.write_text(sample)
        result = subprocess.run([sys.executable, checker, "--file", body], cwd=checkout, capture_output=True)
        assert (result.returncode == 0) == (sample == valid), (sample, result.stderr)
    tools = Path("tools").resolve()
    tools.mkdir()
    (tools / "backmux").symlink_to(binary)
    clip = Path("clip.mp4").resolve()
    clip.write_bytes(bytes(range(256)) * 110)
    url = subprocess.check_output([sys.executable, skills / "backmux-todo/media.py", str(issue), clip],
                                  cwd=checkout, text=True, env=dict(os.environ, PATH=f"{tools}:{os.environ['PATH']}"))
    key = url.strip().split("/")[-1]
    assert url.strip() == f"backmux://todo/{issue}/assets/{key}"
    data = bytearray()
    while True:
        row = api("todo.asset", id=issue, asset=key, offset=len(data))
        data.extend(base64.b64decode(row["content"]))
        if row["next"] is None:
            break
        assert row["next"] == len(data)
    assert data == clip.read_bytes()
    assert api("script.run",source=f'todo.asset(id={issue},asset="{key}")["size"]')["value"] == len(data)
    print("PR template validation, media upload and Monty retrieval passed")
