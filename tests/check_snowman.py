"""Check BM-128 through Backmux's real ANSI, terminal and PNG render path."""
import struct
import sys
from pathlib import Path

from mcp_capture import pixel_reader


def check(data):
    # Default ruler and scale 2 for a 100x30 capture (src/screen/render.c).
    width, height = struct.unpack(">II", data[16:24])
    assert width == 1668 and height >= 1044, (width, height)
    pixel = pixel_reader(data)

    def foreground(row, col):
        # Sample all eight potential dot centers. The figure occupies a
        # dark, text-free part of the shell, so take the brightest dot.
        x, y = 68 + 16 * col, 84 + 32 * row
        return max((pixel(x + dx, y + dy)
                    for dy in (4, 12, 20, 28) for dx in (4, 12)), key=sum)

    scarf, nose, white = set(), set(), 0
    for row in range(22, 29):
        for col in range(69, 72):
            r, g, b = foreground(row, col)
            if r >= 190 and r > g + 80 and g < 100:
                scarf.add(row)
            if r >= 220 and g >= 100 and b < 80:
                nose.add(row)
            if row >= 25 and b >= 190 and abs(r - g) <= 25:
                white += 1

    print(f"Snowman scarf rows {scarf}, nose rows {nose}, white torso cells {white}/12")
    assert len(scarf) == 1 and max(scarf) < 25, "scarf missing or bleeding into torso"
    assert nose and max(nose) < min(scarf), "carrot must appear above scarf"
    assert white >= 9, "torso lost snow color"


if __name__ == "__main__":
    check(Path(sys.argv[1]).read_bytes())
