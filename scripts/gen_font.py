#!/usr/bin/env python3
"""Generate crates/backmux/assets/font_pack.zst (BMF1) from GNU Unifont,
Noto Emoji (32x32 4bpp), and a subsetted OFL monospace TrueType font.

Usage:
  python3 -I scripts/gen_font.py --from-header src/screen/font_data.h \
      --ttf /tmp/DejaVuSansMono.ttf --out crates/backmux/assets/font_pack.zst

  python3 -I scripts/gen_font.py --emoji 'NotoEmoji[wght].ttf' \
      --ttf /tmp/DejaVuSansMono.ttf --out crates/backmux/assets/font_pack.zst \
      unifont-16.0.04.hex.gz unifont_upper-16.0.04.hex.gz
"""
import gzip
import os
import re
import struct
import subprocess
import sys

SCRIPT_DIR = os.path.dirname(os.path.abspath(__file__))
if SCRIPT_DIR not in sys.path:
    sys.path.insert(0, SCRIPT_DIR)

from ttf_subset import subset_ttf  # noqa: E402

# Six 100%-dense Unifont code-point ranges (61,821 glyphs total):
# Note 0x1F000..=0x1FBFF merges the former 0x1F000..=0x1FAFF and 0x1FB00..=0x1FBFF.
RANGES = [
    (0x0020, 0x007E),
    (0x00A0, 0xD7FF),
    (0xF900, 0xFFFD),
    (0x1CC00, 0x1CEBF),
    (0x1D400, 0x1D7FF),
    (0x1F000, 0x1FBFF),
]

EMOJI_PX = 32
SUBROWS = 8


def wanted(cp):
    return any(lo <= cp <= hi for lo, hi in RANGES)


def load_unifont(paths):
    seen = {}
    for path in paths:
        opener = gzip.open if path.endswith(".gz") else open
        with opener(path, "rt") as f:
            for line in f:
                cp_hex, _, bits = line.strip().partition(":")
                cp = int(cp_hex, 16)
                if wanted(cp) and len(bits) in (32, 64) and cp not in seen:
                    seen[cp] = bytes.fromhex(bits)
    return sorted(seen.items())


def load_from_header(header_path):
    """Extract existing Unifont glyphs and Noto Emoji masks from font_data.h."""
    txt = open(header_path, "r").read()
    m_cp = re.search(r"font_cp\[.*?\]\s*=\s*\{(.*?)\};", txt, re.S)
    m_off = re.search(r"font_off\[.*?\]\s*=\s*\{(.*?)\};", txt, re.S)
    m_bits = re.search(r"font_bits\[.*?\]\s*=\s*\{(.*?)\};", txt, re.S)
    m_ecp = re.search(r"emoji_cp\[.*?\]\s*=\s*\{(.*?)\};", txt, re.S)
    m_emask = re.search(r"emoji_mask\[.*?\]\s*=\s*\{(.*?)\};", txt, re.S)
    if not all((m_cp, m_off, m_bits, m_ecp, m_emask)):
        raise ValueError("Missing expected arrays in font_data.h")

    cps = [int(x, 16) for x in re.findall(r"0x[0-9a-fA-F]+", m_cp.group(1))]
    offs = [int(x[:-1], 16) for x in re.findall(r"0x[0-9a-fA-F]+u", m_off.group(1))]
    bits = bytes(int(x) for x in re.findall(r"\d+", m_bits.group(1)))
    glyphs = []
    for cp, raw_off in zip(cps, offs):
        off = raw_off & 0x7FFFFFFF
        length = 32 if (raw_off & 0x80000000) else 16
        glyphs.append((cp, bits[off : off + length]))

    ecps = [int(x, 16) for x in re.findall(r"0x[0-9a-fA-F]+", m_ecp.group(1))]
    emask = bytes(int(x) for x in re.findall(r"\d+", m_emask.group(1)))
    stride = EMOJI_PX * EMOJI_PX // 2
    emoji = [(ecp, emask[i * stride : (i + 1) * stride]) for i, ecp in enumerate(ecps)]
    return glyphs, emoji


# ---- TrueType (glyf) outlines for Noto Emoji regeneration -------------------


