"""Workspace operations on a Symphony SSH worker. Communicate over SSH stdio."""
import json
import os
from pathlib import Path
import select
import shutil
import signal
import socket
import subprocess
import sys
import tempfile


def ensure(condition):
    if not condition:
        raise ValueError("Remote workspace identity or path changed")


def deploy(path, files):
    for relative, text in files.items():
        target = path / relative
        ensure(target.is_relative_to(path) and ".." not in target.parts)
        directory = path
        for component in Path(relative).parts[:-1]:
            directory /= component
            directory.mkdir(mode=0o700, exist_ok=True)
            ensure(directory.resolve() == directory)
        try:
            with target.open("x") as f:
                f.write(text)
        except FileExistsError:
            ensure(not target.is_symlink() and target.is_file() and target.read_text() == text)


def serve(path):
    # The remote holder keeps this listener alive through SSH reconnects.
    # Unwind the temporary directory on an explicit stop.
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(0))
    with tempfile.TemporaryDirectory(prefix="bm-todo-") as tmp, socket.socket(socket.AF_UNIX) as listener:
        address = str(Path(tmp) / "api")
        listener.bind(address)
        listener.listen(8)
        pointer = path / ".agents/skills/backmux-todo/.relay"
        pointer.unlink(missing_ok=True)
        with pointer.open("x") as target:
            target.write(address)
        print(json.dumps({"address": address}), flush=True)
        while True:
            available, _, _ = select.select([listener, sys.stdin], [], [])
            if sys.stdin in available:
                return
            with listener.accept()[0] as client:
                client.settimeout(15)
                try:
                    request = client.makefile("rb").readline(1024 * 1024)
                    if not request.endswith(b"\n"):
                        continue
                    sys.stdout.buffer.write(request)
                    sys.stdout.buffer.flush()
                    response = sys.stdin.buffer.readline()
                    if not response:
                        return
                    client.sendall(response)
                except (TimeoutError, ConnectionError):
                    continue


def stage_files(path, files, remove):
    staged = []
    for relative in remove or []:
        rel = Path(relative)
        ensure(not rel.is_absolute() and ".." not in rel.parts)
        target = path / rel
        if target.exists() or target.is_symlink():
            ensure(not target.is_dir())
            target.unlink(missing_ok=True)
    for relative, text in (files or {}).items():
        rel = Path(relative)
        ensure(not rel.is_absolute() and ".." not in rel.parts and len(rel.parts) > 0)
        directory = path
        for component in rel.parts[:-1]:
            directory /= component
            directory.mkdir(mode=0o700, exist_ok=True)
            ensure(directory.resolve() == directory)
        target = path / rel
        ensure(not target.is_symlink())
        tmp = target.parent / f".{target.name}.{os.getpid()}.tmp"
        fd = os.open(tmp, os.O_WRONLY | os.O_CREAT | os.O_TRUNC | os.O_NOFOLLOW, 0o600)
        with os.fdopen(fd, "w", encoding="utf-8") as f:
            f.write(text)
            f.flush()
            os.fsync(f.fileno())
        os.replace(tmp, target)
        staged.append(relative)
    return staged


def read_rel_file(path, relative):
    rel = Path(relative)
    ensure(not rel.is_absolute() and ".." not in rel.parts and len(rel.parts) > 0)
    target = path / rel
    if target.is_symlink() or not target.is_file():
        return {"exists": False, "content": None}
    ensure(target.resolve().is_relative_to(path))
    with target.open("r", encoding="utf-8", errors="replace") as f:
        return {"exists": True, "content": f.read(65536)}


