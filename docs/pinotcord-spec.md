# Pinot / `pinotcord` Technical Specification (v2.0 — Quad-Stream Split-Plane)

**Version history**

The v2.0 text below describes the baseline. The unified protocol addendum
supersedes its periodic anchors, delta chains and spatial plane encoding.
See the [version 5 implementation notes](../crates/libth/PINOT5.md) for
the current bytes, controls and remaining differences.
**Format family:** `PINOT002` / `PNK2` (block) / `PNIX` (index) / `PNSTRM01` (live wire)  
**Scope:** Standalone `pinotcord` PTY protocol/recorder/player/web-cord binary and embedded Backmux console recording engine (retiring `THREC006`, `src/console/broker.c`, `src/shim/*`, `remote_embed.o`, and `third_party/libvterm`).

---

## 1. Quad-Stream Architecture & Core Invariants

**Pinot** (**P**ty **In** **O**u**t**) is a **quad-stream** binary terminal protocol, bidirectional recorder, and compact live WebGL/SVG terminal player (smaller than `xterm.js`). All four streams lock-step onto a single power-of-2 **`16 Hz` (`62.5 ms`)** clock (`Tick = (beat << 6) | sub`, `sub` in `0..=63`, `1/128×..1024×` exact integer bit-shifts):

| # | Stream | Arena / Wire | Purpose |
| --- | --- | --- | --- |
| 1 | **Logical Output Stream** (`R_logical`) | `LOGICAL_ARENA` + `UNDO_ARENA` | Non-XOR unwrapped UTF-8 + compact inline style spans for native top-down console output & scrollback. **Zero** 2D cell grids, **zero** trailing blank columns, **zero** soft-wrap bitmasks. Soft-wrapped dynamically at playback to `W_play`. |
| 2 | **Spatial Grid Stream** (`R_spatial`) | `SPATIAL_ARENA` | 6-layer lazy bit-sliced planar-XOR 2D grid of recorded dimensions `(W_rec, H_spatial)` (`0 <= H_spatial <= H_rec`) tracking terminal size `(W_rec, H_rec)` and attachment row `Y_spatial`. Emits **0 bytes** on pure console beats (`H_spatial == 0`). |
| 3 | **Keyboard Return Stream** | `UP_TEXT` `0x20`, `UP_KEY` `0x21`, `UP_PASTE` `0x22` | Client/browser `<textarea>` IME text, logical keys, and bracketed paste encoded against the child PTY's **live** modes into a bounded `64 KiB` non-blocking `POLLOUT` ring. |
| 4 | **Mouse Return & Corridor-Bézier Stream** | `UP_MOUSE` `0x30` | Fixed **8-byte payload** (**10-byte wire packet** with `tag` + `len` envelope) carrying raycasted `(col, row, subcell_q4)` coordinates, axis-inversion Corridor Cubic Bézier recording, split-plane wheel gating, and live SGR `?1006h` forwarding when requested by the app. |

### Viewport Partition & Top-Down Attachment Modes

Given playback viewport `(W_play, H_play)` and active recorded `(W_rec, H_rec, H_spatial)`:

```text
H_logical = max(0, H_play - H_spatial)
```