class TrueType:
    def __init__(self, path):
        self.d = d = open(path, "rb").read()
        (n,) = struct.unpack(">H", d[4:6])
        self.t = {
            d[12 + 16 * i : 16 + 16 * i].decode("latin1"): struct.unpack(
                ">II", d[20 + 16 * i : 28 + 16 * i]
            )
            for i in range(n)
        }
        head = self.t["head"][0]
        (self.upem,) = struct.unpack(">H", d[head + 18 : head + 20])
        self.long_loca = struct.unpack(">h", d[head + 50 : head + 52])[0] == 1
        hhea = self.t["hhea"][0]
        self.ascent, self.descent = struct.unpack(">hh", d[hhea + 4 : hhea + 8])
        (self.num_hmetrics,) = struct.unpack(">H", d[hhea + 34 : hhea + 36])
        self.cmap = self._cmap()

    def _cmap(self):
        d, base = self.d, self.t["cmap"][0]
        (n,) = struct.unpack(">H", d[base + 2 : base + 4])
        subs = {}
        for i in range(n):
            pid, eid, off = struct.unpack(">HHI", d[base + 4 + 8 * i : base + 12 + 8 * i])
            subs[(pid, eid)] = base + off
        out = {}
        for key in ((3, 10), (0, 4), (3, 1), (0, 3)):
            if key not in subs:
                continue
            o = subs[key]
            (fmt,) = struct.unpack(">H", d[o : o + 2])
            if fmt == 12:
                (ngroups,) = struct.unpack(">I", d[o + 12 : o + 16])
                for g in range(ngroups):
                    start, end, gid = struct.unpack(">III", d[o + 16 + 12 * g : o + 28 + 12 * g])
                    for cp in range(start, end + 1):
                        out.setdefault(cp, gid + cp - start)
            elif fmt == 4:
                (segx2,) = struct.unpack(">H", d[o + 6 : o + 8])
                seg = segx2 // 2
                ends = struct.unpack(">%dH" % seg, d[o + 14 : o + 14 + segx2])
                starts = struct.unpack(">%dH" % seg, d[o + 16 + segx2 : o + 16 + 2 * segx2])
                deltas = struct.unpack(">%dh" % seg, d[o + 16 + 2 * segx2 : o + 16 + 3 * segx2])
                ro_at = o + 16 + 3 * segx2
                ranges = struct.unpack(">%dH" % seg, d[ro_at : ro_at + segx2])
                for s in range(seg):
                    for cp in range(starts[s], ends[s] + 1):
                        if cp == 0xFFFF:
                            continue
                        if ranges[s] == 0:
                            gid = (cp + deltas[s]) & 0xFFFF
                        else:
                            at = ro_at + 2 * s + ranges[s] + 2 * (cp - starts[s])
                            (gid,) = struct.unpack(">H", d[at : at + 2])
                            if gid:
                                gid = (gid + deltas[s]) & 0xFFFF
                        if gid:
                            out.setdefault(cp, gid)
        return out

    def advance(self, gid):
        o = self.t["hmtx"][0] + 4 * min(gid, self.num_hmetrics - 1)
        return struct.unpack(">H", self.d[o : o + 2])[0]

    def _glyph_range(self, gid):
        loca = self.t["loca"][0]
        if self.long_loca:
            a, b = struct.unpack(">II", self.d[loca + 4 * gid : loca + 4 * gid + 8])
        else:
            a, b = (2 * v for v in struct.unpack(">HH", self.d[loca + 2 * gid : loca + 2 * gid + 4]))
        g = self.t["glyf"][0]
        return g + a, g + b

    def contours(self, gid, depth=0):
        start, end = self._glyph_range(gid)
        if start == end or depth > 8:
            return []
        d = self.d
        (ncont,) = struct.unpack(">h", d[start : start + 2])
        p = start + 10
        if ncont >= 0:
            ends = struct.unpack(">%dH" % ncont, d[p : p + 2 * ncont])
            p += 2 * ncont
            (ilen,) = struct.unpack(">H", d[p : p + 2])
            p += 2 + ilen
            npts = ends[-1] + 1 if ends else 0
            flags = []
            while len(flags) < npts:
                f = d[p]
                p += 1
                flags.append(f)
                if f & 8:
                    flags.extend([f] * d[p])
                    p += 1
            coords = []
            for short, same in ((2, 16), (4, 32)):
                v, vals = 0, []
                for f in flags:
                    if f & short:
                        delta = d[p]
                        p += 1
                        v += delta if f & same else -delta
                    elif not f & same:
                        v += struct.unpack(">h", d[p : p + 2])[0]
                        p += 2
                    vals.append(v)
                coords.append(vals)
            pts = [(coords[0][i], coords[1][i], bool(flags[i] & 1)) for i in range(npts)]
            out, s = [], 0
            for e in ends:
                out.append(pts[s : e + 1])
                s = e + 1
            return out
        out = []
        while True:
            flags, comp = struct.unpack(">HH", d[p : p + 4])
            p += 4
            if flags & 1:
                dx, dy = struct.unpack(">hh", d[p : p + 4])
                p += 4
            else:
                dx, dy = struct.unpack(">bb", d[p : p + 2])
                p += 2
            a, b, c, e = 1.0, 0.0, 0.0, 1.0
            if flags & 8:
                a = e = struct.unpack(">h", d[p : p + 2])[0] / 16384
                p += 2
            elif flags & 0x40:
                a, e = (v / 16384 for v in struct.unpack(">hh", d[p : p + 4]))
                p += 4
            elif flags & 0x80:
                a, b, c, e = (v / 16384 for v in struct.unpack(">hhhh", d[p : p + 8]))
                p += 8
            if not flags & 2:
                dx = dy = 0
            for cont in self.contours(comp, depth + 1):
                out.append([(a * x + c * y + dx, b * x + e * y + dy, on) for x, y, on in cont])
            if not flags & 0x20:
                return out


