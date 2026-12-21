#!/usr/bin/env python3
"""Pure-Python TrueType (glyf) subsetter for compact embedded monospace fonts.

Retains requested Unicode code points plus transitive composite components,
remaps glyph IDs densely 0..N, and strips hinting/OpenType layout tables
(GPOS/GSUB/GDEF/FFTM/cvt/fpgm/prep/gasp) that are unused by Backmux's
scanline glyf rasterizer and browser canvas fallback.
"""
import struct

SUBSET_RANGES = [
    (0x0020, 0x024F),  # Basic Latin, Latin-1 Supplement, Latin Ext-A/B
    (0x0300, 0x036F),  # Combining Diacritical Marks
    (0x0370, 0x03FF),  # Greek and Coptic
    (0x0400, 0x04FF),  # Cyrillic
    (0x2000, 0x24FF),  # Punctuation, superscripts, currency, arrows, math, tech
    (0x25A0, 0x27BF),  # Geometric shapes (excl. procedural U+2500..259F), symbols, dingbats
    (0x2900, 0x2BFF),  # Supplemental arrows, math, misc symbols
    (0xFB00, 0xFB06),  # Latin ligatures
    (0xFFFD, 0xFFFD),  # Replacement character
]


def _in_subset(cp):
    return any(lo <= cp <= hi for lo, hi in SUBSET_RANGES)


def _checksum(data):
    if len(data) & 3:
        data = data + b"\x00" * (4 - (len(data) & 3))
    words = struct.unpack(f">{len(data) // 4}I", data)
    return sum(words) & 0xFFFFFFFF


def _read_tables(d):
    num_tables = struct.unpack_from(">H", d, 4)[0]
    tables = {}
    for i in range(num_tables):
        tag = d[12 + 16 * i : 16 + 16 * i].decode("latin1")
        _csum, off, length = struct.unpack_from(">III", d, 16 + 16 * i)
        tables[tag] = d[off : off + length]
    return tables


def _read_cmap_fmt4_or_12(cmap):
    num_sub = struct.unpack_from(">H", cmap, 2)[0]
    subs = {}
    for i in range(num_sub):
        pid, eid, off = struct.unpack_from(">HHI", cmap, 4 + 8 * i)
        subs[(pid, eid)] = off
    out = {}
    for key in ((3, 10), (0, 4), (3, 1), (0, 3)):
        if key not in subs:
            continue
        o = subs[key]
        fmt = struct.unpack_from(">H", cmap, o)[0]
        if fmt == 12:
            ng = struct.unpack_from(">I", cmap, o + 12)[0]
            for g in range(ng):
                start, end, gid = struct.unpack_from(">III", cmap, o + 16 + 12 * g)
                for cp in range(start, end + 1):
                    if cp <= 0xFFFF:
                        out.setdefault(cp, gid + cp - start)
        elif fmt == 4:
            segx2 = struct.unpack_from(">H", cmap, o + 6)[0]
            seg = segx2 // 2
            ends = struct.unpack_from(f">{seg}H", cmap, o + 14)
            starts = struct.unpack_from(f">{seg}H", cmap, o + 16 + segx2)
            deltas = struct.unpack_from(f">{seg}h", cmap, o + 16 + 2 * segx2)
            ro_at = o + 16 + 3 * segx2
            ranges = struct.unpack_from(f">{seg}H", cmap, ro_at)
            for s in range(seg):
                for cp in range(starts[s], ends[s] + 1):
                    if cp == 0xFFFF:
                        continue
                    if ranges[s] == 0:
                        gid = (cp + deltas[s]) & 0xFFFF
                    else:
                        at = ro_at + 2 * s + ranges[s] + 2 * (cp - starts[s])
                        gid = struct.unpack_from(">H", cmap, at)[0]
                        if gid:
                            gid = (gid + deltas[s]) & 0xFFFF
                    if gid:
                        out.setdefault(cp, gid)
    return out


def _composite_children(glyph):
    if len(glyph) < 12:
        return []
    ncont = struct.unpack_from(">h", glyph, 0)[0]
    if ncont >= 0:
        return []
    p = 10
    children = []
    while p + 4 <= len(glyph):
        flags, child_gid = struct.unpack_from(">HH", glyph, p)
        children.append(child_gid)
        p += 4
        p += 4 if (flags & 1) else 2
        if flags & 8:
            p += 2
        elif flags & 0x40:
            p += 4
        elif flags & 0x80:
            p += 8
        if not (flags & 0x20):
            break
    return children