| Mode | Trigger | `H_spatial` & `Y_spatial` | Mouse & Scrollback Ownership |
| --- | --- | --- | --- |
| **Pure Console** | Primary screen, no active inline widget (`H_spatial == 0`) | `H_spatial = 0`; `SPATIAL_ARENA` emits `0 B` | Terminal/player owns scrollback, selection, OSC 8 links, wheel |
| **Top-Down Hybrid** (`pinned_bottom = 0`) | Primary screen, inline CLI (`agy` BubbleTea v2, `gemini`, `claude`, Ink) | `Y_spatial = min(R_wrapped, H_logical)` — attaches immediately below wrapped logical output as the screen fills top-down, clamping at `H_play - H_spatial` once full | If child never requests `?1000h..1006h` (e.g., `gemini`, `agy`), terminal/player keeps full mouse, selection, link clicks, and wheel ownership |
| **Bottom-Pinned Hybrid** (`pinned_bottom = 1`) | Explicit `DECSTBM` (`CSI 1 ; H r`, `H < H_rec`) | `Y_spatial = max(0, H_play - H_spatial)` | Wheel above `Y_spatial` scrolls `LOGICAL_ARENA` (sliding `R_spatial` off bottom: `visible_spatial = max(0, H_spatial - S_scroll)`); wheel on `R_spatial` forwards if `?1000h..1006h` |
| **Pure Spatial** (`alt_screen = 1`) | `?1049h` / `?47h` / `?1047h` (vim, htop, full-screen TUI) | `H_spatial = H_rec, Y_spatial = 0, H_logical = 0`; `LOGICAL_ARENA` freezes underneath untouched until `?1049l` | Mouse routes to PTY when `?1000h..1006h` is active; pointer overlay still records unconditionally |

### Core Design Invariants

1. **Zero Legacy `PNSB` `RowData` Duplication:** Primary console scrollback is **never** expanded to fixed-width `W_rec` cell planes, never spatial-XORed, and never double-written into `unshift_patch`es.
2. **Stateless $O(1)$ Bidirectional Stepping (Zero `Vec<Note>` Undo Stack):** Spatial deltas are self-inverse bitwise XOR (`B_{t-1} = B_t ^ Delta_t`); logical patches/truncates and spatial resizes link to `UNDO_ARENA` back-pointers.
3. **Zero-Cost Idle & Blink Suppression:** Silent PTYs block in `poll`/`epoll`/`kqueue` with `timeout = -1` (zero timers, zero heartbeats). `DECTCEM` (`?25 h/l`) blink toggles and `A -> 0 -> A` rewrites emit **0 bytes**.
4. **Single Universal Wire Format:** `PNSTRM01` runs unchanged over Unix domain sockets, SSH `--stdio`, and RFC 6455 WebSockets (`ws://` / `wss://`).

---

## 2. Frugal Exact-Width Storage Arenas

### 2.1 `LOGICAL_ARENA` — Unwrapped Lines & Compact Style Spans

An append-only store of unwrapped logical lines (`LineRecord`), terminated only at an explicit hard newline (`\n`) or end-of-stream, with a sparse external index table storing one `u32` byte offset every `64` lines (`0.0625 B/line`) for `O(1)` `line_id` lookup.

Inside `0x01 LOGICAL_APPEND` at beat `t`, `line_id` (`logical_line_head++`), `beat_created` (`t`), `version = 0`, and `prev_version_offset = 0` are **implicit** — plain lines pay only a **1-byte header**:

```text
head: u8
  bit 0     : HARD_NEWLINE (1 = terminated by '\n', 0 = open streaming tail)
  bit 1     : HAS_SPANS    (0 = default style, omits span_count completely)
  bits 2..7 : len_hi       (0..=62 inline byte_len; 63 => followed by varint(byte_len - 63))
utf8_payload: [u8; byte_len]
[if HAS_SPANS] span_count: varint, style_spans: [StyleSpan; span_count]
```

**Compact `StyleSpan` (`3–4 B` common case, vs `12+ B` raw structs):**

```text
delta_offset: varint   (relative to previous span end)
byte_len:     varint
style_mask:   u8
  bit 0: fg_idx: u8          (1..=255 folded xterm palette)
  bit 1: fg_rgb: [u8; 3]     (off-palette 24-bit TrueColor)
  bit 2: bg_idx: u8
  bit 3: bg_rgb: [u8; 3]
  bit 4: attrs_lo: u8        (bold, italic, underline, blink, inverse, strike, dim, concealed)
  bit 5: ext                 (attrs_hi: u8, optional SGR 58 ul_color, optional OSC 8 link_id: varint)
```

