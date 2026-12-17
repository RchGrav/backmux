"""Measure the local PTY's reported dimensions without attaching a renderer."""

import fcntl
import os
import struct
import termios


def measure():
    master, slave = os.openpty()
    try:
        for cols, rows in (
            (480, 135), (500, 200), (1000, 400), (1200, 500),
            (2000, 1000), (4000, 2000), (32768, 512), (65535, 65535),
        ):
            request = struct.pack("@4H", rows, cols, 0, 0)
            fcntl.ioctl(master, termios.TIOCSWINSZ, request)
            response = fcntl.ioctl(slave, termios.TIOCGWINSZ, bytes(len(request)))
            actual = struct.unpack("@4H", response)
            if actual[:2] != (rows, cols):
                raise ValueError((rows, cols, actual))
            print(f"PTY returned {actual[1]} columns and {actual[0]} rows")
    finally:
        os.close(slave)
        os.close(master)


if __name__ == "__main__":
    measure()
