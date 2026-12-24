# Pinot / `pinotcord` Technical Specification (v3.0 — Unified 1D Carry-EOL, Dual-Primary & Self-Inverse XOR)

**Status:** Authoritative design specification (supersedes v2.0 `LOGICAL_ARENA` unwrapped UTF-8 strings, viewer-side `wrap_line()` soft-wrapping, `UNDO_ARENA` text patches/splices, `LogicalReflow` double-stored byte-diff streams, and per-relaunch `<start_ns_hex>/` directory islands).  
**Format family:** `PINOT002` / `PNCH007` (sealed chunks) / `PNIX` (index) / `PNSTRM01` (live wire) / `.traj.zst` (durable trajectory).  
**Scope:** Standalone `pinotcord` PTY protocol/recorder/player/web-cord binary and embedded Backmux console recording engine.

---

## Architecture Overview: Two Strictly Separated Recording Roles

1. **Reversible Visual Terminal State (`.pinot` / `PNSTRM01`):** Dual-Primary (`Primary[0]`, `Primary[1]`) 1D carry-EOL active-cell scrollback + 6-plane `SPATIAL_ARENA` screen grid, encoded exclusively with forward-only `MOVE_FORWARD(N)` false-damage skips, color-preserving wrap toggles, and self-inverse 6-plane XOR (`0 B` duplicate undo stream; wire packet == stored record). Sealed `PNCH007` chunks are **Zstd-compressed**; only the open active tail chunk streams uncompressed.
2. **Append-Only Durable Structured Trajectory (`.traj.zst`):** Structured harness stdio (`agy --output-format stream-json`, `claude --output-format stream-json`, `codex app-server` JSON-RPC) or live sidecar `.jsonl` events streamed straight into a **continuous-window append-only Zstd log**, replicated incrementally once by byte watermark and indexed by beat/turn offset. Immutable historical facts are never reversed, XORed, or pushed into `PNUN`.

---

## 1. Streams, Dual-Primary Buffers & Core Invariants

All streams lock-step onto a single power-of-2 **`16 Hz` (`62.5 ms`)** clock (`Tick = (beat << 6) | sub`, `sub` in `0..=63`, `1/128×..=1024×` exact integer bit-shifts):

| # | Stream | Arena / Wire | Purpose |
| --- | --- | --- | --- |
| 1 | **Dual-Primary 1D Carry-EOL Scrollback** (`R_scroll`) | `Primary[0]`, `Primary[1]` | Active 6-plane cells pushed off primary row `0`, terminated by an explicit `[EOL]` token at each row's active end (never expanding `\x1b[K` into trailing null padding out to `W_rec`). Rendered **1:1 without viewer re-wrapping** (clip/pan if narrower, blank-pad if wider). |
| 2 | **6-Plane Spatial Viewport** (`R_spatial`) | `SPATIAL_ARENA` | Active viewport `(W_rec, H_spatial)` (`0 <= H_spatial <= H_rec`). Streaming down on primary appends forward (`0 ^ cell = cell`); upward cursor jumps (`CUU`, `CPL`, `RI`, `VPA`, `CUP` above `max_touched_row`) diff cell-by-cell with forward skips and 6-plane XOR. |
| 3 | **Keyboard Return Stream** | `UP_TEXT` `0x20`, `UP_KEY` `0x21`, `UP_PASTE` `0x22` | Client/browser `<textarea>` IME text, logical keys, and bracketed paste encoded against live PTY modes into a bounded `64 KiB` non-blocking `POLLOUT` ring. |
| 4 | **Mouse Return & Corridor-Bézier Stream** | `UP_MOUSE` `0x30` | Fixed `8 B` payload (`10 B` wire packet with `tag` + `len`) carrying raycasted `(col, row, subcell_q4)` coordinates, Corridor-Bézier recording, and terminal-owned mouse/wheel default whenever the child has not requested `?1000h..1006h`. |
| 5 | **Durable Structured Trajectory Sink** | `.traj.zst` | Continuous-window Zstd stream of structured harness JSON events + gutter-stripped content hash index so UI lines (`● Ran (...)`) link directly to full tool inputs/outputs without needing `Ctrl-O` inside the PTY. |

### Viewport Partition & Attachment Modes

```text
H_logical = max(0, H_play - H_spatial)
```