def flatten(contour, steps=6):
    n = len(contour)
    if n < 2:
        return []
    pts = []
    for i in range(n):
        x, y, on = contour[i]
        nx, ny, non = contour[(i + 1) % n]
        pts.append((x, y, on))
        if not on and not non:
            pts.append(((x + nx) / 2, (y + ny) / 2, True))
    k = next((i for i, q in enumerate(pts) if q[2]), None)
    if k is None:
        return []
    pts = pts[k:] + pts[:k]
    poly = [(pts[0][0], pts[0][1])]
    i, m = 1, len(pts)
    while i <= m:
        x, y, on = pts[i % m]
        if on:
            poly.append((x, y))
            i += 1
        else:
            x0, y0 = poly[-1]
            x2, y2, _ = pts[(i + 1) % m]
            for t in range(1, steps + 1):
                u = t / steps
                poly.append((
                    (1 - u) ** 2 * x0 + 2 * (1 - u) * u * x + u * u * x2,
                    (1 - u) ** 2 * y0 + 2 * (1 - u) * u * y + u * u * y2,
                ))
            i += 2
    return poly


def rasterize(polys, size):
    rows = size * SUBROWS
    crossings = [[] for _ in range(rows)]
    for poly in polys:
        for (x0, y0), (x1, y1) in zip(poly, poly[1:] + poly[:1]):
            if y0 == y1:
                continue
            w = 1 if y1 > y0 else -1
            if y0 > y1:
                x0, y0, x1, y1 = x1, y1, x0, y0
            first = max(0, int((y0 * SUBROWS) - 0.5) - 1)
            last = min(rows - 1, int(y1 * SUBROWS + 0.5) + 1)
            for r in range(first, last + 1):
                yc = (r + 0.5) / SUBROWS
                if y0 <= yc < y1:
                    crossings[r].append((x0 + (yc - y0) * (x1 - x0) / (y1 - y0), w))
    cov = [[0.0] * size for _ in range(size)]
    for r, xs in enumerate(crossings):
        if not xs:
            continue
        xs.sort()
        line = cov[r // SUBROWS]
        wind = 0
        for (xa, wa), (xb, _) in zip(xs, xs[1:]):
            wind += wa
            if wind == 0 or xb <= xa:
                continue
            xa, xb = max(0.0, xa), min(float(size), xb)
            if xb <= xa:
                continue
            pa, pb = int(xa), min(size - 1, int(xb))
            if pa == pb:
                line[pa] += (xb - xa) / SUBROWS
                continue
            line[pa] += (pa + 1 - xa) / SUBROWS
            for px in range(pa + 1, pb):
                line[px] += 1.0 / SUBROWS
            line[pb] += (xb - pb) / SUBROWS
    return cov


def wide_intervals(repo):
    path = os.path.join(repo, "third_party", "libvterm", "src", "fullwidth.inc")
    txt = open(path).read()
    return [(int(a, 16), int(b, 16)) for a, b in re.findall(r"\{\s*0x([0-9a-fA-F]+),\s*0x([0-9a-fA-F]+)\s*\}", txt)]


def load_emoji(path):
    repo = os.path.join(SCRIPT_DIR, "..")
    wide = wide_intervals(repo)
    tt = TrueType(path)
    box_h = tt.ascent - tt.descent
    out = []
    for cp, gid in sorted(tt.cmap.items()):
        if not any(lo <= cp <= hi for lo, hi in wide):
            continue
        conts = tt.contours(gid)
        if not conts:
            continue
        adv = tt.advance(gid) or tt.upem
        scale = (EMOJI_PX - 1) / max(box_h, adv)
        ox = (EMOJI_PX - adv * scale) / 2
        oy = (EMOJI_PX - box_h * scale) / 2
        polys = [[(ox + x * scale, oy + (tt.ascent - y) * scale) for x, y in flatten(c)] for c in conts]
        cov = rasterize([p for p in polys if len(p) > 2], EMOJI_PX)
        nib = [min(15, int(v * 15 + 0.5)) for row in cov for v in row]
        out.append((cp, bytes((nib[i] << 4) | nib[i + 1] for i in range(0, len(nib), 2))))
    return out


# ---- BMF1 packer ------------------------------------------------------------


def build_bmf1(glyphs, emoji, ttf_bytes):
    # Verify exact 100% density over RANGES so O(1) slot arithmetic is lossless.
    expected = sum(hi - lo + 1 for lo, hi in RANGES)
    if len(glyphs) != expected:
        raise ValueError(f"Expected {expected} dense Unifont glyphs, got {len(glyphs)}")
    idx = 0
    for lo, hi in RANGES:
        for cp in range(lo, hi + 1):
            if glyphs[idx][0] != cp:
                raise ValueError(f"Gap/mismatch at slot {idx}: expected U+{cp:05X}, got U+{glyphs[idx][0]:05X}")
            idx += 1

    words = (len(glyphs) + 63) // 64
    wide_bits = [0] * words
    wide_prefix = [0] * words
    running_wide = 0
    bits_out = bytearray()
    for i, (_cp, b) in enumerate(glyphs):
        if i % 64 == 0:
            wide_prefix[i // 64] = running_wide
        if len(b) == 32:
            wide_bits[i // 64] |= 1 << (i % 64)
            running_wide += 1
        elif len(b) != 16:
            raise ValueError(f"Bad glyph byte length {len(b)} at slot {i}")
        bits_out.extend(b)

    header = struct.pack(
        "<4sBBHIIII",
        b"BMF1",
        len(RANGES),
        EMOJI_PX,
        0,
        len(glyphs),
        len(bits_out),
        len(emoji),
        len(ttf_bytes),
    )
    parts = [header]
    for lo, hi in RANGES:
        parts.append(struct.pack("<II", lo, hi))
    parts.append(struct.pack(f"<{words}Q", *wide_bits))
    parts.append(struct.pack(f"<{words}H", *wide_prefix))
    parts.append(bytes(bits_out))
    parts.append(struct.pack(f"<{len(emoji)}I", *(cp for cp, _ in emoji)))
    for _cp, mask in emoji:
        if len(mask) != EMOJI_PX * EMOJI_PX // 2:
            raise ValueError("Bad emoji mask size")
        parts.append(mask)
    parts.append(ttf_bytes)
    return b"".join(parts), len(bits_out), words * 10


def zstd_compress_19(raw):
    proc = subprocess.run(
        ["zstd", "-19", "--quiet", "-c"],
        input=raw,
        capture_output=True,
        check=True,
    )
    return proc.stdout


def main():
    args = sys.argv[1:]
    from_header = None
    emoji_path = None
    ttf_path = None
    out_path = None
    rest = []
    i = 0
    while i < len(args):
        if args[i] == "--from-header":
            from_header = args[i + 1]
            i += 2
        elif args[i] == "--emoji":
            emoji_path = args[i + 1]
            i += 2
        elif args[i] == "--ttf":
            ttf_path = args[i + 1]
            i += 2
        elif args[i] == "--out":
            out_path = args[i + 1]
            i += 2
        else:
            rest.append(args[i])
            i += 1
    if not ttf_path or not out_path:
        sys.exit("usage: gen_font.py (--from-header font_data.h | --emoji NotoEmoji.ttf hex...) --ttf mono.ttf --out font_pack.zst")

    if from_header:
        glyphs, emoji = load_from_header(from_header)
    else:
        glyphs = load_unifont(rest)
        emoji = load_emoji(emoji_path) if emoji_path else []

    raw_ttf = open(ttf_path, "rb").read()
    sub_ttf, nglyphs, ncp = subset_ttf(raw_ttf)
    bmf1, bits_len, idx_len = build_bmf1(glyphs, emoji, sub_ttf)
    zframe = zstd_compress_19(bmf1)
    os.makedirs(os.path.dirname(os.path.abspath(out_path)), exist_ok=True)
    with open(out_path, "wb") as f:
        f.write(struct.pack("<I", len(bmf1)))
        f.write(zframe)

    z_ttf = len(zstd_compress_19(sub_ttf))
    z_bits = len(zstd_compress_19(bmf1[24 + 48 + idx_len : 24 + 48 + idx_len + bits_len]))
    em_start = 24 + 48 + idx_len + bits_len
    z_emoji = len(zstd_compress_19(bmf1[em_start : em_start + len(emoji) * (4 + EMOJI_PX * EMOJI_PX // 2)]))
    print(
        f"BMF1 font_pack.zst: {4 + len(zframe):,} B total "
        f"(raw {len(bmf1):,} B | index {idx_len:,} B | "
        f"unifont zstd {z_bits:,} B [{len(glyphs)} glyphs] | "
        f"emoji zstd {z_emoji:,} B [{len(emoji)} masks] | "
        f"ttf subset raw {len(sub_ttf):,} B / zstd {z_ttf:,} B [{nglyphs} glyphs, {ncp} cps])"
    )


main()
