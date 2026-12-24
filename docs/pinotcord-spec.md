# Backmux & Pinot Unified Full Specification (v3.0 Master — As-Built & Planned)

- **Date:** 2026-12-24
- **Related specs:** [general-spec.md](general-spec.md) · [harness-intelligence-spec.md](harness-intelligence-spec.md) · [../crates/libth/PINOT5.md](../crates/libth/PINOT5.md)
- **Baseline:** Rich's Dec 22 `~/brain/` specifications (`Backmux-Pinot-Unified-Specification.md`, `Backmux-terminal-protocol-design.md`, `Pinot Unified Protocol Specification and Design Addendum.md`, `blanking.md`) + `PINOT5.md` (`PNCH006`) + verified source code at **Backmux `0.6.8-f0b74ec5` / `libth 4643aec`**.
- **Existing `~/brain/` docs preserved untouched.** This file is the complete, byte-accurate master reference separating what is live right now from planned v3.0 extensions and open bake-off decisions.

---

## Status Legend & Subsystem Matrix

- **`[IMPLEMENTED @ 0.6.8 / libth 4643aec]`** — Built, tested, and live in the repository with exact file citations.
- **`[V3.0 NEXT — SPECIFIED]`** — Designed and agreed, pending code cutover.
- **`[V3.0 BAKE-OFF — COMPARE BEFORE FREEZE]`** — Multiple candidate encodings remain open until measured head-to-head on `pinot_cost`, `c1bbdd10c9d2`, and `pinot_rainbow`.

| Subsystem | Status | Primary Source Files |
| --- | --- | --- |
| 6-invariant architecture & 2-buffer (`spatial_kf` + `spatial_curr`) model | `[IMPLEMENTED]` | `recorder.rs`, `recorder_commit.rs` |
| Strict `50%` full-frame promotion cascade | `[IMPLEMENTED]` | `recorder_commit.rs`, `recorder_kf.rs` |
| `16 Hz` beat / `64` sub-beat integer clock + `SUBBEAT_RUN_FLAG = 0x80` | `[IMPLEMENTED]` | `clock.rs`, `subbeat.rs`, `beat_op.rs` |
| `48 B` `PNCH006` chunk header, `64/256/288 KiB` split/rotate, `PNBM` EOF bitmap | `[IMPLEMENTED]` | `chunks.rs`, `chunks/writer.rs` |
| Neighbor-named `.ekey`/`.skey` gap sidecars + exclusive-lock repair | `[IMPLEMENTED]` | `chunks/recover.rs`, `chunks.rs` |
| Event-driven `?2026h..l` sync latch preserved across `SIGWINCH` bursts | `[IMPLEMENTED]` | `src/screen/screen.c`, `src/screen/screen_hooks.c` |
| Immediate non-output UI/scrollback render (`was_dirty`) | `[IMPLEMENTED]` | `src/console/mux.c` |
| 1:1 no-wrap native scrollback (`LiveRows`) | `[IMPLEMENTED]` | `crates/backmux-app/src/live_rows.rs` |
| Dynamic `>= 5`-row bottom chatbox protection & full-screen `CUU` repaint guard | `[IMPLEMENTED]` | `vt_inline.rs`, `vt_csi.rs`, `vt_repaint.rs`, `vt.rs` |
| Independent `1 + 2..4 B` packed resting cursor (never `CURSOR_XOR`) | `[IMPLEMENTED]` | `cursor.rs` |
| `PNSTRM01` bidirectional wire, `64 KiB` `POLLOUT` ring, `SpoolDir` contiguous ACK | `[IMPLEMENTED]` | `wire.rs`, `pty_ring.rs`, `spool.rs`, `mouse.rs` |
| 37-pos Jog (`19` = pause, shifts `-7..+10`) + 10-stop `IdleSkip` (`1/16..15 s, Off`) | `[IMPLEMENTED]` | `player_seek.rs`, `player_step.rs`, `live_seek.rs` |
| **1-Bit Adaptive `Cell-XOR \| 6-Layer Byte-Plane XOR` (`varint((len << 1) \| mode)`)** | `[IMPLEMENTED]` (`mode = 0` in `rle.rs`) / `[V3.0 NEXT]` (1-B mode bit + `mode = 1`) | `rle.rs`, `rle_decode.rs` (+ `be02f26` planar codec) |
| Keyframe-scoped `0xF5` inline UTF-8 glyphs vs. 1-byte `Rank->Select->Decay->Pack` | `[IMPLEMENTED]` (`0xF5`) / `[V3.0 NEXT]` (1-B scorer) | `glyphs.rs`, `rle.rs` |
| Dual-Primary `ED 3` (`Primary[0]`/`Primary[1]`) 1D Carry-EOL scrollback (`0xF6..0xF8`) | `[V3.0 NEXT]` | `vt_repaint.rs`, `logical_reflow*.rs` (replaces double-stored splices) |
| Appended `RUN_BOUNDARY` restarts onto one continuous `<id>.pinot/` timeline | `[V3.0 NEXT]` | `chunks.rs`, `chunks/session.rs` |
| Continuous-window `.traj.zst` + retiring `src/term/output.c` isolated 16 KiB Zstd `.log` | `[V3.0 NEXT]` | `src/term/output.c` |
| Harness-intelligent `Ctrl-O` -> filtered `.traj.zst` viewer interception | `[V3.0 NEXT]` | See [harness-intelligence-spec.md](harness-intelligence-spec.md) |