| Mode | Trigger | `H_spatial` & `Y_spatial` | Mouse & Scrollback Ownership |
| --- | --- | --- | --- |
| **Pure Console** | Primary screen, no inline widget (`H_spatial == 0`) | `H_spatial = 0`; `SPATIAL_ARENA` emits `0 B` | Terminal/player owns scrollback, selection, OSC 8 links, wheel |
| **Top-Down / Inline Hybrid** (`pinned_bottom = 0`) | Primary screen, inline CLI (`agy`, `gemini`, `claude`, Ink) | `Y_spatial = min(R_scroll_rows, H_logical)`. Framed bottom chatboxes (`status/spinner + top rule + prompt [1..N wrapped rows] + bottom rule + footer`, minimum **`5` rows**, growing dynamically as user input wraps) stay inside `SPATIAL_ARENA` so prompt edits never leak into scrollback. | Without `?1000h..1006h`, terminal/player keeps full selection, link clicks, and wheel ownership |
| **Bottom-Pinned Hybrid** (`pinned_bottom = 1`) | Explicit `DECSTBM` (`CSI 1 ; H r`, `H < H_rec`) | `Y_spatial = max(0, H_play - H_spatial)` | Wheel above `Y_spatial` scrolls `Primary[cur]`; wheel on `R_spatial` forwards if `?1000h..1006h` |
| **Pure Spatial** (`alt_screen = 1`) | `?1049h` / `?47h` / `?1047h` (vim, htop, full-screen TUI) | `H_spatial = H_rec, Y_spatial = 0, H_logical = 0`; `Primary[0..=1]` freeze untouched until `?1049l` | Mouse routes to PTY when `?1000h..1006h` is active; pointer overlay still records |

### Core Invariants

1. **No Viewer Re-Wrapping:** Scrollback rows display **1:1 at their captured layout** (clipped/panned when `W_play < row.len`, padded with blank cells when `W_play > row.len`). Width-summarized tool lines (`● Edited 3 files (...)`), tables, dividers, and multi-column banners are never mangled by synthetic re-wrapping. A 1-bit `wrapped_from_prev` flag per row is kept solely for clipboard copy line-joining and wrap-toggle matching.
2. **Strictly Self-Inverse Transitions (`0 B` Text Undo Duplication):** Every cell, row, cursor, buffer-switch, and floor transition is self-inverse (`reverse(op)` applies the exact same payload bytes, flipping only `INSERT <-> DELETE` direction bits and `cur ^= 1`). Live transport frames equal stored chunk records.
3. **Appended Restarts (Continuous Process Timeline):** Relaunches and resumes of a process record (e.g. `agy --resume`) **append to the same `.pinot` stream** with a lightweight run-boundary marker rather than starting a fresh `<start_ns_hex>/` directory from empty state. Startup transcript re-dumps diff against existing `Primary[cur]` at near-zero byte cost.
4. **Append-Only Session Glyph Dictionary:** `0` = blank/wide-trail, `1..=95` = ASCII `0x20..=0x7E`, `>= 96` = session-scoped UTF-8 graphemes minted inline via `0xF5` on first appearance and **never** evicted or reassigned within the stream. This guarantees `old_glyph ^ new_glyph` and `old_glyph ^ 0` stay valid across the entire launch in both `Primary[0..=1]` and `SPATIAL_ARENA`, retiring the 64-epoch eviction table.
5. **Event-Driven Mode 2026 Across Resizes:** `SIGWINCH` / `TIOCSWINSZ` (`backmux_screen_resize` and `PinotVt::on_resize`) **never** clears an active DEC Mode 2026 (`?2026h..l`) latch; only `?2026l`, `ESC c` (RIS), or EOF releases it. Non-output compositor UI dirtiness (wheel/key scrollback, overlays, input) renders immediately without waiting on 16 ms output pacing or periodic timers.
6. **Canonical Blank Normalization & Guardrails:** Any cell displaying only background (unwritten, `EL`/`ED`/`ECH`-erased, plain `' '` without `UNDERLINE | REVERSE | STRIKE` or OSC 8 link, or wide trail) normalizes to `L_GLYPH = 0, L_FG = 0, width_bits = 0`. Dimensions `== 0`, `> 1024`, or `rows * cols > 262_144` are rejected before allocation. Identical VT bytes split across `1`-byte vs. bulk reads produce identical archive state.