def main(request):
    os.umask(0o077)
    op = request["op"]
    if op == "share":
        import fcntl
        import uuid

        project = str(uuid.UUID(request["project"]))
        path = Path.home() / ".local/state/backmux/todo-links" / project
        directory = path / ".agents/skills/backmux-todo"
        directory.mkdir(parents=True, exist_ok=True, mode=0o700)
        ensure(directory.resolve() == directory)
        ensure(path.stat().st_uid == os.getuid() and not path.stat().st_mode & 0o077)
        with open(path / ".owner", "a") as owner:
            fcntl.flock(owner, fcntl.LOCK_EX | fcntl.LOCK_NB)
            serve(path)
        return
    raw = request["root"]
    if raw.startswith("$"):
        raw = os.environ[raw[1:]]
    root = Path(os.path.abspath(os.path.expanduser(raw)))
    ensure(root.resolve() == root and ".git" not in root.parts and root != Path("/"))
    if op == "discover" and not root.exists():
        print("[]", flush=True)
        return
    if op == "prepare":
        root.mkdir(parents=True, exist_ok=True)
    ensure(root.stat().st_uid == os.getuid() and not root.stat().st_mode & 0o022)
    if op == "discover":
        found = []
        for issue in request["ids"]:
            path = root / ("BM-" + str(int(issue)))
            if path.resolve() != path or not path.is_dir():
                continue
            meta = path.stat()
            if meta.st_uid != os.getuid():
                continue
            identity = f"{meta.st_dev}:{meta.st_ino}"
            binding = root / ("." + path.name + ".backmux")
            if binding.is_symlink():
                continue
            if binding.exists():
                if binding.read_text() != request["scope"] + ":" + identity:
                    continue
            elif raw == "/tmp/symphony_workspaces":
                continue
            found.append(dict(id=issue, path=str(path), identity=identity))
        print(json.dumps(found), flush=True)
        return
    key = "BM-" + str(int(request["id"]))
    path = root / key
    ensure(path.resolve() == path)
    created = op == "prepare" and not path.exists()
    remote_repo = request.get("remote_repo")
    if created:
        if remote_repo:
            ensure(isinstance(remote_repo, str) and not any(ord(c) < 32 for c in remote_repo))
            repo = Path(os.path.abspath(os.path.expanduser(remote_repo)))
            ensure(repo.is_dir())
            subprocess.run(
                ["git", "-C", str(repo), "worktree", "add", "--force", "-B", f"bm-{int(request['id'])}", str(path)],
                check=True,
                stdout=subprocess.DEVNULL,
                stderr=subprocess.PIPE,
                text=True,
            )
            os.chmod(path, 0o700)
        else:
            path.mkdir(mode=0o700)
    ensure(path.is_dir() and path.stat().st_uid == os.getuid())
    meta = path.stat()
    identity = f"{meta.st_dev}:{meta.st_ino}"
    if not created and (op != "prepare" or "identity" in request):
        ensure(request["identity"] == identity and str(path) == request["path"])
    binding = root / ("." + key + ".backmux")
    ensure(not binding.is_symlink())
    expected = request["scope"] + ":" + identity
    if binding.exists():
        ensure(binding.is_file() and binding.read_text() == expected)
    else:
        with binding.open("x") as f:
            f.write(expected)
    if op == "remove":
        if remote_repo and (path / ".git").is_file():
            repo = Path(os.path.abspath(os.path.expanduser(remote_repo)))
            subprocess.run(
                ["git", "-C", str(repo), "worktree", "remove", "--force", str(path)],
                check=False,
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
            )
        if path.exists():
            shutil.rmtree(path)
        binding.unlink()
    elif op == "stage":
        staged = stage_files(path, request.get("files"), request.get("remove"))
        print(json.dumps({"staged": sorted(staged), "path": str(path)}), flush=True)
        return
    elif op == "read_file":
        print(json.dumps(read_rel_file(path, request["file"])), flush=True)
        return
    elif op == "serve":
        deploy(path, request["files"])
        serve(path)
        return
    print(json.dumps({"created": created, "identity": identity, "path": str(path)}), flush=True)


if __name__ == "__main__":
    main(json.loads(sys.stdin.buffer.readline()))