---

## 1. Architectural Intent & Six Foundational Invariants `[IMPLEMENTED]`

Backmux is a reversible, bidirectional terminal transport with inherent recording and playback. One state machine communicates, retains, and reverses meaningful changes:

1. **Zero-cost silence:** Temporal marks and idle intervals emit `0` transmitted bytes, `0` disk writes, and `0` empty blocks (`57,600` idle beats = `1` hour occupy `0 B`).
2. **Persistent unchanged state:** Unchanged regions, logical lines, and terminal modes persist without periodic refresh or heartbeat frames.
3. **Clear Hold (suppress false destruction):** Transient full-screen clears (`CSI 2 J`, `CSI 0 J` at `(0, 0)`, `CSI 1 J` at `(rows-1, cols-1)`, `ESC c`) update VT state immediately while holding publication of the blank frame so a repaint diffs directly against pre-clear state (`A ^ A = 0`). Back-to-back clears with no visible drawing share one hold; a clear after visible drawing commits the completed picture first (preserving `3,000 / 3,000` continuous clear/redraw pictures). Bare clears with no redraw publish by `beat + 2`, EOF, resize, or alternate-screen barrier under the old geometry.
4. **Scrollback vs. spatial separation:** Unwrapped/1D carry-EOL scrollback stays distinct from fixed-geometry spatial UI cells so fixed chrome never pollutes history and blank padding never inflates scrollback. Under v3.0, immutable structured harness logs (`.traj.zst`) stay strictly separate from reversible visual state (`.pinot`).
5. **Pre-compression measurement discipline:** Measure encoded bits, CPU operations, and memory accesses **before** external compression. Live `<id>.pinot/` `PNCH006` chunks are intentionally written uncompressed through the OS page cache (`Codec::Stored`); Zstd is an export, archive, and durable trajectory (`.traj.zst`) codec — never a mask for wire redundancy.
6. **One holder, one truth:** One Rust holder owns the PTY, monotonic clock, VT parser, live terminal modes, and durable spool. Native viewers, browser players, search, and exporters consume one authoritative history. *(Note: current Backmux still bridges a C broker/mux/shim layer while migrating PTY ownership fully into Rust; see §9.4.)*

**Two-buffer precedence:** The Dec 22 two-buffer model (`spatial_kf` + `spatial_curr`) supersedes periodic 16-beat anchors, chained inter-beat deltas, and the older `1 K + 1 A + <= 8` replay budget.

---

## 2. Six Independent Clocks & Integer Timing `[IMPLEMENTED]`

Each cadence is decoupled: a file boundary never forces a full frame, and glyph evaluation never forces a beat commit.

| Mechanism | Interval | Role |
| --- | --- | --- |
| Sub-beat | `1/1,024 s` (`976.5625 µs`) | Intra-beat order and slow-motion scrubbing |
| Beat | `1/16 s` (`62.5 ms`) | Temporal mark and change publication |
| Glyph sample | `8 beats` (`0.5 s`, `2 Hz`) | Credit at most `+1` use per glyph per window *(v3.0 1-B scorer)* |
| Glyph packing | `960 beats` (`60 s`) | Rank, select, decay on original indices, pack *(v3.0 1-B scorer)* |
| Recording window | `3,840 beats` (`240 s`) | Align recording files to four-minute marks |
| Full frame | Content-dependent / barrier | Establish baseline when diff or stream exceeds `50%` |

- Packed 64-bit tick: `(beat << 6) | (sub & 63)`.
- Elapsed ticks from run origin (widened integer math, zero drift): `floor(elapsed_ns * 1024 / 1_000_000_000)`. Never accumulate rounded tick durations; retain fractional progress across updates, pauses, reversals, and speed changes.
- `SUBBEAT_RUN_FLAG = 0x80` (`subbeat.rs`, `beat_op.rs`, `web/pinot_cells.js::peelRun`): bit 7 of `SubBeatEntry.subtick` marks a single contiguous progressive cell run (`a -> ab -> abc`) so reverse sub-tick peeling steps individual graphemes while keeping wide-char lead+trail pairs atomic.

---

## 3. Five Streams & Four Viewport Attachment Modes

| Stream | Status | Storage / Wire | Content |
| --- | --- | --- | --- |
| 1. Scrollback / Logical | `[IMPLEMENTED]` (`PNLG`+`PNUN`+no-wrap `LiveRows`) / `[V3.0 NEXT]` (`Primary[0..=1]` Carry-EOL) | `PNLG` + `PNUN` / Dual-Primary | Displaced console rows, OSC 8 links, styles; rendered **1:1 without viewer soft-wrapping** for width-summarizing hybrid apps |
| 2. Spatial Grid | `[IMPLEMENTED]` | Spatial chunk records | Fixed grid at `(W_rec, H_spatial)` (`0 B` when `H_spatial == 0`) |
| 3. Keyboard & Control | `[IMPLEMENTED]` | `UP_TEXT` `0x20`, `UP_KEY` `0x21`, `UP_PASTE` `0x22`, `CTRL_*` `0x40..0x48` | Live viewer intent translated once against active PTY modes via `64 KiB` non-blocking `POLLOUT` ring (`pty_ring.rs`), retaining unsent `ESC[201~` |
| 4. Mouse & Pointer | `[IMPLEMENTED]` | `UP_MOUSE` `0x30` (`8 B` payload / `10 B` packet), `BeatOp::Mouse` `0x14` | PTY reports only when `?1000h | ?1002h | ?1003h` (`?1006h` sets encoding only); active drags hold ownership through release; terminal-owned wheel/selection default; Corridor-Bézier overlay |
| 5. Durable Trajectory | `[V3.0 NEXT]` | `.traj.zst` | Continuous-window append-only Zstd sink of structured harness stdio/JSONL events (immutable facts; never reversed or XORed) |