def _strip_simple_instructions(glyph):
    if len(glyph) < 12:
        return glyph
    ncont = struct.unpack_from(">h", glyph, 0)[0]
    if ncont <= 0:
        return glyph
    p = 10 + 2 * ncont
    if p + 2 > len(glyph):
        return glyph
    ilen = struct.unpack_from(">H", glyph, p)[0]
    if ilen == 0:
        return glyph
    return glyph[:p] + b"\x00\x00" + glyph[p + 2 + ilen :]


def _remap_composite(glyph, gid_map):
    if len(glyph) < 12:
        return glyph
    ncont = struct.unpack_from(">h", glyph, 0)[0]
    if ncont >= 0:
        return _strip_simple_instructions(glyph)
    buf = bytearray(glyph)
    p = 10
    while p + 4 <= len(buf):
        flags, child_gid = struct.unpack_from(">HH", buf, p)
        struct.pack_into(">H", buf, p + 2, gid_map[child_gid])
        p += 4
        p += 4 if (flags & 1) else 2
        if flags & 8:
            p += 2
        elif flags & 0x40:
            p += 4
        elif flags & 0x80:
            p += 8
        if not (flags & 0x20):
            if flags & 0x100:
                return bytes(buf[:p])
            break
    return bytes(buf)


def _build_cmap_fmt4(cp_to_new_gid):
    items = sorted((cp, gid) for cp, gid in cp_to_new_gid.items() if cp < 0xFFFF and gid > 0)
    # Build contiguous segments where delta = (gid - cp) is constant.
    segs = []
    for cp, gid in items:
        delta = (gid - cp) & 0xFFFF
        if segs and cp == segs[-1][1] + 1 and delta == segs[-1][2]:
            segs[-1] = (segs[-1][0], cp, delta)
        else:
            segs.append((cp, cp, delta))
    segs.append((0xFFFF, 0xFFFF, 1))

    seg_count = len(segs)
    segx2 = seg_count * 2
    entry_sel = seg_count.bit_length() - 1
    search_range = (1 << entry_sel) * 2
    range_shift = segx2 - search_range

    end_codes = b"".join(struct.pack(">H", s[1]) for s in segs)
    start_codes = b"".join(struct.pack(">H", s[0]) for s in segs)
    id_deltas = b"".join(struct.pack(">h", s[2] if s[2] < 0x8000 else s[2] - 0x10000) for s in segs)
    id_range_offsets = b"\x00\x00" * seg_count

    sub = (
        struct.pack(">HHHHHHH", 4, 16 + segx2 * 4, 0, segx2, search_range, entry_sel, range_shift)
        + end_codes
        + b"\x00\x00"
        + start_codes
        + id_deltas
        + id_range_offsets
    )
    # Encode platform 0/3 (Unicode) and 3/1 (Windows BMP) sharing one subtable.
    header = struct.pack(">HH", 0, 2)
    records = struct.pack(">HHIHHI", 0, 3, 20, 3, 1, 20)
    return header + records + sub


def _build_minimal_name():
    strings = [
        (1, "BackmuxMono"),
        (2, "Regular"),
        (4, "BackmuxMono Regular"),
        (6, "BackmuxMono-Regular"),
        (13, "Bitstream Vera / DejaVu (public domain) - see third_party/dejavu/LICENSE"),
    ]
    records = bytearray()
    storage = bytearray()
    for name_id, text in strings:
        enc = text.encode("utf-16-be")
        records.extend(struct.pack(">HHHHHH", 3, 1, 0x0409, name_id, len(enc), len(storage)))
        storage.extend(enc)
    header = struct.pack(">HHH", 0, len(strings), 6 + len(records))
    return header + bytes(records) + bytes(storage)