---

## 2. Unified 6-Plane Cell + 1D Carry-EOL Stream & Self-Inverse Bytecode

### 2.1 Six Cell Planes

Both `SPATIAL_ARENA` and `Primary[0..=1]` store cells across six independent planes:

- `L_GLYPH`: `0` blank/wide-trail, `1..=95` printable ASCII (`0x20..=0x7E`), `>= 96` append-only session UTF-8 grapheme dictionary IDs.
- `L_FG` / `L_BG` / `L_UL_COLOR`: `0` default, `1..=255` folded xterm palette (`255` `#eeeeee` -> `254` `#e4e4e4`), `>= 256` (`256 + ((r << 16) | (g << 8) | b)`) 24-bit TrueColor.
- `L_ATTR`: bold, italic, underline style, blink, reverse, strike, dim, conceal, `WIDE_LEAD` / `WIDE_TRAIL`.
- `L_LINK`: `0` none, `>= 1` append-only `OSC8_TABLE` hyperlink URI ID.

### 2.2 Carry-EOL & Color-Preserving Wrap Opcodes

When a program like `agy` re-renders across widths, it emits `\x1b[m\x1b[K\r\n  <restore-color>` (clear color, clear to EOL, newline, indent, restore color) at soft-wrap points:

- **`[EOL]` token:** Marks the active end of a physical scrollback row immediately after its last non-blank cell, discarding `\x1b[m\x1b[K` trailing null padding.
- **`WRAP_BREAK(indent: u8)`:** Encodes `\r\n` + `indent` leading spaces while **carrying the active SGR style across the break** without emitting clear-color or clear-to-EOL. Because `' '` at wide width and `WRAP_BREAK(indent)` at narrow width are both **1 token**, toggling between them keeps the 1D cell index aligned so every subsequent word and `[EOL]` token remains a pure `MOVE_FORWARD(N)` skip.
- **`CLEAR_COLOR`:** Explicit `SGR 0` style-reset token when foreground/background/attributes genuinely return to default.
- **`CLEAR_TO_EOL` (`old ^ 0`):** On rows that shorten (e.g. width-truncated `● Ran (...long...)` -> `● Ran (...)` or shorter `────` dividers), trailing columns `[new_len .. old_len)` emit `old[c] ^ 0 = old[c]`, zeroing those cells back to `[0; 6]` and shrinking `row.len` before `[EOL]`. Reversing applies the exact same XOR bytes (`0 ^ old[c] = old[c]`) to restore the longer tail.

**Empirical verification on real `c1bbdd10c9d2.log` zoom/unzoom dumps (`252` cols `2.77 MB` <-> `43` cols `3.18 MB`):**
- Stripping `\x1b[K` blank padding and carrying `[EOL]` in a 1D active-cell stream yields **`19,693 / 20,000` (`98.5%`) cells matching directly as false damage**, collapsing into `MOVE_FORWARD(N)` skips averaging **`42.5` cells per run** on a **`43`-column** terminal (jumping from wrap break to wrap break, up to `246+` cells on unwrapped lines).
- Same-width return dumps (`43_a -> 43_b`, `252_a -> 252_b`) match across **`95.7%–100%`** of `1.46M–1.67M` cells (`hit=15` and `hit=17` were byte-identical across all `2,816,009 B`).

### 2.3 Unified Private-Cursor Cell-XOR Instruction Set