`OSC8_TABLE` interns unique hyperlink URIs (`u32` ID -> UTF-8 string, `0` = none) once per archive so repeated links pay only a 1-byte `link_id` varint.

### 2.2 `UNDO_ARENA` — $O(1)$ Copy-on-Write Version & Geometry History

An append-only sidecar arena enabling constant-time reverse stepping without replaying from a keyframe:
- **Superseded `LineRecord`:** Written by `0x03 LOGICAL_PATCH` (stores `version: varint`, `prev_version_offset: varint`, old `LineRecord`).
- **Truncated Range Marker:** Written by `0x04 LOGICAL_TRUNCATE` (stores `(old_head: u64, new_head: u64)` so reverse clears `TRUNCATED` flags in `O(1)`).
- **Superseded Spatial Snapshot:** Written by `0x10 SPATIAL_RESIZE` (stores `(old_w: u16, old_h_spatial: u16, old_flags: u8, old_planes)` so crossing `?1049h`/`?1049l`, resize, or `H_spatial` changes reverses in one step).

### 2.3 `SPATIAL_ARENA` — 6-Layer Lazy Planar-XOR Grid

Sized strictly to **`(W_rec, H_spatial)`** (`0 B` when `H_spatial == 0`), holding primary/alt state in 6 independent lazy little-endian 8-bit byte planes (`L_GLYPH`, `L_FG`, `L_BG`, `L_ATTR`, `L_UL_COLOR`, `L_LINK`). Unused layers allocate `0 B`; trailing all-zero upper planes (`p >= 1`) reclaim automatically on Full Keyframes.

- **8-Bit Palette + Lazy 24-Bit Escalation:** `0` = default, `1..=255` = indexed xterm palette (xterm `255` `#eeeeee` folds to `254` `#e4e4e4`; exact-RGB palette matches fold to `1..=255`). Off-palette TrueColor encodes as `256 + ((r << 16) | (g << 8) | b)` and allocates upper byte planes lazily with zero header mode switches.
- **Aged-Frequency Seniority Glyph Table (`L_GLYPH`):** `0` = blank/unformatted space/wide-trail, `1..=95` = ASCII `0x20..=0x7e`, `96..=127` = prime 7-bit senior slots (`< 128`, 1-byte varint), `128..=255` = upper-byte Plane 0, `>= 256` = evictable Plane 1+ overflow. On Full Keyframes, apply `freq >>= 1`, evict absent zero-freq glyphs, shift hot survivors downward into `96..=127` (tie-break by `seniority`), and reclaim Plane 1 whenever `max_id <= 255`.
- **100%-Dense 8-Bit Forward-Jump Planar Bytecode:**
  - `changed_planes_mask: varint` (plane-0 of `L_GLYPH, L_FG, L_BG, L_ATTR` sit in bits `0..=3`, **1 byte** in the common 8-bit case, scaling cleanly to 24 bits).
  - `0x00..=0x7E` `JUMP_SHORT`: skip `op + 1` (`1..=127`) zero bytes in **1 byte**.
  - `0x7F + varint(jump - 128)` `JUMP_LONG`: skip `>= 128` zeros (`200` fake damages = exact `[0x7F, 0x48]`, **2 bytes**).
  - `0x80..=0xDF` `LIT_RUN`: XOR-apply `(op - 0x80) + 1` (`1..=96`) non-zero bytes.
  - `0xE0..=0xFE` `REP_SHORT` (`3..=33` + 1 byte) & `0xFF + varint(rep - 34) + 1 byte` `REP_LONG`.
  - Implicit trailing skip: remaining zeros emit **0 bytes**.

---

## 3. Empirical VT Capture & Boundary Rules

Verified against live **`agy` (Go `charmbracelet/bubbletea/v2`)** session traces (`5,658` captured `?2026h..l` frames): `agy` runs on the primary screen, **never** sends `?1049h`, `DECSTBM`, or `?1000h..1006h`, and repaints inline via `\x1b[?2026h ... \x1b[<N>A` (`CUU`) + differential `\r`/`\x1b[<M>C`/`\x1b[<M>D`/`\n` `... \x1b[?2026l`.