def _assemble_sfnt(tables):
    tags = sorted(tables.keys())
    n = len(tags)
    entry_sel = n.bit_length() - 1
    search_range = (1 << entry_sel) * 16
    range_shift = n * 16 - search_range
    offset = 12 + 16 * n
    directory = bytearray()
    body = bytearray()
    head_pos = 0
    for tag in tags:
        raw = tables[tag]
        csum = _checksum(raw)
        if tag == "head":
            head_pos = offset
        directory.extend(tag.encode("latin1"))
        directory.extend(struct.pack(">III", csum, offset, len(raw)))
        body.extend(raw)
        pad = (-len(raw)) & 3
        body.extend(b"\x00" * pad)
        offset += len(raw) + pad
    sfnt = bytearray(struct.pack(">IHHHH", 0x00010000, n, search_range, entry_sel, range_shift))
    sfnt.extend(directory)
    sfnt.extend(body)
    adj = (0xB1B0AFBA - _checksum(sfnt)) & 0xFFFFFFFF
    struct.pack_into(">I", sfnt, head_pos + 8, adj)
    return bytes(sfnt)


def subset_ttf(ttf_bytes):
    tables = _read_tables(ttf_bytes)
    head = bytearray(tables["head"])
    hhea = bytearray(tables["hhea"])
    maxp = bytearray(tables["maxp"])
    hmtx = tables["hmtx"]
    loca = tables["loca"]
    glyf = tables["glyf"]

    num_glyphs = struct.unpack_from(">H", maxp, 4)[0]
    long_loca = struct.unpack_from(">h", head, 50)[0] == 1
    num_hmetrics = struct.unpack_from(">H", hhea, 34)[0]

    def glyph_slice(gid):
        if long_loca:
            a, b = struct.unpack_from(">II", loca, 4 * gid)
        else:
            a, b = (v * 2 for v in struct.unpack_from(">HH", loca, 2 * gid))
        return glyf[a:b]

    full_cmap = _read_cmap_fmt4_or_12(tables["cmap"])
    keep_cp = {cp: gid for cp, gid in full_cmap.items() if _in_subset(cp) and gid < num_glyphs}
    keep_gids = {0} | set(keep_cp.values())
    stack = list(keep_gids)
    while stack:
        gid = stack.pop()
        for child in _composite_children(glyph_slice(gid)):
            if child < num_glyphs and child not in keep_gids:
                keep_gids.add(child)
                stack.append(child)

    ordered = sorted(keep_gids)
    gid_map = {old: new for new, old in enumerate(ordered)}

    new_glyf = bytearray()
    offsets = []
    new_hmtx = bytearray()
    for old_gid in ordered:
        offsets.append(len(new_glyf))
        g = _remap_composite(glyph_slice(old_gid), gid_map)
        new_glyf.extend(g)
        if len(new_glyf) & 1:
            new_glyf.append(0)
        hm_idx = min(old_gid, num_hmetrics - 1)
        new_hmtx.extend(hmtx[hm_idx * 4 : hm_idx * 4 + 4])
    offsets.append(len(new_glyf))

    use_long = offsets[-1] > 0x1FFFE
    if use_long:
        new_loca = b"".join(struct.pack(">I", o) for o in offsets)
        struct.pack_into(">h", head, 50, 1)
    else:
        new_loca = b"".join(struct.pack(">H", o // 2) for o in offsets)
        struct.pack_into(">h", head, 50, 0)
    struct.pack_into(">I", head, 8, 0)
    struct.pack_into(">H", hhea, 34, len(ordered))
    struct.pack_into(">H", maxp, 4, len(ordered))
    if len(maxp) >= 32:
        # Zero hinting storage/instruction limits.
        for off in (18, 20, 22, 24, 26):
            struct.pack_into(">H", maxp, off, 0)

    new_cmap = _build_cmap_fmt4({cp: gid_map[gid] for cp, gid in keep_cp.items()})
    new_post = struct.pack(">IiiHHHHHH", 0x00030000, 0, 0, 0, 1, 0, 0, 0, 0)

    out_tables = {
        "head": bytes(head),
        "hhea": bytes(hhea),
        "maxp": bytes(maxp),
        "hmtx": bytes(new_hmtx),
        "cmap": new_cmap,
        "loca": new_loca,
        "glyf": bytes(new_glyf),
        "name": _build_minimal_name(),
        "post": new_post,
    }
    if "OS/2" in tables:
        out_tables["OS/2"] = tables["OS/2"]
    return _assemble_sfnt(out_tables), len(ordered), len(keep_cp)