| Opcode | Name | Semantics |
| --- | --- | --- |
| `0x00..=0x7F` | `LIT_GLYPH_XOR` | Apply literal glyph XOR (`0..=127`) + active style XOR palette slot and advance cursor by 1. |
| `0x80..=0xBF` | `MOVE_FORWARD_SHORT` | Skip `(op & 0x3F) + 1` (`1..=64`) unchanged cells (`0` cell bytes; self-inverse). |
| `0xC0..=0xDF` | `REPEAT_XOR` | Repeat previous cell XOR `(op & 0x1F) + 2` (`2..=33`) times. |
| `0xE0..=0xEF` | `STYLE_LRU_XOR` | Select style-XOR delta from 16-slot move-to-front LRU palette. |
| `0xF0` | `GLYPH_XOR_VARINT` | Apply varint glyph XOR `>= 128` (`old ^ new`). |
| `0xF1` | `MOVE_FORWARD_LONG` | Skip `u16` (`1..=65,535`) unchanged cells (`0xF1` + varint for `> 65,535` in 1D scrollback skips). |
| `0xF2` | `SPATIAL_ADDR` | Address `(row: u16, col: u16)` in `SPATIAL_ARENA` (used only when jump `> 65,535` cells). |
| `0xF3` | `STYLE_MASK_XOR` | 5-bit mask (`fg, bg, attr, ul_color, link`) + 3-bit RGB flags + present varint XORs; pushes to LRU slot 0. |
| `0xF4` | `SPATIAL_ROTATE` | Rotate inclusive row range `[top..=bot]` by signed `k` (modulo height) then apply residual XOR; reverse applies residual XOR then rotates by `-k`. |
| `0xF5` | `GLYPH_DEF_INLINE` | Mint next append-only session UTF-8 grapheme ID (`>= 96`) inline (single 2–4 B codepoints use lead byte `0xC2..=0xF4` with zero length overhead). |
| `0xF6` | `WRAP_TOGGLE` | Self-inverse toggle between `' '` (1 cell) and `WRAP_BREAK(indent: u8)` carrying active SGR color. |
| `0xF7` | `EOL_XOR` | Self-inverse `[EOL]` boundary marker / `CLEAR_TO_EOL` trim boundary. |
| `0xF8` | `CLEAR_COLOR` | Toggle/apply `SGR 0` default style reset without emitting 5-field mask. |
| `0xFF` | `STREAM_END` | Terminate non-empty instruction stream. |

---

## 3. Stateless `ED 3` (`CSI 3 J`) Dual-Primary Dispatch & False-Damage Diff

On `ED 3`, **neither** `Primary[0]` nor `Primary[1]` is discarded. Hold both buffers intact and hash rows pushed off row `0` by their **distinctive left half** (`cols 0 .. min(W_old, W_new) / 2`, clamped to `row.len`; blank lines and repeated `────` dividers are excluded as seed anchors and absorbed greedily around matched seeds):

| Condition on `ED 3` Redraw | Interpretation | Emitted Operation |
| --- | --- | --- |
| Pushed rows left-half match **`Primary[cur]`** | Resize or appended `--resume` restart | Stay on `Primary[cur]`. Emit 1D carry-EOL `SCROLLBACK_MUTATE`: `MOVE_FORWARD(N)`, `WRAP_TOGGLE(indent)`, cell XOR + `CLEAR_TO_EOL` (`old ^ 0`) for truncated `● Edited ...` tails, and paired `INSERT_CELLS`/`DELETE_CELLS` around `0`-XORed spans. |
| Pushed rows left-half match **`Primary[cur ^ 1]`** | Exiting `Ctrl-O` detailed dump or zooming back to cached layout | Emit `SWITCH_PRIMARY` (`1 B`, self-inverse `cur ^= 1`) + giant `MOVE_FORWARD(N)` across the matched prefix (`95.7%–100%` of cells) + delta for newly appended tail turns. Returning from a 20,000-line `Ctrl-O` view costs **~5 bytes**. |
| Rows pushed, match **neither** buffer | First `Ctrl-O` open into verbose view | Emit `SWITCH_PRIMARY` into `Primary[cur ^ 1]` (leaving `Primary[cur]` **100% intact**) and populate `Primary[cur ^ 1]` (cross-referencing gutter-stripped `.traj.zst` hashes / shared Zstd dict where present). |
| **Zero rows** pushed off row `0` | Bare `/usr/bin/clear` | Emit `SCROLL_FLOOR_XOR(old_floor ^ cur_head)` (`1` varint). Hides pre-clear rows live in `O(1)` and restores them in `O(1)` on rewind. |

### Fake Screen Clear (`ED 2`) & Dynamic Bottom Chatbox Isolation

- **`ED 2` (`CSI 2 J`):** Holds pre-clear `SPATIAL_ARENA` cells across `?2026h..l` (or up to 1–2 beats when unsynchronized) and emits only `old ^ new` (so `A -> clear -> A` emits `0 B`).
- **Dynamic Bottom Chatbox Floor:** Framed bottom chatboxes (`rule .. prompt .. rule .. footer`, minimum `5` rows, expanding dynamically as user input wraps) stay anchored inside `SPATIAL_ARENA` so typing and wrapping never graduate prompt rows into `Primary[cur]`. Full-viewport `CUU` repaints jumping to row `0` during an idle `?2026h` sync enter repaint tracking rather than locking `H_spatial = H_rec`.