Playback viewport height above the spatial area: `H_logical = max(0, H_play - H_spatial)`.

- **Pure Console:** `H_spatial == 0` (`0 B` spatial). Terminal/player owns scrollback, selection, OSC 8 links, and wheel.
- **Inline Hybrid (`pinned_bottom = 0`):** Top-down primary screen with relative upward movement (`CUU`, `CPL`, `RI`). Spatial reach measures upward from the active end. On resize repaints, `vt_repaint.rs` compares displaced lines immediately above the widget via 64-bit FNV-1a + cell equality, stopping once **three matching lines** establish the seam. Framed bottom chatboxes (`rule .. prompt .. rule .. footer`, minimum **`5` rows**, growing dynamically as input wraps) stay inside the spatial area so prompt edits never leak into scrollback (`vt_inline.rs`). Full-viewport `CUU` repaints jumping to row `0` during an idle `?2026h` sync enter repaint tracking instead of poisoning `band_rows` (`vt_csi.rs`, `vt_repaint.rs`).
- **Pinned Hybrid (`pinned_bottom = 1`):** Explicit `DECSTBM` (`CSI 1 ; H r`, `H < H_rec`) pins `H_rec - H` rows at the bottom.
- **Alternate Screen:** `?47h`, `?1047h`, `?1049h` set `H_spatial = H_rec` at row `0` and freeze scrollback history. `inherited_rows` scopes app history away from the parent launching shell.

---

## 4. Two-Buffer Frame Cascade, `PNCH006` Chunk Format & Gap Recovery

### 4.1 Strict `50%` Two-Buffer Promotion Cascade `[IMPLEMENTED]`

Every beat maintains strictly two `Screen` buffers (`spatial_kf`, `spatial_curr`). Track `stream_bytes` (accumulated stream since last full frame), sub-beat extent, and `direct_rle` (differential measured directly against `spatial_kf`):
1. When `direct_rle < stream_since_last_diff` (or on frame `0` of a newly rotated chunk `index > 0`), emit a Direct Differential Anchor (`!LIVE_STEP`, `diff_from_kf` populated) and reset `stream_since_last_diff = 0`.
2. Promote to a new **Full Keyframe** on initial/resize/alt barriers, or strictly when `2 * stream_bytes > full_bytes || 2 * diff_bytes > full_bytes` (exact equality `== 50%` does **not** promote).
3. Resolve pending Clear Hold under the old geometry before resize or alternate-screen barriers, then emit a full frame under the new geometry/screen buffer. Preserve `initial_rows` and `initial_cols` separately from final dimensions.

### 4.2 Exact `PNCH006` 48-Byte Chunk Header, Rotation & Split Rule `[IMPLEMENTED]`

Files under `<id>.pinot/<start_ns_hex>/` are named `<ordinal>_<elapsed_ns_hex>` (dense `u32` ordinal from `0`; elapsed monotonic ns of first changed beat from session origin). Quiet windows coalesce: crossing a `3,840`-beat (`4`-minute) mark rotates only once the open file reaches **`>= 64 KiB` (`MIN_ROTATE_BYTES`)**. Mid-window splits happen strictly **after** an indivisible beat completes:
- Beats `0..=3,359`: split at **`256 KiB`**.
- Beats `3,360..=3,839`: **`+32 KiB` grace** — split only above **`288 KiB`** to land on the 4-minute mark.

| Offset | Bytes | Field (`chunks.rs`, little-endian) |
| ---: | ---: | --- |
| `0` | `7` | Magic `"PNCH006"` |
| `7` | `1` | Flags (`0x01 = FLAG_KF_NEWCOMERS` length-prefixed newcomer list follows header) |
| `8` | `2` | Initial rows (`u16 LE`) |
| `10` | `2` | Initial columns (`u16 LE`) |
| `12` | `2` | Inherited rows (`u16 LE`) |
| `14` | `2` | Reserved (`0`) |
| `16` | `8` | Session start timestamp (`u64 LE` ns) |
| `24` | `8` | First change relative to session start (`u64 LE` ns) |
| `32` | `8` | Window number (`ns / BEAT_NS / 3840`, `u64 LE`) |
| `40` | `4` | File ordinal (`u32 LE`) |
| `44` | `4` | `base` file ordinal containing opening full frame (`u32 LE`) |

Each varint-length-prefixed frame encloses `(beat_offset, pn_un_add, link_adds, beat_record)`. A `0` varint introduces the EOF bitmap, ending with `u16 LE` bitmap length + `"PNBM"`. Bit `k` marks whether **recorded frame ordinal `k`** is a full keyframe (`0` bits across multi-hour silent gaps).