1. **Drain-Before-Diff & `?2026h..l` Hold:** Drain all ready PTY bytes before diffing (holding commits across `CSI ? 2026 h ... l`). Zero per-escape `EL`/`ED` damage hooks. Multiple `\r` progress overwrites within one `62.5 ms` beat coalesce into **one** end-of-beat `LOGICAL_EXTEND` or `LOGICAL_PATCH`.
2. **Primary-Screen Boundary Detection (Zero Process-Name Hardcoding):**
   - **Pure Spatial (`?1049h`/`?47h`/`?1047h`):** Freeze `LOGICAL_ARENA` pointers, emit `0x10 SPATIAL_RESIZE(W_rec, H_rec, flags = ALT_SCREEN)`. On `?1049l`, emit `0x10` restoring primary `(W_rec, saved_H_spatial, flags)`.
   - **Explicit `DECSTBM` (`CSI 1 ; H r`, `H < H_rec`):** Emit `0x10` with `H_spatial = H_rec - H`, `pinned_bottom = 1`.
   - **Relative upward movement (`CUU`, `CPL`, `RI`)** measures the greatest upward reach from the active end of the console during the redraw. Include the current row in the spatial extent. Keep the preceding text as unwrapped logical lines immediately, including visible lines that have never scrolled off the pane. A subsequent redraw can change the extent. Absolute positioning is separate from relative movement.
3. **Reflow-Safe Cursor Domain:** Each beat cursor record carries a 1-bit domain tag:
   - `0` = Logical tail cursor `(byte_offset: varint, flags: u8)` — reflows automatically with `W_play`.
   - `1` = Spatial cursor `(spatial_row: varint, spatial_col: varint, flags: u8)` inside `R_spatial`.
   - In PINOT002 v4, non-keyframe beat flag `0x40` adds a varint after the optional mouse mode. XOR the previous and current packed cursors (domain bit 39, flags 32–38, logical offset or `row << 16 | col` below). Omit a zero change. The same operation restores the cursor in reverse.
4. **Idle & Hosting-Shell Launch Boundary:** Silent beats emit bit `0` in `ActiveBeatBitmap` (`0 B`). `inherited_rows: u16` records pre-existing shell rows on `Ctrl-Space /` launches so scoped history skips them cleanly.

### 3.5 Fake Clear-Screen Hold, Blank Normalization & Boundary Invariants

Derived from auditing `src/console/record_feed.c`, `src/console/record_moves.c`, and `crates/libth/tests/rec6_*.rs` against real TUI output:

