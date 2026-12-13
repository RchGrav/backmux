"""Produce a recording with two repeating errors and one failed transfer."""
import sys


def workload():
    yield "marker START   transfer audit   east / west"
    for i in range(4096):
        if i in (1, 133, 2047, 2048, 2049, 3962, 4094):
            yield f"marker checkpoint {i:04d}"
        if i == 2783:
            yield "audit   #2783   comparing destination and source"
            yield "error   #2783   checksum mismatch   ledger-07   transfer halted"
            yield "audit   #2783   retained source copy"
        elif i % 11 == 0:
            yield f"error   #{i:04d}   worker retry   cache unavailable"
        elif i % 13 == 0:
            yield f"error   #{i:04d}   gateway timeout   reconnect scheduled"
        elif i % 17 == 0:
            yield "audit   replicated batch"
        else:
            yield f"sent    #{i:04d}   shard {i % 16:02d}   replicated {i % 91 + 10} blocks"
    yield "marker END   transfer audit complete"


if __name__ == "__main__":
    for line in workload():
        print(line)
        if "--live" in sys.argv and "checkpoint" in line:
            sys.stdout.flush()
            sys.stdin.readline()