### 4.3 Missing-File Recovery (`.ekey` / `.skey`) & Tail Trimming `[IMPLEMENTED]`

A file boundary never forces a full frame. When file `12` is missing:
- **Earlier side:** Play forward from an available full frame through the last intact beat before the gap; write **`11_*.ekey`** named for the **immediately preceding surviving file**, holding its reconstructed ending state.
- **Later side:** Step backward from the next surviving full frame across intact reversible transitions to the start of the resuming file; write **`13_*.skey`** named for the **immediately following surviving file**, holding its reconstructed starting state.

Neither sidecar replaces file `12` or modifies either neighbor; restoring file `12` lets playback cross seamlessly again. Missing spans bridge identically to silent idle intervals. For interrupted tails before `"PNBM"`, `pinotcord repair DIR` takes an exclusive directory lock and trims back to the last complete record (padding missing `PNLG` lines with truncated stubs and `PNUN` offsets with no-op entries).

### 4.4 Appended Restarts & Optional Sealed-Chunk Zstd (`PNCH007`) `[V3.0 NEXT]`

- Relaunches/resumes of a process record (e.g., `agy --resume`) append onto **one continuous `<id>.pinot/` timeline** separated by `RUN_BOUNDARY(run_id, start|exit, code)` instead of fresh `<start_ns_hex>/` directory islands, so startup transcript re-dumps diff against existing `Primary[cur]`.
- Keep the single active open tail chunk raw (`Codec::Stored`) for crash-safe OS page-cache appends and zero-copy tailing; sealed/rotated chunks may be Zstd-compressed (preserving frame-ordinal `PNBM` bitmaps and `base` ordinals).

---

## 5. Cell vs. Planar Delta Encoding, Independent Cursor & Opcode Tables

### 5.1 1-Bit Adaptive Per-Payload Encoding (`Cell-XOR | 6-Layer Byte-Plane XOR`) `[V3.0 NEXT]`

**Decision locked (2026-12-24):** Rather than retiring planar streams, every spatial payload packs **1 mode bit into the low bit of its existing length varint**:

```text
len_and_mode = varint((payload.len() << 1) | mode)
```

This adds **`0` extra bytes** for `< 64 B` and `< 8,192 B` payloads and applies independently to every `KeyframeHeader.spatial_snapshot`, `Differential.diff_from_kf`, `BeatOp::SpatialXor`, `BeatOp::SpatialResize.kf_planes`, `BeatOp::SpatialRotate.xor_payload`, and `SubBeatEntry.payload` (so a dense TrueColor keyframe can use `mode = 1` while the very next 3-character typing step uses `mode = 0`).

| SHA-256 `PNRAW001` Trace | Raw VT | `mode = 1` Planar (`be02f26`) | `mode = 0` Cell (`PINOT5.md`) | Selected Mode & Saving |
| --- | ---: | ---: | ---: | --- |
| `agy_build_demoscene` | `122,959 B` | `62,359 B` | **`52,694 B`** | `mode=0` (`-9,665 B` / `-15.5%`) |
| `claude_build_player` | `82,390 B` | `52,616 B` | **`34,880 B`** | `mode=0` (`-17,736 B` / `-33.7%`) |
| `codex_build_pong` | `383,543 B` | `104,119 B` | **`49,172 B`** | `mode=0` (`-54,947 B` / `-52.8%`) |
| `run_demoscene_80x23` *(24-bit RGB)* | `6,757,352 B` | **`587,447 B`** | `921,795 B` | **`mode=1` (`-334,348 B` / `-36.3%`)** |
| `run_pong_80x23` | `2,134,423 B` | **`8,362 B`** | `12,293 B` | **`mode=1` (`-3,931 B` / `-32.0%`)** |
| **TOTAL (pre-Zstd)** | **`9,480,667 B`** | **`814,903 B`** | **`1,070,834 B`** | **`~732.5 KB` (`-338.3 KB` / `~2.7M bits` vs. Cell; `-82.3 KB` / `~658k bits` vs. Planar)** |

**Why both earn the bit:**
- **`mode = 1` (`6-Layer Byte-Plane XOR`)** wins TrueColor / FX / Backmux weather / selection sweeps: orthogonal style-only sweeps emit `0 B` for `L_GLYPH`, `L_ATTR`, `L_UL_COLOR`, `L_LINK`, keep byte-stride R/G/B locality, and avoid thrashing the 16-slot LRU when `> 16` RGB colors are active.
- **`mode = 0` (`Single-Pass Cell-XOR`)** wins sparse coupled agent typing (`<= 64` dirty cells or `<= 16` active styles) and 1D Carry-EOL scrollback (`MOVE_FORWARD` + `WRAP_TOGGLE`), sharing one skip offset instead of repeating it across planes.

Both modes operate on the identical 6-property `Screen` state and are 100% self-inverse XOR. `pinot_cost` will tune `O(1)` heuristic selection vs. dual-trial crossover (and benchmark coupled-skip planar as an optional follow-on micro-optimization).