---

## 4. Beat Frame Opcodes, `PNCH007` Sealed-Chunk Zstd & 2-Tier Seek Index

Each active beat `t` carries only non-zero domain mutations (`0 B` and `0` bitmap bits across idle silence):

| Opcode | Name | Payload | Semantics |
| --- | --- | --- | --- |
| `0x01` | `SCROLLBACK_APPEND` | `count: varint, [CarryEolRow]` | Append new active-cell rows pushed off row `0` (`0 ^ cell = cell`). |
| `0x02` | `SCROLLBACK_MUTATE` | `mut_ops` | Self-inverse 1D carry-EOL stream (`MOVE_FORWARD(N)`, `WRAP_TOGGLE`, `CELL_XOR`, `EOL_XOR`, `INSERT_ZERO_CELLS` / `DELETE_ZERO_CELLS` inverse tag pair `tag ^ 1`). |
| `0x03` | `SCROLL_FLOOR_XOR` | `delta: varint` | `visible_scroll_floor ^= delta` (self-inverse bare `clear` hide/restore). |
| `0x04` | `SWITCH_PRIMARY` | `flags: u8` | Self-inverse toggle between `Primary[0]` and `Primary[1]` (`cur ^= 1`). |
| `0x05` | `RUN_BOUNDARY` | `run_id: u64, kind: u8 [start\|exit], code: i32` | Marks an appended restart/relaunch on the continuous process timeline. |
| `0x10` | `SPATIAL_RESIZE` | `new_w: u16, new_h_spatial: u16, flags: u8 [alt\|pinned_bottom], snapshot` | Resize or mode-switch `R_spatial` (full keyframe barrier). |
| `0x11` | `SPATIAL_XOR` | `cell_xor_bytes` | Section 2.3 XOR over `(W_rec, H_spatial)`. |
| `0x12` | `CURSOR_XOR` | `delta: varint` | XOR of previous and current packed cursor (domain bit, flags, offset / `row << 16 \| col`). |
| `0x13` | `SUBBEAT` | `count: varint, [(subtick: u8 0..=63, delta)]` | Optional `2^-10 s` intra-beat deltas (bit 7 = contiguous progressive cell run; skipped at `>= 8×` and seeks). |
| `0x14` | `MOUSE` | `count: varint, [MouseEvent; 8 B]` | End-of-beat coalesced Corridor-Bézier pointer overlay events. |
| `0x15` | `SPATIAL_ROTATE` | `top, bot, k_zz, payload_len, xor_payload` | Exact reversible in-place row rotation + residual XOR. |

### `PNCH007` Chunk Storage & Compression

- **Layout:** `<id>.pinot/<ordinal>_<elapsed_ns_hex>` (continuous across appended restarts; `RUN_BOUNDARY` marks process lifetimes).
- **Rotation & Split:** Crosses a `3,840`-beat (`4`-minute) mark only once the open chunk reaches `>= 64 KiB` (`MIN_ROTATE_BYTES`); splits mid-window at `256 KiB` (or `288 KiB` in grace beats `3,360..3,840`).
- **Sealed-Chunk Zstd:** The single active open tail chunk streams raw (`Codec::Stored`) for crash-resilient incremental appends and zero-copy tailing. Once sealed/rotated, each chunk is compressed with Zstd (preserving frame-ordinal `PNBM` keyframe bitmaps and `PNIX` offsets), while live peers decode seamlessly.
- **2-Tier Keyframe Promotion:** Full keyframes promote strictly on initial/resize/alt barriers or when `2 * direct_rle > kf_rle` (`> 50%`); below `50%`, emit a Direct Differential Anchor (`!LIVE_STEP`) when `direct_rle < stream_since_last_diff` or on frame `0` of a rotated chunk (`index > 0`). Worst-case spatial seek: `1 K + 1 A + <= 8` beat ops.
- **Gap Repair:** `.ekey` / `.skey` sidecars bridge missing chunks on stopped recordings using exclusive directory locking.

---

## 5. Deterministic 1:1 Composition & Multi-Speed Playback (`1/128×..1024×`)

