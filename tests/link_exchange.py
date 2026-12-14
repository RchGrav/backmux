"""Exercise the stream from remote serve through the test user's store."""
from contextlib import ExitStack, contextmanager
from pathlib import Path
from tempfile import TemporaryDirectory
import json
import os
import signal
import subprocess
import sys


binary, case = sys.argv[1:]
store = Path.home() / ".local/state/backmux"


def command(*args):
    return subprocess.run([binary, *args], check=True, stdout=subprocess.PIPE).stdout.strip()


def read_until(stream, prefix):
    for line in stream:
        if line.startswith(prefix):
            return line.rstrip(b"\n")
    raise AssertionError(f"Connection ended before {prefix!r}")


@contextmanager
def serve(host):
    p = subprocess.Popen([binary, "remote", "serve", "--link", host],
                         stdin=subprocess.PIPE, stdout=subprocess.PIPE)
    try:
        yield p.stdout
    finally:
        p.stdin.close()
        try:
            result = p.wait(timeout=5)
        except subprocess.TimeoutExpired:
            p.kill()
            p.wait()
            raise
        finally:
            p.stdout.close()
        assert result == 0, result


def identity(stream):
    name = read_until(stream, b"you ")[4:].decode()
    machine = read_until(stream, b"machine ")[8:].decode()
    read_until(stream, b"end")
    return name, machine


def reservations():
    def reserve(base, n):
        suffix = "" if n == 1 else f"-{n}"
        name = base[:64 - len(suffix)] + suffix
        command("remote", "add", name, "--", "/bin/true")

    for n in range(1, 10):
        reserve("east", n)
    with ExitStack() as connections:
        streams = [connections.enter_context(serve("east")) for _ in range(5)]
        names, stores = zip(*(identity(stream) for stream in streams))
        assert sorted(names) == [f"east-{n}" for n in range(10, 15)], names
        assert len(set(stores)) == 1, stores

    command("msg", "reader@east-10", "held until reconnect")
    queue = store / "links/east-10.queue"
    held, = queue.glob("*.msg")
    with serve("east-10") as other:
        assert identity(other)[0] == "east-10-2"
        assert held.read_bytes().endswith(b"held until reconnect")
    with serve("east") as original:
        assert identity(original) == ("east-10", stores[0])
    base = "l" * 64
    reserve(base, 1)
    with serve(base) as other:
        assert identity(other)[0] == "l" * 62 + "-2"


def updates():
    command("config", "set", "chat-name", "sam")
    with serve("west") as stream:
        identity(stream)
        assert read_until(stream, b"person ") == b"person sam"
        command("config", "set", "chat-name", "lee")
        assert read_until(stream, b"person ") == b"person lee"
        for msg in ("first", "second"):
            command("msg", "lee", msg)
            line = read_until(stream, b"c lee ")
            assert bytes.fromhex(line.split()[-1].decode()) == msg.encode(), line
        command("config", "set", "chat-name", "pat")
        assert read_until(stream, b"person ") == b"person pat"
        command("msg", "pat", "third")
        line = read_until(stream, b"c lee ")
        assert bytes.fromhex(line.split()[-1].decode()) == b"third", line
        layouts = Path.home() / ".config/backmux/layouts"
        layouts.mkdir(exist_ok=True)
        tmp = layouts / ".panel.tmp"
        tmp.write_text("# Backmux layout 7\nview 0 0\n")
        tmp.rename(layouts / "panel")
        assert read_until(stream, b"y panel ") == b"y panel view 0 0"
        read_until(stream, b"end")
        (layouts / "panel").unlink()
        read_until(stream, b"list")
        for line in stream:
            if line == b"end\n":
                break
            assert not line.startswith(b"y panel "), line
        else:
            raise AssertionError("Layout list ended early")


    command("config", "set", "chat-name", "tay")
    with serve("west") as stream:
        identity(stream)
        history = [read_until(stream, b"h ").split() for _ in range(3)]
        assert [row[1] for row in history] == [b"lee"] * 3, history
        assert [bytes.fromhex(row[-1].decode()) for row in history] == [b"first", b"second", b"third"]


def backlog():
    # The history from several logs can exceed one 256 KiB exchange.
    chat = store / "chat"
    chat.mkdir(parents=True, exist_ok=True)
    text = b"61" * 16384
    for i in range(10):
        (chat / f"agent{i}.log").write_bytes(b"123 > alex " + text + b"\n")
    with serve("west") as stream:
        identity(stream)
        seen = [read_until(stream, b"h ").split()[1] for _ in range(10)]
        assert len(set(seen)) == 10, seen


def duplex():
    # The response must not depend on which side starts reading first.
    # A 1,024-record list here ends two bytes before the old buffer limit.
    with TemporaryDirectory(dir=Path.home()) as home:
        env = dict(os.environ, HOME=home, BACKMUX_TEST_INVOKING_HOME=home)
        subprocess.run([binary, "run", "--name", "seed", "--", "/bin/true"], env=env, check=True)
        folder = Path(home) / ".local/state/backmux"
        seed, = folder.glob("*.json")
        record = json.loads(seed.read_bytes())
        seed.unlink()
        ids = {f"{i + 400:012x}" for i in range(1024)}
        for i, key in enumerate(ids):
            row = dict(record, id=key, run_id=key, name="row" + key, argv=["x" * (214 - int(i < 32))])
            (folder / f"{key}.json").write_text(json.dumps(row))
        remote = b"list\nmachine 1234567890abcdef\n"
        remote += b"".join(f"p {key} ended 0 row{key} - {'y' * 224}\n".encode() for key in ids)
        remote += b"end\nperson sam\nperson jo\n"
        subprocess.run([binary, "config", "set", "chat-name", "sam"], env=env, check=True)
        p = subprocess.Popen([binary, "remote", "serve", "--link", "desk"],
                             stdin=subprocess.PIPE, stdout=subprocess.PIPE, env=env)
        try:
            assert p.stdout.readline() == b"you desk\n"
            # Write more than a pipe can hold before draining the local list.
            p.stdin.write(remote)
            p.stdin.flush()
            assert p.stdout.readline() == b"list\n"
            rows = set()
            for line in p.stdout:
                if line == b"end\n":
                    break
                if line.startswith(b"p "):
                    rows.add(line.split()[1].decode())
            assert rows == ids, len(rows)
            read_until(p.stdout, b"person jo")
            stored = (folder / "links/desk.list").read_text().splitlines()
            assert {r.split()[1] for r in stored if r.startswith("p ")} == ids
        finally:
            p.terminate()
            try:
                p.wait(timeout=5)
            except subprocess.TimeoutExpired:
                p.kill()
                p.wait()
                raise
            finally:
                p.stdin.close()
                p.stdout.close()
        assert p.returncode == 0, p.returncode


def timeout(signum, frame):
    raise TimeoutError(f"Timed out during {case}")


signal.signal(signal.SIGALRM, timeout)
signal.alarm(25)
{"reservations": reservations, "updates": updates, "backlog": backlog, "duplex": duplex}[case]()