**Common cell property encoding (`[IMPLEMENTED]`):**
- Properties: `(glyph, fg, bg, attr, ul_color, link)`.
- `wire(id)` (`rle.rs`): `0 -> 0` (blank/wide-trail), `1..=95 -> 32..=126` (printable ASCII `0x20..=0x7E`), `>= 96 -> id + 32` (`>= 128`).
- Colors: `0` = default; `1..=255` = indexed xterm `0..=254` (`255` `#eeeeee` folds to `254` `#e4e4e4`, sparse exceptions where index `255` / mutable-palette distinctions matter); TrueColor = `256 + ((r << 16) | (g << 8) | b)` (retaining high bit so `#FFFF01` = `0x01000001`).
- Attributes: bits `0..7` = bold, dim, italic, underline, blink, reverse, hidden, strike; bits `8..10` = underline style; bits `11..12` = wide lead/trail.

### 5.2 Independent Recoverable Resting Cursor (`cursor.rs`) `[IMPLEMENTED]`

Every changed beat and differential independently carries its resting cursor separate from the damage position (**never `CURSOR_XOR`**). First byte: `tag = (domain << 7) | (flags & 0x7f)`.
- `domain == 0` (**Logical**): followed by `varint(byte_offset)`. At byte zero, bit `5` distinguishes an open-line `\r` from an unwritten line after a hard break.
- `domain == 1` (**Spatial**): followed by little-endian `(row << shift) | col` (no length byte; grid dimensions determine width):

| Spatial Dimensions | Row Bits | Col Bits | Shift | Bytes |
| --- | ---: | ---: | ---: | ---: |
| `rows <= 128 && cols <= 512` | `7` | `9` | `9` | `2 B` |
| `rows <= 2,048 && cols <= 8,192` | `11` | `13` | `13` | `3 B` |
| Larger `u16 × u16` | `16` | `16` | `16` | `4 B` |

Visibility (`flags = 0` when hidden), shape, domain, and `pending_wrap` sit outside the coordinate bits.

### 5.3a Cell Instruction Table (`mode = 0`, `rle.rs`) + v3.0 Scrollback Opcodes

| Range | Status | Semantics |
| --- | --- | --- |
| `0x00..=0x7F` | `[IMPLEMENTED]` | Literal 7-bit ASCII glyph XOR in active style; advance damage position by `1` |
| `0x80..=0xBF` | `[IMPLEMENTED]` | Skip unchanged cells: `(op & 0x3F) + 1` (`1..=64`) |
| `0xC0..=0xDF` | `[IMPLEMENTED]` | Repeat prior cell / blank XOR: `0xBF + n` (`1..=32`) |
| `0xE0..=0xEF` | `[IMPLEMENTED]` | Select one of `16` move-to-front LRU style/color combinations |
| `0xF0` | `[IMPLEMENTED]` | Varint glyph XOR (`id_xor - 128`; first `128` custom glyphs on blank = `1 B`) |
| `0xF1` | `[IMPLEMENTED]` | Extended skip (`u16 LE` count, `129..=65,535`, `3 B` total) |
| `0xF2` | `[IMPLEMENTED]` | Absolute damage address `(row: u16 LE, col: u16 LE)` (used for skips `> 65,535`) |
| `0xF3` | `[IMPLEMENTED]` | Style mask (5 low bits: `fg, bg, attr, ul_color, link`; 3 high bits `[32, 64, 128]`: 3-B packed RGB for `16384..=0x10000ff`) + varints |
| `0xF4` | `[IMPLEMENTED]` | Cyclic row rotation `P` + residual `D = P(before) ^ after` (`forward = P(before) ^ D`, `reverse = P^-1(after ^ D)`) |
| `0xF5` | `[IMPLEMENTED]` | Inline bit-packed UTF-8 glyph definition (`0xC2..=0xF4` single codepoint = zero length overhead; `0x01..=0xC1` len or `0x00 + varint` cluster) |
| `0xF6` | `[V3.0 NEXT]` | `WRAP_TOGGLE(indent: u8)`: self-inverse `' '` <-> `\r\n` + indent carrying active SGR color |
| `0xF7` | `[V3.0 NEXT]` | `EOL_XOR`: active-row terminator / `CLEAR_TO_EOL` (`old ^ 0` shrinks trailing cells cleanly) |
| `0xF8` | `[V3.0 NEXT]` | `CLEAR_COLOR`: explicit `SGR 0` reset toggle without full `0xF3` mask |
| `0xFF` | `[IMPLEMENTED]` | End of nonempty cell stream |

### 5.3b 6-Layer Lazy Byte-Plane RLE Opcode Table (`mode = 1`, `be02f26`) `[V3.0 NEXT]`

Header: `changed_planes_mask: varint` (bit `6 * plane + layer` over `L_GLYPH=0, L_FG=1, L_BG=2, L_ATTR=3, L_UL_COLOR=4, L_LINK=5`, `MAX_PLANES = 4`; untouched planes emit `0 B`). Single set bit consumes the rest of the payload; multiple set bits are length-prefixed blobs.