1. **1:1 No-Wrap Scrollback Composition:** Active rows `Primary[cur][visible_scroll_floor..]` render 1 row per captured physical row. If `W_play < row.len`, clip (with optional horizontal `x_pan`); if `W_play > row.len`, blank-pad trailing columns. Zero viewer soft-wrapping.
2. **Spatial Placement (`S_scroll >= 0`):** Hybrid `pinned_bottom == 0` attaches `R_spatial` at `Y_spatial = min(R_scroll_rows, H_play - H_spatial)` and slides it off-screen when scrolling up (`visible_spatial = max(0, H_spatial - S_scroll)`). Alternate screen locks both `(W_rec, H_rec)`.
3. **Speed Regimes:** `1/128×..1/2×` steps `SUBBEAT` (`0x13`); `1×..4×` steps beats sequentially with `120–240 Hz` interpolation; `8×..64×` coalesces offscreen and flushes per vsync; `128×..1024×` jumps via `PNIX` + `ActiveBeatBitmap` / `PNBM` bitmaps (skipping silence in `O(1)`).
4. **3D CRT / Lens Raycasting & Corridor-Bézier Pointer:** Pointer events inverse-project through bezel, pan/zoom lens, and CRT shader into `(col, row, subcell_q4)` packed into the `8 B` `UP_MOUSE` payload (`10 B` wire packet). Cubic Bézier knots drop only on discrete clicks/releases/wheels, idle pauses, or strict axis sign inversions (`+ <-> -`).

---

## 6. `PNSTRM01` Bidirectional Wire Protocol & Durable Spool

Full-duplex framing across Unix sockets (`0600`), raw SSH `--stdio`, and RFC 6455 WebSockets (`ws://`/`wss://`):
- **Handshake (9 B):** `"PNSTRM01"` + `caps: u8` (`ROLE_CONTROL=1`, `WANT_MOUSE_OVERLAY=2`, `WANT_SUBBEAT=4`, `WANT_TIMED_FRAMES=8`, `WANT_CATCHUP=16`).
- **Browser WebSocket Auth:** Server assigns role authoritatively during HTTP upgrade (`?key=` or `HttpOnly` session cookie + `Origin` check) and rejects spool tags (`0x06`, `0x47`, `0x48`).
- **Envelope:** `tag: u8 | len: varint | payload[len]` (`1 MiB` frame cap; `> 1 MiB` fragments via `DN_FRAG` `0x07`, up to `32 MiB` reassembly).

| Direction | Tag | Name | Summary |
| --- | --- | --- | --- |
| Down | `0x01` | `DN_WELCOME` | `rows, cols, term_modes: u16, h_spatial: u16, scroll_rows: u64, primary_idx: u8` |
| Down | `0x02` | `DN_FRAME` | Live Beat / Sub-Beat transition packet (`0x01..0x15`) |
| Down | `0x03` | `DN_DICT` | Append-only session glyph dictionary snapshot or newcomers |
| Down | `0x04` | `DN_HISTORY` | `Primary[cur]` 1D active-cell row slice response |
| Down | `0x05` | `DN_EVENT` | `bell`, `title`, `osc52`, `child_exit(code)`, `input_backpressure`, `export_ready`, `resize_owner` |
| Down | `0x06` | `DN_SPOOL_CHUNK` | `(offset: u64, kind: u8, data)` durable chunk (holder/hub only, never browser WS) |
| Down | `0x07` | `DN_FRAG` | `(orig_tag, transfer_id, total_len, offset, data)` fragmentation up to `32 MiB` |
| Down | `0x08` | `DN_TIMED_FRAME` | `(kind [Live=0, SeekPreview=1, LiveResync=2], abs_tick, snapshot_gen, dict, frame)` |
| Up (`CONTROL`) | `0x20..0x22` | `UP_TEXT/KEY/PASTE` | UTF-8/IME text, live-mode key encoding, sanitized bracketed paste |
| Up (`CONTROL`) | `0x30` | `UP_MOUSE` | Fixed `8 B` payload (`10 B` packet) `(kind, button, mods, subcell_q4, col, row)`; terminal-owned by default without `?1000h..1006h` |
| Ctrl | `0x40..0x46` | `RESIZE/FOCUS/SIGNAL/SEEK/HISTORY/LIVE/EXPORT` | Out-of-band control, TiVo seek, live snap, `.html`/`.mp4`/`.pinot` export |
| Ctrl | `0x47..0x48` | `CTRL_SPOOL_ACK` / `CTRL_TOMBSTONE_REAP` | Monotonic durable offset pruning and anti-orphan reap (holder/hub only) |