1. **Fake Clear-Screen Suppression (`Clear Hold`):** Full-screen erases (`CSI 2 J`, `CSI 0 J` at `(0, 0)`, `CSI 1 J` at `(rows-1, cols-1)`, `ESC c` RIS, and `?1049h`/`?47h`/`?1047h`) emitted outside `?2026h` stage a Clear Hold (up to `16 ms` of PTY silence live, capped at `1 beat = 62.5 ms` across a beat boundary). Back-to-back clears with zero visible cells drawn (`clear_drawn == false`) stay in the same hold so no blank frame is ever emitted; a second clear *after* drawing (`clear_drawn == true`) commits the completed first picture first. Diffing the final redrawn frame against `spatial_prev` from *before* the clear yields `A ^ A = 0x00` (zero flicker, zero false Full-Keyframe promotion). `CSI 3 J` (`ED 3`) truncates `LOGICAL_ARENA` history.
2. **Canonical Blank-Cell & Space Normalization:** Any cell displaying only background (unwritten, `EL`/`ED`/`ECH`-erased, plain `' '` without `UNDERLINE | REVERSE | STRIKE` or `OSC 8` link, or wide-char trail) normalizes to `L_GLYPH = 0, L_FG = 0, width_bits = 0` (preserving `L_BG`). Erasing with `\x1b[K` and overwriting with spaces produce `0` XOR bytes, and 1-column cells never flip `L_ATTR` width bits.
3. **Bounded `?2026h` Sync-Hold Watchdog:** Unclosed `?2026h` synchronized updates auto-release after `16 beats` (`1.0 s`) so a wedged or truncated producer cannot suppress recording indefinitely.
4. **Read-Boundary Split Invariance:** Splitting identical VT bytes into `1-byte` reads versus bulk reads within a beat (or across a held clear / `?2026h` update) produces identical `PinotArchive` state and zero false scroll shifts.
5. **Interior Redraw Isolation:** Redrawing interior rows without scrolling row `0` off the top edge never appends or duplicates `LOGICAL_ARENA` history.
6. **Oversized Resize Guard:** Dimensions `== 0`, `> 1024` per axis, or `rows * cols > 262_144` are rejected/ignored before allocating any byte plane.
7. **Periodic Overwrite / Spinner Compaction:** Repeated periodic in-place overwrite cycles remain compact and losslessly steppable forward and backward.
8. **Active-Screen Glyph Compaction Safety:** Half-block (`▀`/`▄`) and Braille (`⠀..⣿`) glyphs used across live viewports and keyframes must never alias or drop during `< 128` downward table compaction.

---

## 4. Beat Frame Opcodes, Keyframes & 15-Second Blocks (`PINOT002` / `PNK2`)

Each active beat `t` carries only active domain mutations:

| Opcode | Name | Payload | Semantics |
| --- | --- | --- | --- |
| `0x01` | `LOGICAL_APPEND` | `count: varint, [LineRecord]` | Append `count` new unwrapped lines (`head: u8` implicit metadata). |
| `0x02` | `LOGICAL_EXTEND` | `delta_len: varint, utf8, [StyleSpan]` | Stream bytes/spans onto open tail line (`HARD_NEWLINE == 0`) without a new `line_id`. |
| `0x03` | `LOGICAL_PATCH` | `target_line_id: varint, prev_undo_off: varint, version: varint, LineRecord` | Save prior version to `UNDO_ARENA`, replace `target_line_id` in place (`\r` progress bars). |
| `0x04` | `LOGICAL_TRUNCATE` | `old_count: varint, new_count: varint, undo_off: varint` | Mark `[new_count .. old_count)` `TRUNCATED = 1`; reversible in `O(1)`. |
| `0x10` | `SPATIAL_RESIZE` | `new_w: u16, new_h_spatial: u16, flags: u8 [alt\|pinned_bottom], prev_spatial_undo_off: varint, kf_planes` | Resize or mode-switch `R_spatial` with `O(1)` backward restore via `UNDO_ARENA`. |
| `0x11` | `SPATIAL_XOR` | `changed_planes_mask: varint, zero_rle_planes` | Planar XOR strictly over `(W_rec, H_spatial)`. Promotes to Full Spatial Keyframe when `sizeof(diff_ka) >= 0.90 * sizeof(full_a)`. |
| `0x12` | `CURSOR` | `domain_and_flags: u8, ...` | Absolute cursor at a keyframe or in a legacy v2/v3 beat. |
| `0x13` | `SUBBEAT` | `count: varint, [(subtick: u8 0..=63, delta)]` | Optional `2^-10 s` intra-beat deltas (skipped at `>= 8×` and seeks). |
| `0x14` | `MOUSE` | `count: varint, [MouseEvent; 8 B]` | End-of-beat coalesced pointer overlay events. |
| `0x15` | `SPATIAL_ROTATE` | `top: varint, bot: varint, k_zz: varint, payload_len: varint, xor_payload` | Exact reversible in-place row rotation (`DECSTBM`/scroll) plus residual planar XOR diff (v3 archives). |