| Opcode Range | Name | Semantics |
| --- | --- | --- |
| `0x00..=0x7E` | `JUMP_SHORT` | Skip `op + 1` (`1..=127`) zero bytes |
| `0x7F` | `JUMP_LONG` | `0x7F + varint(z - 128)` zero bytes (`200` zeros = `[0x7F, 0x48]`, `2 B`) |
| `0x80..=0xDF` | `LIT_RUN` | XOR-apply `(op - 0x80) + 1` (`1..=96`) non-zero bytes |
| `0xE0..=0xFE` | `REP_SHORT` | Repeat next `1` byte `(op - 0xE0) + 3` (`3..=33`) times |
| `0xFF` | `REP_LONG` | `0xFF + varint(r - 34) + byte` (`>= 34` repeats) |
| *(EOF)* | Implicit skip | Remaining trailing zeros emit `0 B` |

### 5.4 `BeatOp` Opcode Table (`beat_op.rs`)

| Hex | Name | Status | Payload / Purpose |
| --- | --- | --- | --- |
| `0x01` | `LOGICAL_APPEND` | `[IMPLEMENTED]` | `count: varint, [LineRecord]` (live/chunk form) |
| `0x02` | `LOGICAL_EXTEND` | `[IMPLEMENTED]` | `flags, len, utf8, [spans]` |
| `0x03` | `LOGICAL_PATCH` | `[IMPLEMENTED]` | `target_line_id, prev_undo_off, version, LineRecord` |
| `0x04` | `LOGICAL_TRUNCATE` | `[IMPLEMENTED]` | `old_count, new_count, undo_off` |
| `0x05` | `LOGICAL_ADVANCE` | `[IMPLEMENTED]` | Archive-only compact ref into `PNLG` |
| `0x06` | `LOGICAL_TAIL_ADVANCE` | `[IMPLEMENTED]` | Archive-only open tail growth ref |
| `0x07` | `LOGICAL_SPLICE` | `[IMPLEMENTED]` | Self-inverse UTF-8 prefix/suffix patch |
| `0x08` | `LOGICAL_REFLOW` | `[IMPLEMENTED]` | Self-inverse `ED 3` reflow hunk (`Skip/Join/Split/Splice`) |
| `0x10` | `SPATIAL_RESIZE` | `[IMPLEMENTED]` | `new_w, new_h_spatial, new_term_rows, flags, undo_off, kf_planes` |
| `0x11` | `SPATIAL_XOR` | `[IMPLEMENTED]` | Spatial delta payload (see §5.1 bake-off) |
| `0x12` | `CURSOR` | `[IMPLEMENTED]` | Independent `CursorState` |
| `0x13` | `SUBBEAT` | `[IMPLEMENTED]` | `2^-10 s` intra-beat deltas (`SUBBEAT_RUN_FLAG = 0x80`) |
| `0x14` | `MOUSE` | `[IMPLEMENTED]` | Coalesced `8 B` Corridor-Bézier overlay events |
| `0xF4` | `SPATIAL_ROTATE` | `[IMPLEMENTED]` | `top, bot, k_zigzag, len, xor_payload` |
| *(v3.0)* | `SCROLLBACK_APPEND/MUTATE`, `SCROLL_FLOOR_XOR`, `SWITCH_PRIMARY`, `RUN_BOUNDARY` | `[V3.0 NEXT]` | Dual-Primary 1D Carry-EOL scrollback & appended restarts |

---

## 6. Glyph Management — `0xF5` Keyframe Table vs. 1-Byte Decay-Then-Pack

- **As-implemented (`glyphs.rs`, `rle.rs`) `[IMPLEMENTED]`:** Full Keyframes define every distinct active non-ASCII glyph inline via `0xF5` (`slot = 0, 1, ...`, `L_GLYPH = 96 + slot`), evicting dead glyphs at each keyframe barrier. Post-keyframe newcomers append sequentially and store per full keyframe in `PNGL` / `FLAG_KF_NEWCOMERS` chunk prefixes; live promotions set `REPACK_GLYPHS` (`0x40`) with `LIVE_STEP` (`0x80`).
- **Dec 22 One-Byte 256-Entry Scorer `[V3.0 NEXT]`:** One scoring byte per glyph (`bit 7` = binary usage flag during `8`-beat / `0.5 s` window, `1` use == `10,000` uses = `+1` credit; `bits 0..6` = saturating score capped at `127`, `120` evaluations/min; new entries append in `128..=255`). At each `960`-beat (`1`-min) boundary, include the final sample, then execute strictly in order:
  1. **Rank** by full earned score, highest first (lower original index breaks ties).
  2. **Select** the top `128`, preserving rank order.
  3. **Decay** carryover scores using each glyph's **original index** from the minute just ended: `0..=63 => score >> 1`, `64..=127 => score >> 2`, `128..=255 => 0`.
  4. **Pack** into `0..=127` in step-1 order (no second ranking); `128..=255` reopen for additions.

| Original index | Earned score | Packed slot | Carried score |
| ---: | ---: | ---: | ---: |
| `128` | `120` | `0` | `0` |
| `64` | `100` | `1` | `25` |
| `0` | `80` | `2` | `40` |

A saturated glyph (`127`) with no further use decays to `0` in `7` cycles (senior) or `4` cycles (secondary). Per-keyframe dictionary generations must serialize across endpoints so historical seeks and `Primary[0..=1]` never alias.

---

## 7. Stateless `ED 3` Dual-Primary 1D Carry-EOL Scrollback & Event-Driven VT Rules

