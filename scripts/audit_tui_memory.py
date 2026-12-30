#!/usr/bin/env python3
"""Read-only Linux Backmux audit. Do not emit command lines or user data."""
from collections import defaultdict
import json
import os
from pathlib import Path
import subprocess


def bm(*args):
    return json.loads(subprocess.check_output(["backmux", *args], timeout=10))


def main():
    brokers = set()
    for record in bm("list", "--json"):
        if not record["pid"] or not Path("/proc", str(record["pid"])).exists():
            continue
        try:
            for info in bm("inspect", record["id"]):
                if info.get("broker_pid"):
                    brokers.add(info["broker_pid"])
        except (subprocess.SubprocessError, ValueError):
            continue
    groups = defaultdict(lambda: dict(count=0, rss=0, pss=0, private=0))
    versions = {}
    skipped = 0
    for proc in Path("/proc").glob("[0-9]*"):
        try:
            if proc.stat().st_uid != os.getuid() or (proc / "comm").read_text().strip() != "backmux":
                continue
            exe = proc / "exe"
            stat = exe.stat()
            key = stat.st_dev, stat.st_ino
            args = (proc / "cmdline").read_bytes().split(b"\0")
            if int(proc.name) in brokers:
                role = "broker"
            elif args[1:2] == [b"web"]:
                role = "web"
            elif args[1:2] == [b"holder"]:
                role = "holder"
            elif os.readlink(proc / "fd/0").startswith("/dev/pts/"):
                role = "terminal-candidate"
            else:
                role = "unclassified"
            if key not in versions:
                # Read the literal from the mapped executable even after replacement.
                # Never execute a process based on its comm label.
                import re
                versions[key] = sorted({v.decode() for v in re.findall(
                    rb"0\.\d+\.\d+-[0-9a-f]{7,12}(?:-dirty)?", exe.read_bytes())})
            mem = {}
            for line in (proc / "smaps_rollup").read_text().splitlines()[1:]:
                field, value, *_ = line.split()
                mem[field] = int(value)
            if exe.stat().st_ino != key[1]:
                skipped += 1
                continue
            row = groups[role, tuple(versions[key])]
            row["count"] += 1
            row["rss"] += mem["Rss:"]
            row["pss"] += mem["Pss:"]
            row["private"] += mem["Private_Dirty:"] + mem["Private_Clean:"]
        except (OSError, IndexError, KeyError):
            skipped += 1
    print(json.dumps(dict(units="KiB", skipped=skipped, groups=[
        dict(role=r, versions=v, **mem) for (r, v), mem in sorted(groups.items())
    ])))


if __name__ == "__main__":
    main()