### 2-Tier Radix-16 Seek Index & `PNK2` Container

- **Keyframe Checkpoint:** `beat_index: u32`, `logical_line_head: u64`, `logical_tail_bytes: u32`, `undo_arena_offset: u64`, `spatial_w: u16`, `spatial_h: u16`, `spatial_flags: u8`, `spatial_snapshot` (Zstd-optional in sealed archives), plus epoch-scoped glyph snapshot `[96 .. 96 + count)`.
- **Tier-1 Direct Diff Anchors (every 16 beats / 1 s):** `SPATIAL_XOR(B_K ^ B_A)` directly against active Tier-0 `B_K` (never chained), promoting to Full Keyframe `K'` when `>= 90%` of full encoded size. The picture replay budget is `1 K + 1 A + <= 8 beat ops`. Version 4 can seal a fallback anchor on the ninth change when the next checkpoint cannot be used in reverse. The budget excludes restoring metadata and undo entries.
- **15-Second (`240`-Beat) Block (`PNK2`):** `16 B` header (`block_index`, `logical_head`, `initial_w`, `initial_h_spatial`) + `M` active beat records + sparse `u16`/`u32` offset directory + fixed `60 B` (`ActiveBeatBitmap` + `KeyframeBitmap`) footer. `PNIX` archive trailer maps `block_index -> (file_offset, active_kf_offset)` alongside `LOGICAL_ARENA`, `UNDO_ARENA`, and `OSC8_TABLE` offsets.
- **Codec:** `0` = Stored (live wire default), `1` = Zstd, `2` = seeded Zstd dictionary (sealed archives).

---

## 5. Deterministic Playback, Reflow, Multi-Speed & Mouse Raycasting

### 5.1 Width Reconciliation, Soft-Wrap & Top-Down Composition

1. **Playback dimensions.** Hybrid playback uses the recorded columns for both the grid and soft wrapping. The browser scales the font to those columns and uses the available height to determine how many rows to show. Alternate-screen playback uses the recorded rows and columns. Pure console playback wraps at the viewing width. The low-level fixed-cell viewport supports horizontal clipping and panning.
2. **Logical Soft-Wrap:** Active (`TRUNCATED == 0`) `LineRecord`s wrap by Unicode grapheme display width `D` into `max(1, ceil(D / W_play))` rows; width-2 CJK/emoji that cannot fit in 1 remaining column wrap cleanly leaving 1 padding cell; `StyleSpan`s split seamlessly by UTF-8 byte offset.
3. **Top-Down Placement (`S_scroll >= 0`):**
   - `H_logical = max(0, H_play - H_spatial)`.
   - Skip the bottom-most `S_scroll` wrapped rows walking backward from `logical_line_head - 1` (clamped to `logical_tail_bytes`), filling rows `[0 .. H_logical - 1]`.
   - If `pinned_bottom == 0` and total wrapped rows `R_wrapped < H_logical`, place `R_spatial` at **`Y_spatial = R_wrapped`** (top-down natural fill, zero blank gap); otherwise `Y_spatial = H_logical`. When `S_scroll > 0`, slide `R_spatial` downward (`visible_spatial = max(0, H_spatial - S_scroll)`).
4. **Resize Anchor Preservation:** When `W_play` changes with `S_scroll > 0`, capture `(anchor_line_id, anchor_grapheme_offset)` at `(row = 0, col = 0)`, re-wrap to new `W_play`, and recompute `S_scroll` so the anchor stays pinned at row `0`.

### 5.2 Multi-Speed Execution Regimes (`1/128×` to `1024×`)

| Speed | Span | Strategy |
| --- | --- | --- |
| `1/128×` – `1/2×` | `2^-7..2^-1` | Reconstruct beat `T`, step `SUBBEAT` (`0x13`) at `2^-10 s` tick resolution. |
| `1×` – `4×` | `2^0..2^2` | Sequential beat forward/backward stepping + `120–240Hz` sub-beat interpolation. |
| `8×` – `64×` | `2^3..2^6` | Offscreen coalesced delta stepping; flush once per vsync (`~16.67 ms`). |
| `128×` – `1024×` | `2^7..2^10` | `PNIX` + `ActiveBeatBitmap`/`KeyframeBitmap` jumping (`<= 8` beat ops); idle blocks skip in `O(1)`. |