- **Non-Blocking `64 KiB` PTY `POLLOUT` Ring:** Input writes never block the event loop.
- **Zero-RTT Local VT Responder:** Answers `DSR`/`CPR`/`DA1`/`DA2`/`DECRQM` (`?2026;1$y`/`2$y`)/`OSC 10/11` directly from the holder.

---

## 7. Standalone `pinotcord`, `backmux-holder` & Retiring `.log` Duplication

- **Standalone `pinotcord` (~1 MB):** `libc`, `vte`, `unicode-width`, `zstd-safe` — zero Tokio, `axum`, `rustls`, or SQLite. Embedded zero-Tokio HTTP/1.1 + WS server (`--web`), `.html` WebGL player export, `ffmpeg` `.mp4` export, and searchable archives.
- **Embedded `backmux-holder`:** Plugs `BackmuxHolderHooks` into `th::pinot`: Vault `SecretMasker` before VT/record/spool/stream, idle-typing `pty_msg` queue via wake pipe fd, durable `SpoolDir`, and outbound `wss://` cord with reconnect replay.
- **Retiring Isolated-Frame `.log` Duplication:** Currently `src/term/output.c` compresses each `<= 16 KiB` PTY `read()` as an independent Zstd frame with zero sliding window across reads (causing `c1bbdd10c9d2.log` + `.output` to consume `43.5 MB` alongside `34.76 MiB` of uncompressed `PNCH006` chunks for `100.4 MB` of raw `agy` output). Under v3.0, `.pinot` (sealed Zstd `PNCH007` chunks) is the sole visual record, human-readable logs export cleanly from `.pinot`, and structured harness stdio/JSONL streams into the continuous-window `.traj.zst` sink.
- **Reference Baseline (Measured on `c1bbdd10c9d2`):**
  - Raw `agy` PTY output across 29 resizes + restarts: **`100.4 MB`**
  - Current uncompressed `PNCH006` `.pinot` (3 launch subdirs, `Codec::Stored`): **`34.76 MiB`** (`36,449,564 B`) -> compresses to **`9.92 MiB`** per-chunk Zstd-3 / **`6.06 MiB`** whole-stream Zstd-9 even *with* duplicate dumps
  - Current isolated-16 KiB-frame `.log` + `.output`: **`43.5 MB`** (`40 MB` `.log` + `3.5 MB` `.output`)
  - v3.0 projection (no duplicate resize/restart dumps, Dual-Primary `Ctrl-O`, sealed Zstd `PNCH007`): **`~1.5–2.0 MiB` raw / `~200–300 KiB` Zstd**

---

## 8. Harness-Intelligent Trajectory Interception (`Ctrl-O` -> `.traj.zst` Filtered Viewer)

Backmux pairs the dual-stream `.pinot` / `.traj.zst` architecture with per-harness capability records (all 47 harnesses; see [harness-intelligence-spec.md](harness-intelligence-spec.md)):

- **Intercept instead of flooding the PTY:** When the active pane's harness declares `tui_gestures.detail_toggle_key` (e.g. `Ctrl-O` / `0x0F` in `agy` and `claude`), Backmux intercepts that key in both the native TUI compositor and web player instead of letting the child blast megabytes of ANSI across `ED 2 + ED 3`. `Prefix + <key>` forwards the raw byte through to the PTY when explicitly desired.
- **Augmented filtered viewer over `.traj.zst`:** Intercepting opens Backmux's trajectory viewer straight onto the continuous-window Zstd full log (`.traj.zst`, tailed via `inotify`/`kqueue` from the harness's live sidecar JSONL/SQLite or tapped from structured stdio `stream-json` / `app-server`—falling back to `.pinot` clean-log extraction when no structured log exists).
- **FNV-32 dedup + facet filtering + cross-link:** Entries pass through Backmux's FNV-32 spinner-deduplicated, ANSI- and case-stripped search plus structured facet filters (`prompt`, `thinking`, `tool_call`, `tool_result`, `diff`, `error`, `subagent`, `usage`). Selecting an event jumps `.pinot` playback to that beat; `Esc` / `Ctrl-O` returns instantly to the untouched live terminal.