- **1:1 No-Wrap Scrollback (`[IMPLEMENTED]` in native `LiveRows`, `[V3.0 NEXT]` in recorder/web):** Hybrid/summarizing apps (`agy`, `claude`) render captured rows 1:1 (clip/pan if narrower, blank-pad if wider) without viewer soft-rewrapping, preserving width-summarized tool lines (`● Edited 3 files (...)`), dividers, and tables. A 1-bit `wrapped_from_prev` flag stays solely for clipboard copy joining and wrap-toggle matching.
- **Stateless `ED 3` (`CSI 3 J`) Dual-Primary Dispatch `[V3.0 NEXT]`:** Hold `Primary[0]` and `Primary[1]` intact; hash rows pushed off row `0` by their distinctive left half (`cols 0 .. min(W_old, W_new) / 2`, skipping blank lines and repeated `────` dividers):
  - Matches **`Primary[cur]`** (resize or appended `--resume`): emit 1D carry-EOL `SCROLLBACK_MUTATE` (`MOVE_FORWARD`, `0xF6 WRAP_TOGGLE(indent)`, `0xF7 CLEAR_TO_EOL` `old ^ 0`). Measured on `c1bbdd10c9d2.log` (`252 <-> 43` cols): **`19,693 / 20,000` (`98.5%`) cells** matched as false damage (`42.5`-cell average skip on a `43`-col terminal).
  - Matches **`Primary[cur ^ 1]`** (exiting `Ctrl-O` or zooming back): `SWITCH_PRIMARY` (`1 B`, `cur ^= 1`) + giant skip (`95.7%–100%` matched across `1.46M–1.67M` cells; ~5 B round-trip).
  - Matches **neither** (first `Ctrl-O` verbose view): `SWITCH_PRIMARY` into `Primary[cur ^ 1]`, keeping `Primary[cur]` intact.
  - **`0` rows pushed** (bare `/usr/bin/clear`): `SCROLL_FLOOR_XOR(old_floor ^ cur_head)` (`1` varint; `O(1)` hide/restore).
- **Event-driven VT & compositor invariants `[IMPLEMENTED]`:**
  - `?2026h..l` supersedes Clear Hold and stays latched across `SIGWINCH` bursts (`backmux_screen_resize_sync` in `src/screen/screen_hooks.c`); released only by `?2026l`, `ESC c`, or EOF.
  - Non-output UI/scrollback dirtiness in `src/console/mux.c` (`was_dirty`) renders immediately without waiting on 16 ms output pacing or polling timers.
  - Plain spaces without `UNDERLINE | REVERSE | STRIKE | link` normalize to blank with `pen.bg`.
  - Bulk vs. 1-byte reads produce byte-identical output.
  - Resize guard rejects `0`, `> 1,024` on either axis, or `> 262,144` cells.

---

## 8. Bidirectional Playback, 37-Position Jog & 10-Stop `IdleSkip` `[IMPLEMENTED]`

- **37-Position Jog:** Position `19` pauses; `18` speeds per side with integer shifts `-7..=+10` (`1/128×..=1,024×`), retaining fractional progress across updates and reversals:
  - `1/128×..=1/2×` (`SlowSubBeat`): reconstruct target beat and step `1/1,024 s` sub-deltas.
  - `1×..=4×` (`SequentialBeat`): sequential stepping with sub-beat interpolation.
  - `8×..=64×` (`CoalescedDelta`): coalesce offscreen and flush once per display refresh.
  - `128×..=1,024×` (`BitmapJump`): direct jump via `PNBM` + `base` ordinal; skip idle gaps in `O(1)`.
- **3-Step Direct Seek:** (1) Load nearest full frame via EOF `PNBM` + `base` ordinal (or `.skey`/`.ekey`), (2) apply its direct differential with independent resting cursor, (3) step reversible transitions backward in strict reverse order to target sub-beat. For `N` unresolved writes over `[L, R)`, count exposed at `t` is `floor((2N(t - L) + (R - L)) / (2(R - L)))`.
- **10-Stop `IdleSkip`:** `1/16, 1/8, 1/4, 1/2, 1, 2, 4, 8, 15 s, Off`. Skip an entire gap strictly when `gap > threshold` (`gap == 2 s` at `2 s` plays normally; `gap > 2 s` skips immediately without waiting). Original timestamps and seek positions are preserved.

---

## 9. `PNSTRM01` Wire Protocol, Benchmarks & Harness-Intelligent `Ctrl-O`

### 9.1 `PNSTRM01` Wire Contract (`wire.rs`) `[IMPLEMENTED]`