### 5.3 Live WebGL/SVG Player Raycasting (`< xterm.js`) & Corridor-Bézier Pointer

- **3D Monitor / Lens / CRT Raycasting:** Pointer events `(clientX, clientY)` inverse-project through the active 3D monitor bezel, pan/zoom lens (`root._thCellAt`), and CRT barrel-distortion shader (`crt.screenUv`) into exact `(col, row)` **plus 4-bit sub-cell coordinates `subcell_q4`** (`(fx << 4) | fy`), packed into the 8-byte `UP_MOUSE` (`0x30`) payload (10 bytes on the wire including `[0x30, 0x08]`) at zero extra wire cost.
- **Corridor-Bézier Recording:** Each visited cell `(col, row)` is a `1 × 1` unit corridor box; cubic Bézier knots drop **only** on discrete click/release/wheel (crisp `V` corners), idle pauses, or strict axis sign inversions (`+ <-> -`; `dx == 0` or `dy == 0` never drops a knot, preventing stepped mini S-curves on shallow diagonals).

---

## 6. `PNSTRM01` Bidirectional Wire Protocol & Durable Spool

Full-duplex framing across Unix sockets (`0600`), raw SSH `--stdio`, and RFC 6455 WebSockets (`ws://`/`wss://`):
- **Unix / `--stdio` Handshake (9 B):** `"PNSTRM01"` + `caps: u8` (`ROLE_CONTROL=1`, `WANT_MOUSE_OVERLAY=2`, `WANT_SUBBEAT=4`, `WANT_TIMED_FRAMES=8`).
- **Browser WebSocket Role Negotiation:** Authenticated during the HTTP upgrade (`?key=<control_key|watch_key>` on `pinotcord --web`, or `HttpOnly` session cookie + `Origin` check on `backmux web`); the server assigns `ROLE_CONTROL` + `WANT_TIMED_FRAMES` authoritatively and rejects spool tags (`0x06`, `0x47`, `0x48`) on browser sockets.
- **Envelope:** `tag: u8 | len: varint | payload[len]` (`1 MiB` single-frame limit; payloads `> 1 MiB` fragment via `DN_FRAG` `0x07`, up to `32 MiB` reassembly).

