"""Wait for an atomic replacement, creation, append or removal in a test store."""
from contextlib import ExitStack
from pathlib import Path
import argparse
import ctypes
import errno
import os
import select
import sys
import time


def observe(stack):
    if sys.platform == "darwin":
        queue = select.kqueue()
        stack.callback(queue.close)

        def watch(path):
            try:
                fd = os.open(path, getattr(os, "O_EVTONLY", 0x8000))
            except FileNotFoundError:
                return False
            stack.callback(os.close, fd)
            flags = select.KQ_NOTE_WRITE | select.KQ_NOTE_EXTEND | select.KQ_NOTE_RENAME | select.KQ_NOTE_DELETE
            queue.control([select.kevent(fd, filter=select.KQ_FILTER_VNODE,
                                         flags=select.KQ_EV_ADD | select.KQ_EV_CLEAR, fflags=flags)], 0, 0)
            return True

        return watch, watch, lambda seconds: queue.control(None, 1, seconds)

    libc = ctypes.CDLL(None, use_errno=True)
    fd = libc.inotify_init1(os.O_CLOEXEC | os.O_NONBLOCK)
    if fd < 0:
        raise OSError(ctypes.get_errno(), "inotify_init1 failed")
    stack.callback(os.close, fd)

    def watch(directory):
        # Modify, close after writing, move, create or remove an entry or the directory.
        mask = 0x2 | 0x8 | 0x40 | 0x80 | 0x100 | 0x200 | 0x400 | 0x800
        if libc.inotify_add_watch(fd, os.fsencode(directory), mask) >= 0:
            return True
        code = ctypes.get_errno()
        if code == errno.ENOENT:
            return False
        raise OSError(code, os.strerror(code), directory)

    # Linux reports changes to files through the directory watch.
    return watch, lambda path: True, lambda seconds: select.select([fd], [], [], seconds)[0]


def matches(args, path):
    if args.absent:
        return False
    if args.contains is not None or args.without is not None:
        data = path.read_bytes()
        if args.contains is not None and args.contains.encode() not in data:
            return False
        if args.without is not None and args.without.encode() in data:
            return False
    if args.lines:
        with path.open("rb") as f:
            if sum(1 for line in f if line.strip()) < args.lines:
                return False
    return True


def wait_for(args):
    deadline = time.monotonic() + args.timeout
    pattern = args.path.absolute()
    while time.monotonic() < deadline:
        with ExitStack() as stack:
            directory, file, wait = observe(stack)
            # The path may appear while arming a parent. Descend again
            # before checking the files so a later append cannot be missed.
            missing = []
            parent = pattern.parent
            while not directory(parent):
                missing.append(parent)
                parent = parent.parent
            for entry in reversed(missing):
                if not directory(entry):
                    break
            candidates = list(pattern.parent.glob(pattern.name))
            if args.absent and not candidates:
                return pattern
            for path in candidates:
                try:
                    if file(path) and matches(args, path):
                        return path
                except FileNotFoundError:
                    pass
            left = deadline - time.monotonic()
            if left <= 0 or not wait(left):
                break
    sys.exit(f"Timed out waiting for {pattern}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("path", type=Path)
    parser.add_argument("--timeout", type=float, default=10)
    parser.add_argument("--absent", action="store_true")
    parser.add_argument("--lines", type=int)
    parser.add_argument("--contains")
    parser.add_argument("--without")
    parser.add_argument("--print-path", action="store_true")
    args = parser.parse_args()
    result = wait_for(args)
    if args.print_path:
        print(result)
