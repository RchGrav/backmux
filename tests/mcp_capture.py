"""Read individual pixels from Backmux PNG captures."""
import struct
import subprocess
import zlib


def pixel_reader(data):
    assert data.startswith(b"\x89PNG\r\n\x1a\n")
    width, height = struct.unpack(">II", data[16:24])
    pos, compressed = 8, bytearray()
    while pos < len(data):
        size, = struct.unpack_from(">I", data, pos)
        if data[pos+4:pos+8] == b"IDAT":
            compressed.extend(data[pos+8:pos+8+size])
        pos += size + 12
    raw = zlib.decompress(compressed)
    stride = 3 * width + 1
    assert len(raw) == stride * height
    assert set(raw[::stride]) == {1}, "Expected the PNG Sub filter"

    def pixel(x, y):
        start = y * stride + 1
        return tuple(sum(raw[start + c:start + 3 * (x + 1):3]) % 256 for c in range(3))
    return pixel


def capture(target, *flags):
    from mcp_driver import binary
    return subprocess.check_output([binary, "screenshot", target, "--image", "-", *flags], timeout=10)