| Direction | Tag | Name | Summary |
| --- | --- | --- | --- |
| Down | `0x01` | `DN_WELCOME` | `rows, cols, term_modes: u16, h_spatial: u16, logical_lines: u64, epoch: u32` (20 B) |
| Down | `0x02` | `DN_FRAME` | Legacy live Beat / Sub-Beat Split-Plane delta packet (`0x01..0x15`) |
| Down | `0x03` | `DN_DICT` | Epoch glyph dictionary snapshot or intra-epoch additions |
| Down | `0x04` | `DN_HISTORY` | `LOGICAL_ARENA` unwrapped line slice response |
| Down | `0x05` | `DN_EVENT` | `bell`, `title`, `osc52`, `child_exit(code)`, `input_backpressure(queued)`, `export_ready`, `resize_owner(u8)` (sub-kind `6`, `1`=owner / `0`=non-owner) |
| Down | `0x06` | `DN_SPOOL_CHUNK` | `(offset: u64, kind: u8, data)` durable block/arena chunk (holder/hub only, never browser WS) |
| Down | `0x07` | `DN_FRAG` | `(orig_tag: u8, transfer_id: u32, total_len: u32, offset: u32, data)` fragment for `> 1 MiB` payloads (`32 MiB` reassembly bound) |
| Down | `0x08` | `DN_TIMED_FRAME` | Negotiated (`WANT_TIMED_FRAMES`): `(kind: u8 [Live=0, SeekPreview=1, LiveResync=2], abs_tick: u64, snapshot_gen: u64, dict_len: varint, dict_bytes, frame_bytes)` preserving exact silent-gap timing and isolating per-viewer seek previews |
| Up (`CONTROL`) | `0x20` | `UP_TEXT` | Raw UTF-8 / hidden `<textarea>` IME text (**3 B** for 1 ASCII char) |
| Up (`CONTROL`) | `0x21` | `UP_KEY` | `(key_code: u16, mods: u8, kind: u8)` live `DECCKM`/`DECKPAM`/`modifyOtherKeys`/Kitty encode |
| Up (`CONTROL`) | `0x22` | `UP_PASTE` | Bracketed `?2004h` wrap + `\x1b[201~` sanitization |
| Up (`CONTROL`) | `0x30` | `UP_MOUSE` | Fixed **8 B payload** (**10 B** packet: `[0x30, 0x08, ...]`) raycasted `(kind, button, mods, subcell_q4, col:u16, row:u16)`. **Terminal-owned default:** when child has no `?1000h..1006h` (`gemini`, `agy`), mouse never leaks to `stdin` (selection, OSC 8 links, scrollback stay local); wheel above `Y_spatial` scrolls `LOGICAL_ARENA` unless `BypassLocalScroll` is set |
| Ctrl | `0x40..0x46` | `RESIZE/FOCUS/SIGNAL/SEEK/HISTORY/LIVE/EXPORT` | Out-of-band `TIOCSWINSZ`, `?1004h`, `killpg`, TiVo seek, history, live snap, `.html`/`.mp4`/`PINBIN01` export (`RESIZE`/`FOCUS`/`SIGNAL` require `ROLE_CONTROL`) |
| Ctrl | `0x47..0x48` | `CTRL_SPOOL_ACK` / `CTRL_TOMBSTONE_REAP` | Monotonic `confirmed_offset` pruning (`<= confirmed_offset` only) and anti-orphan reap (holder/hub only, never browser WS) |

- **Non-Blocking `64 KiB` PTY `POLLOUT` Ring:** Input writes never block the event loop; `CTRL_SIGNAL`, recording, and seeking stay live even if child `stdin` wedges.
- **Zero-RTT Local VT Responder:** Answers `DSR`/`CPR`/`DA1`/`DA2`/`DECRQM`/`OSC 10/11` directly from the holder (zero duplicate `CPR`s across `N` attached viewers).

---

## 7. Standalone `pinotcord` & Embedded Backmux Holder Architecture

- **Zero Heavy Dependencies in Standalone `pinotcord` (~1 MB target):** `libc`, `vte`, `unicode-width`, `zstd-safe` — zero Tokio, `axum`, `rustls`, SQLite, or AI crates. Includes embedded zero-Tokio HTTP/1.1 + RFC 6455 WS server (`--web`), `control_key`/`watch_key` auth, `.html` WebGL player export, `ffmpeg` `.mp4` export, and `PINBIN01` standalone searchable executables.
- **Backmux `backmux-holder` (~1.45 MiB with `holder-tls`):** Plugs `BackmuxHolderHooks` into the exact same `th::pinot` crate: Vault `SecretMasker` (`MaskStream`) before VT/record/spool/stream, idle-typing `pty_msg` queue via wake pipe fd, atomic `0600` exit metadata stamp, durable `SpoolDir` (`meta.bin` + `ack.offset` + `c_<off>_<kind>.bin`), and Bomgar-style outbound `wss://` cord with reconnect replay and `CTRL_TOMBSTONE_REAP`.
- **Clean Cutover:** Retires `THREC006`, `src/console/broker.c`, `src/shim/*`, `remote_embed.o`, `third_party/libvterm`, and v1 `PNSB` `RowData` scrollback with zero legacy format fallback.