- **Handshake (9 B):** `"PNSTRM01" | caps: u8` (`ROLE_CONTROL=1`, `WANT_MOUSE_OVERLAY=2`, `WANT_SUBBEAT=4`, `WANT_TIMED_FRAMES=8`, `WANT_CATCHUP=16`).
- **Envelope:** `tag: u8 | len: varint | payload[len]` (`MAX_WIRE_PAYLOAD = 1 MiB`; oversized objects fragment via `DN_FRAG = 0x07`).
- **Tags:**
  - Down: `0x01 DN_WELCOME` (`20 B`: `rows, cols, term_modes, h_spatial: u16 LE | logical_lines: u64 LE | epoch: u32 LE`), `0x02 DN_FRAME`, `0x03 DN_DICT`, `0x04 DN_HISTORY`, `0x05 DN_EVENT` (`0=Bell, 1=Title, 2=Osc52, 3=ChildExit i32, 4=Backpressure u16, 5=ExportReady, 6=ResizeOwner bool`), `0x06 DN_SPOOL_CHUNK` (`offset: u64 LE | kind: u8 | data`), `0x07 DN_FRAG`, `0x08 DN_TIMED_FRAME`.
  - Up (`ROLE_CONTROL`): `0x20 UP_TEXT`, `0x21 UP_KEY` (`4 B`: `code: u16 LE | mods | kind`), `0x22 UP_PASTE`, `0x30 UP_MOUSE` (`8 B`: `kind | button | mods | subcell_q4 [hi=X, lo=Y] | col: u16 LE | row: u16 LE`; golden left-press `(10, 6)` centered vector: `30 08 01 00 00 88 0A 00 06 00`).
  - Ctrl: `0x40 RESIZE`, `0x41 FOCUS`, `0x42 SIGNAL`, `0x43 SEEK`, `0x44 HISTORY`, `0x45 LIVE`, `0x46 EXPORT`, `0x47 SPOOL_ACK` (monotonic contiguous watermark), `0x48 TOMBSTONE_REAP`.
- **Holder I/O & `SpoolDir`:** `64 KiB` non-blocking `POLLOUT` PTY ring preserving unsent bracketed-paste closing `ESC[201~`; local 0-RTT replies to `DSR`/`CPR`/`DA1`/`DA2`/`DECRQM`/`OSC 10/11` unless `--passthrough`. Atomic `0600` spool files (`meta.bin`, `ack.offset`, `c_<offset:016x>_<kind>.bin`), never acknowledging/pruning across holes, discarding unsealed provisional tail on reconnect.

### 9.2 Verified Pre-Compression & Real-World Measurements

- **`pinot_rainbow` (`200×50`, 52 chars / 52 min):** `82,735 B` inline-glyph keyframe + `260 B` live steps (`5 B` each) = `84,371 B` across `2` files (`53` verified reverse seeks; `PNBM` = `8 B`).
- **`pinot_cost` (5 real traces, `9,480,667 B` raw VT):** see §5.1 table (`814,903 B` planar `be02f26` vs. `1,070,834 B` cell `PNCH006`; `2,252/2,252` beats `sequential == seek_beat`, `0` errors).
- **`d169215d8be4` (`59.45 MiB` raw, 16 `ED 3` redumps):** `PNCH006` = `4.30 MiB` across `8` files (vs. `23.64 MiB` / `117` files prior); Zstd `.pinot` = `864.5 KiB` (`70.4×`).
- **`c1bbdd10c9d2` (`100.4 MB` raw `agy` VT, 29 resizes + 3 launch subdirs):**
  - Current `.pinot` (`PNCH006`, intentionally raw `Codec::Stored`): **`34.76 MiB`** (`28M + 12K + 7.4M`; compresses to `9.92 MiB` per-chunk Zstd-3 / `6.06 MiB` whole-stream Zstd-9 even *with* duplicate dumps).
  - Adjacent `src/term/output.c` `.log` + `.output`: **`43.5 MB`** (`40 MB` `.log` + `3.5 MB` `.output`) because `backmux_output_write_compressed` starts an **isolated Zstd frame on every `<= 16 KiB` PTY `read()`** with no shared sliding window.
  - v3.0 projection (no duplicate resize/restart dumps + Dual-Primary `Ctrl-O` + sealed Zstd `PNCH007` + retiring isolated `.log` frames): `~1.5–2.0 MiB` raw / `~200–300 KiB` Zstd.

### 9.3 Harness-Intelligent `Ctrl-O` -> `.traj.zst` Filtered Viewer `[V3.0 NEXT]`

When a pane's foreground harness declares `tui_gestures.detail_toggle_key` (e.g., `Ctrl-O` / `0x0F` in `agy` and `claude`), Backmux intercepts that key in both native TUI and web player to open its FNV-32 spinner-deduplicated, ANSI- and case-stripped searchable & facet-filtered viewer straight over `.traj.zst` (falling back to `.pinot` text extraction), avoiding `ED 2 + ED 3` PTY floods. `Prefix + <key>` passes the raw byte through when explicitly desired. Full schema: [harness-intelligence-spec.md](harness-intelligence-spec.md).

### 9.4 Remaining Open Work Before v3.0 Freeze

1. **1-bit adaptive selector tuning (§5.1)** — restore `mode = 1` (`6-Layer Byte-Plane XOR`) alongside `mode = 0` (`Cell-XOR`) under `varint((len << 1) | mode)` and benchmark heuristic vs. dual-trial selection (plus optional coupled-skip planar) on `PNRAW001`, `c1bbdd10c9d2`, and `pinot_rainbow`.
2. **Cross-endpoint glyph generation serialization (§6)** alongside `Primary[0..=1]` generation IDs.
3. **Single Rust PTY owner** replacing the C broker/mux/shim split across local mux, remote shim, and web cord.
4. **Retiring `src/term/output.c`'s isolated-16 KiB-frame `.log` duplication** in favor of `.pinot` + continuous-window `.traj.zst`.
