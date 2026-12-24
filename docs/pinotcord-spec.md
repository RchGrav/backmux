# Pinot / `pinotcord` Unified Protocol Specification (v3.0 Draft)

**Baseline authority:** Rebased onto Rich's Dec 22, 2026 `~/brain/` specifications (`Backmux-Pinot-Unified-Specification.md`, `Backmux-terminal-protocol-design.md`, `Pinot Unified Protocol Specification and Design Addendum.md`, `blanking.md`) and the working `PINOT5.md` (`PNCH006`) implementation notes.
**Purpose:** Single repo-tracked contract unifying the Dec 22 two-buffer, single-pass cell, independent-cursor, and decay-then-pack baseline with additive v3.0 extensions (Dual-Primary `ED 3` 1D Carry-EOL scrollback, appended `RUN_BOUNDARY` restarts, and `.traj.zst` structured trajectory capture). *Where this document distinguishes **baseline** from **current `PNCH006` code** or **additive v3.0**, those labels are kept explicit.*

---

## 1. Architectural Intent & Six Foundational Invariants

Backmux is a reversible, bidirectional terminal transport with inherent recording and playback. One state machine communicates, retains, and reverses meaningful changes:

1. **Zero-cost silence:** Temporal marks and idle intervals emit `0` transmitted bytes, `0` disk writes, and `0` empty blocks (`57,600` idle beats = `1` hour occupy `0 B`).
2. **Persistent unchanged state:** Unchanged regions, logical lines, and terminal modes persist without periodic refresh or heartbeat frames.
3. **Clear Hold (suppress false destruction):** Transient full-screen clears (`CSI 2 J`, `CSI 0 J` at origin, `CSI 1 J` at last cell, `ESC c`) are held so a repaint diffs directly against the pre-clear state (`A ^ A = 0`). Back-to-back clears share one hold; a clear after visible drawing commits the completed picture first (preserving `3,000 / 3,000` continuous clear/redraw pictures). Bare clears with no redraw publish by `beat + 2`, EOF, resize, or alternate-screen barrier under the old geometry.
4. **Scrollback vs. spatial separation:** Reflowable/unwrapped or 1D carry-EOL scrollback history stays separate from fixed-geometry spatial UI cells so fixed chrome never pollutes history and blank padding never inflates scrollback.
5. **Pre-compression measurement discipline:** Measure encoded bits, CPU operations, and memory accesses **before** external compression. Live `<id>.pinot/` `PNCH006` chunks are intentionally written uncompressed through the OS page cache (`Codec::Stored`); Zstd is an export, archive, and durable trajectory (`.traj.zst`) codec — never a mask for wire redundancy.
6. **One holder, one truth:** One Rust holder owns the PTY, monotonic clock, VT parser, live terminal modes, and durable spool. Native viewers, browser players, search, and exporters consume one authoritative history.

**Two-buffer precedence:** The Dec 22 two-buffer model (`Full Frame` + `Direct Differential`) supersedes periodic 16-beat anchors, chained inter-beat deltas, and the older `1 K + 1 A + <= 8` replay budget.

---

## 2. Six Independent Clocks

Each cadence operates independently: a file boundary never forces a full frame, and glyph evaluation never forces a beat commit.

| Mechanism | Interval | Role |
| --- | --- | --- |
| Sub-beat | `1/1,024 s` (`976.5625 µs`) | Intra-beat order and slow-motion scrubbing |
| Beat | `1/16 s` (`62.5 ms`) | Temporal mark and change publication |
| Glyph sample | `8 beats` (`0.5 s`, `2 Hz`) | Credit at most `+1` use per glyph per window |
| Glyph packing | `960 beats` (`60 s`) | Rank, select, decay on original indices, pack |
| Recording window | `3,840 beats` (`240 s`) | Align recording files to four-minute marks |
| Full frame | Content-dependent / barrier | Establish baseline when diff/stream exceeds `50%` |

- Pack a 64-bit tick as `(beat << 6) | (sub & 63)`.
- Compute elapsed ticks from the run origin with widened integer arithmetic: `floor(elapsed_ns * 1024 / 1_000_000_000)`. Never accumulate rounded tick durations; preserve fractional progress across updates, pauses, reversals, and speed changes.
- In `PNCH006`, bit 7 (`SUBBEAT_RUN_FLAG = 0x80`) of `SubBeatEntry.subtick` packs progressive single-run cell overstrikes (`a -> ab -> abc`) so reverse sub-tick peeling stays atomic across wide-char lead+trail pairs.

---

## 3. Streams & Viewport Geometry

| Stream | Storage / Wire | Content |
| --- | --- | --- |
| 1. Scrollback / Logical | `PNLG` + `PNUN` (current) / `Primary[0..=1]` 1D Carry-EOL (v3.0) | Displaced console rows, OSC 8 links, styles; rendered 1:1 without viewer soft-wrapping for width-summarizing hybrid apps |
| 2. Spatial Grid | Spatial chunk records | Fixed grid at recorded width `W_rec` and active `H_spatial` (`0 B` when `H_spatial == 0`) |
| 3. Keyboard & Control | `UP_TEXT` `0x20`, `UP_KEY` `0x21`, `UP_PASTE` `0x22`, `CTRL_*` | Live viewer intent translated once against active PTY modes; never duplicated in history |
| 4. Mouse & Pointer | `UP_MOUSE` `0x30`, `BeatOp::Mouse` `0x14` | Live PTY reports (`?1000h/?1002h/?1003h`; `?1006h` is encoding only) + recorded Corridor-Bézier overlay |
| 5. Durable Trajectory *(v3.0 additive)* | `.traj.zst` | Continuous-window append-only Zstd sink of structured harness stdio/JSONL events (immutable facts; never reversed or XORed) |

Playback viewport height available above the spatial area is `max(0, H_play - H_spatial)`.

- **Pure Console:** `H_spatial == 0` (`0 B` spatial). Terminal/player owns scrollback, selection, links, and wheel.
- **Inline Hybrid (`pinned_bottom = 0`):** Top-down primary screen with relative upward movement (`CUU`, `CPL`, `RI`). Spatial reach is measured upward from the active end; compare displaced rows immediately above the widget via 64-bit FNV-1a + cell equality, stopping once **three matching lines** establish the seam. Framed bottom chatboxes (`rule .. prompt .. rule .. footer`, minimum **`5` rows**, growing dynamically as input wraps) stay inside the spatial area so prompt edits never leak into scrollback. Full-viewport `CUU` repaints jumping to row `0` during an idle `?2026h` sync do not lock `H_spatial = H_rec`.
- **Pinned Hybrid (`pinned_bottom = 1`):** Explicit `DECSTBM` (`CSI 1 ; H r`, `H < H_rec`) pins `H_rec - H` rows at the bottom.
- **Alternate Screen:** `?47h`, `?1047h`, `?1049h` set `H_spatial = H_rec` at row `0` and freeze scrollback history. `inherited_rows` scopes app history away from the parent launching shell.

---

## 4. Two-Buffer Frames, `PNCH006` Chunk Storage & Gap Recovery

### 4.1 Strict `50%` Two-Buffer Promotion Cascade

Every beat uses two buffers: the active **Full Frame** (complete state, resting cursor, metadata) and its **Direct Differential** (measured directly against that full frame). Track `stream_bytes` (accumulated stream since last full frame), `sub-beat extent`, and `diff_bytes` (direct differential size):

1. When `stream_bytes > diff_bytes`, prefer the direct differential.
2. Promote to a new **Full Frame** strictly when `2 * stream_bytes > full_bytes || 2 * diff_bytes > full_bytes` (exact equality `== 50%` does **not** promote).
3. Resolve pending Clear Hold under the old geometry before resize or alternate-screen barriers, then emit a full frame under the new geometry/screen buffer. Preserve `initial_rows` and `initial_cols` separately from final dimensions.

### 4.2 Chunk Layout, Naming & Split Rule (`PNCH006` Header)

Files are named `<ordinal>_<elapsed_ns_hex>` (dense ordinal starting at `0`, monotonic elapsed ns of first changed beat from session origin). Quiet windows coalesce: crossing a `3,840`-beat (`4`-minute) mark rotates only once the open file reaches `>= 64 KiB` (`MIN_ROTATE_BYTES`). Mid-window splits happen **after** an indivisible beat completes:
- Beats `0..=3,359`: split at **`256 KiB`**.
- Beats `3,360..=3,839`: **`+32 KiB` grace** — split only above **`288 KiB`** to land cleanly on the 4-minute boundary.

| Offset | Bytes | Field |
| ---: | ---: | --- |
| `0` | `7` | Magic `"PNCH006"` |
| `7` | `1` | Flags (`0x01 = FLAG_KF_NEWCOMERS` newcomer list follows header) |
| `8` | `2` | Initial rows (`u16 LE`) |
| `10` | `2` | Initial columns (`u16 LE`) |
| `12` | `2` | Inherited rows (`u16 LE`) |
| `14` | `2` | Reserved |
| `16` | `8` | Session start timestamp (`u64 LE` ns) |
| `24` | `8` | First change relative to session start (`u64 LE` ns) |
| `32` | `8` | Window number (`u64 LE`) |
| `40` | `4` | File ordinal (`u32 LE`) |
| `44` | `4` | `base` file ordinal containing opening full frame (`u32 LE`) |

Each varint-length-prefixed record carries `(beat_offset, pn_un_add, link_adds, beat_record)`. A `0` varint introduces the EOF bitmap, ending with `u16 LE` bitmap length + `"PNBM"`. Bit `k` marks whether **recorded frame ordinal `k`** is a full keyframe (`0` bits across multi-hour idle gaps).

**Appended restarts *(v3.0 additive)*:** Relaunches/resumes of a process record append to one continuous recording timeline marked by `RUN_BOUNDARY(run_id, start|exit, code)` rather than creating isolated `<start_ns_hex>/` subdirectories from empty state, letting startup transcript re-dumps diff directly against existing `Primary[cur]`.

### 4.3 Missing-File Recovery (`.ekey` / `.skey`) & Tail Trimming

A file boundary never forces a full frame. When a file (e.g., file `12`) is missing:
- **Earlier side:** Play forward from an available full frame through the last intact beat before the gap; write **`11_*.ekey`** named for the **immediately preceding surviving file**, holding its reconstructed ending state.
- **Later side:** Step backward from the next surviving full frame using intact reversible transitions to the start of the resuming file; write **`13_*.skey`** named for the **immediately following surviving file**, holding its reconstructed starting state.

Neither sidecar replaces file `12` or rewrites either neighbor; restoring file `12` lets playback cross seamlessly again. Missing spans bridge identically to silent idle intervals. For interrupted tails before `"PNBM"` is written, `pinotcord repair DIR` takes an exclusive directory lock and trims back to the last complete record.

---

## 5. Cell vs. Planar Delta Encoding & Independent Resting Cursor

### 5.1 1-Bit Adaptive Per-Payload Encoding (`Cell-XOR | 6-Layer Byte-Plane XOR`)

Rather than discarding planar streams, v3.0 packs **1 mode bit into the low bit of every spatial payload's existing length varint** (`len_and_mode = varint((payload.len() << 1) | mode)` — zero extra bytes for `< 64 B` and `< 8,192 B` payloads; independent per keyframe, differential, step, rotation residual, or sub-beat):

- **`mode = 0` — Single-Pass Cell-XOR (`crates/libth/src/pinot/rle.rs`):** wins sparse coupled text edits and 1D Carry-EOL scrollback (`-82.3 KB` across the 3 sparse agent traces: `agy_build_demoscene`, `claude_build_player`, `codex_build_pong`).
- **`mode = 1` — 6-Layer Lazy Byte-Plane XOR (`be02f26`):** `changed_planes_mask: varint` across `6 * MAX_PLANES = 24` bit-sliced byte planes (`L_GLYPH, L_FG, L_BG, L_ATTR, L_UL_COLOR, L_LINK`), each encoded with `0x00..=0x7E JUMP_SHORT` (`op + 1` zeros), `0x7F + V(z - 128) JUMP_LONG`, `0x80..=0xDF LIT_RUN` (`1..=96 B`), `0xE0..=0xFE REP_SHORT` (`3..=33`), `0xFF + V(r - 34) + byte REP_LONG`, and implicit trailing zero skip. Wins TrueColor/FX and orthogonal color-only sweeps (`L_GLYPH` emits `0 B`; `-334.3 KB` on `run_demoscene_80x23` and `-3.9 KB` on `run_pong_80x23`).

Both modes operate on the identical 6-property `Screen` state and are 100% self-inverse XOR. Taking the better mode per payload yields **`~732.5 KB`** pre-Zstd on the 5-trace `PNRAW001` corpus (`-338.3 KB` / `~2.7M bits` vs. pure Cell; `-82.3 KB` / `~658k bits` vs. pure Planar).

- **Colors:** `0` = terminal default; `1..=255` = indexed xterm `0..=254` (`255` `#eeeeee` folds to `254` `#e4e4e4`, with sparse exceptions where index `255` or mutable-palette distinctions matter); TrueColor = `256 + ((r << 16) | (g << 8) | b)` (retaining high bit so `#FFFF01` = `0x01000001`).
- **Attributes:** bits `0..7` = bold, dim, italic, underline, blink, reverse, hidden, strike; bits `8..10` = underline style; bits `11..12` = wide lead/trail.

### 5.2 Independent Recoverable Resting Cursor (`2–4` Packed Bytes — Never `CURSOR_XOR`)

Every changed beat and differential independently carries its zero-based resting spatial cursor separate from the damage position (`CURSOR_XOR` is explicitly rejected for spatial coordinates because it cannot recover independently):

| Spatial Dimensions | Row Bits | Col Bits | Packed Size |
| --- | ---: | ---: | ---: |
| Up to `128 × 512` | `7` | `9` | `2 bytes` |
| Up to `2,048 × 8,192` | `11` | `13` | `3 bytes` |
| Larger `u16 × u16` | `16` | `16` | `4 bytes` |

Visibility (`flags = 0` when hidden), shape, domain (logical vs. spatial), and `pending_wrap` sit in an out-of-band flags byte outside the coordinate bits. (In logical mode, byte-zero bit `5` distinguishes an open-line `\r` from an unwritten line after a hard break.)

### 5.3 Cell Instruction Table (`0x00..=0xFF`)

Use one branch-predictable `if op < 0x80` ASCII fast path and a 128-entry dispatch table above `0x80`:

| Range | Action |
| --- | --- |
| `0x00..=0x7F` | Literal 7-bit ASCII glyph XOR in active style; advance damage position by `1` |
| `0x80..=0xBF` | Skip unchanged cells: `(op & 0x3F) + 1` (`1..=64`) |
| `0xC0..=0xDF` | Repeat prior cell / blank XOR: `(op & 0x1F) + 1` (`1..=32`) |
| `0xE0..=0xEF` | Select one of `16` LRU style/color combinations |
| `0xF0` | UTF-8 (`1–4 B`) or varint glyph XOR (`id_xor - 128`; first `128` custom glyphs on blank = `1 B`) |
| `0xF1` | Extended skip (`u16` count, `3 B` total) |
| `0xF2` | Absolute damage position `(row: u16, col: u16)` |
| `0xF3` | Style mask (5 low bits: `fg, bg, attr, ul_color, link`; 3 high bits: packed RGB flags) + varints |
| `0xF4` | Cyclic row rotation `P` + residual `D = P(before) ^ after` (`forward = P(before) ^ D`, `reverse = P^-1(after ^ D)`) |
| `0xF5` | Inline bit-packed UTF-8 glyph definition (`0xC2..=0xF4` single codepoint = zero length overhead) |
| `0xF6` *(v3.0)* | `WRAP_TOGGLE(indent: u8)`: self-inverse `' '` <-> `\r\n` + indent carrying active SGR color |
| `0xF7` *(v3.0)* | `EOL_XOR`: active-row terminator / `CLEAR_TO_EOL` (`old ^ 0` shrinks trailing cells cleanly) |
| `0xF8` *(v3.0)* | `CLEAR_COLOR`: explicit `SGR 0` reset toggle without full `0xF3` mask |
| `0xFF` | End of frame / beat sync |

---

## 6. One-Byte 256-Entry Glyph Management (`Rank -> Select -> Decay -> Pack`)

Rich's Dec 22 sequence governs the 256-entry non-ASCII/custom glyph table with **one scoring byte per glyph**:
- **Bit `7`:** binary usage flag during the current `8`-beat (`0.5 s`) window (`1` use == `10,000` uses = `+1` credit).
- **Bits `0..6`:** saturating score capped at `127` (`120` evaluations per minute). New entries append sequentially in `128..=255`.

At each `960`-beat (`1`-minute) boundary, include the final 8-beat sample, then execute strictly in order:
1. **Rank** by full earned score, highest first (lower original index breaks ties).
2. **Select** the top `128`, preserving rank order.
3. **Decay** selected carryover scores using each glyph's **original index** from the minute just ended: `0..=63 => score >> 1`, `64..=127 => score >> 2`, `128..=255 => 0`.
4. **Pack** into slots `0..=127` in the order from step 1 (no second ranking). Slots `128..=255` reopen for sequential additions.

| Original index | Earned score | Packed slot | Carried score |
| ---: | ---: | ---: | ---: |
| `128` | `120` | `0` | `0` |
| `64` | `100` | `1` | `25` |
| `0` | `80` | `2` | `40` |

A saturated glyph (`127`) with no further use decays to `0` in `7` cycles (senior tier) or `4` cycles (secondary tier). Per-keyframe dictionary generations (`0xF5`, `FLAG_KF_NEWCOMERS`, `REPACK_GLYPHS`) serialize permutations and additions so historical seeks and `Primary[0..=1]` never decode against a mismatched generation.

---

## 7. Stateless `ED 3` Dual-Primary 1D Carry-EOL Scrollback *(v3.0 Additive)* & VT Rules

- **1:1 No-Wrap Scrollback:** Hybrid/summarizing apps (`agy`, `claude`, etc.) display captured scrollback rows 1:1 (clip/pan if narrower, blank-pad if wider) without viewer soft-rewrapping, preserving width-summarized tool lines (`● Edited 3 files (...)`), dividers, and tables. A 1-bit `wrapped_from_prev` flag supports copy line-joining and wrap-toggle matching.
- **Stateless `ED 3` (`CSI 3 J`) Dual-Primary Dispatch:** Hold `Primary[0]` and `Primary[1]` intact; hash rows pushed off row `0` by their distinctive left half (`cols 0 .. min(W_old, W_new) / 2`, skipping blank lines and repeated `────` dividers):
  - Matches **`Primary[cur]`** (resize or appended `--resume`): emit 1D carry-EOL `SCROLLBACK_MUTATE` using `MOVE_FORWARD(N)`, `0xF6 WRAP_TOGGLE(indent)`, and `0xF7 CLEAR_TO_EOL` (`old ^ 0`). Measured on `c1bbdd10c9d2.log` (`252 <-> 43` cols): **`19,693 / 20,000` (`98.5%`) cells** matched as false damage (`42.5`-cell average skip on a `43`-col terminal).
  - Matches **`Primary[cur ^ 1]`** (exiting `Ctrl-O` or zooming back): emit `SWITCH_PRIMARY` (`1 B`, `cur ^= 1`) + giant skip (`95.7%–100%` matched across `1.46M–1.67M` cells; ~5 B round-trip).
  - Matches **neither** (first `Ctrl-O` verbose view): `SWITCH_PRIMARY` into `Primary[cur ^ 1]`, leaving `Primary[cur]` intact.
  - **`0` rows pushed** (bare `/usr/bin/clear`): `SCROLL_FLOOR_XOR(old_floor ^ cur_head)` (`1` varint; `O(1)` hide/restore).
- **VT invariants:** Mode `?2026h..l` supersedes Clear Hold and stays latched across `SIGWINCH` / `backmux_screen_resize` bursts (released only by `?2026l`, `ESC c`, or EOF). Plain spaces without `UNDERLINE | REVERSE | STRIKE | link` normalize to blank with `pen.bg`. Bulk vs. 1-byte reads produce byte-identical output. Resize guard rejects `0`, `> 1,024` on either axis, or `> 262,144` cells.

---

## 8. Bidirectional Playback, 37-Position Jog & 10-Stop `IdleSkip`

- **Jog:** Exactly `37` positions; position `19` pauses; `18` speeds per side with integer shifts `-7..=+10` (`1/128×..=1,024×`), retaining fractional progress across updates/reversals:
  - `1/128×..=1/2×` (`SlowSubBeat`): reconstruct target beat and step `1/1,024 s` sub-deltas.
  - `1×..=4×` (`SequentialBeat`): sequential stepping with sub-beat interpolation.
  - `8×..=64×` (`CoalescedDelta`): coalesce offscreen and flush once per display refresh.
  - `128×..=1,024×` (`BitmapJump`): direct jump via full-frame bitmap + dependency ordinal; skip idle gaps in `O(1)`.
- **3-Step Direct Seek:** (1) Load nearest full frame via EOF `PNBM` + `base` ordinal (or `.skey`/`.ekey`), (2) apply its direct differential with independent resting cursor, (3) step reversible transitions backward in strict reverse order to target sub-beat. For `N` unresolved writes over `[L, R)`, count exposed at `t` is `floor((2N(t - L) + (R - L)) / (2(R - L)))`.
- **10-Stop `IdleSkip`:** `1/16, 1/8, 1/4, 1/2, 1, 2, 4, 8, 15 s, Off`. Skip an entire idle gap strictly when `gap > threshold` (`gap == 2 s` at `2 s` plays normally; `gap > 2 s` skips immediately without waiting). Original timestamps and seek positions are preserved.

---

## 9. `PNSTRM01` Wire Protocol, Benchmarks & Harness-Intelligent `Ctrl-O`

- **Wire (`PNSTRM01`):** 9-byte handshake `"PNSTRM01" | caps: u8`; `tag: u8 | len: varint | payload` (`1 MiB` frame limit; fragment larger objects): `0x01 DN_WELCOME`, `0x02..0x04 DN_FRAME/DICT/HISTORY`, `0x05 DN_EVENT`, `0x06 DN_SPOOL_CHUNK`, `0x20..0x22 UP_TEXT/KEY/PASTE`, `0x30 UP_MOUSE` (`8 B`: `kind, button, mods, subcell_q4, col: u16, row: u16`), `0x40..0x48 CTRL_{RESIZE,FOCUS,SIGNAL,SEEK,HISTORY,LIVE,EXPORT,SPOOL_ACK,TOMBSTONE_REAP}`.
- **Holder I/O & `SpoolDir`:** `64 KiB` non-blocking `POLLOUT` PTY ring preserving unsent bracketed-paste closing `ESC[201~`; local 0-RTT replies to `DSR`/`CPR`/`DA1`/`DA2`/`DECRQM`/`OSC 10/11` unless `--passthrough`. Atomic `0600` spool files (`meta.bin`, `ack.offset`, `c_<offset:016x>_<kind>.bin`), monotonic contiguous durable ACK (never prune across holes), discard unsealed provisional tail on reconnect.
- **Measured Pre-Compression & Archival Baselines:**
  - `pinot_rainbow` (`200×50`, 52 chars / 52 min): `82,735 B` keyframe + `260 B` live steps = `84,371 B` across `2` files (`53` verified reverse seeks).
  - `pinot_cost` (5 real traces, `9,480,667 B` raw VT): **`1,070,834 B`** stored pre-compression (`101` full KFs, `231.18 ms` encode, `0` errors across `2,252` beats).
  - `c1bbdd10c9d2` (`100.4 MB` raw `agy` VT across 29 resizes + 3 launch subdirs): current uncompressed `PNCH006` `.pinot` = **`34.76 MiB`** (`Codec::Stored`; Zstd-9 = `6.06 MiB` as-is); adjacent `src/term/output.c` `.log` + `.output` = **`43.5 MB`** due to isolated `<= 16 KiB` Zstd frames with no shared window. v3.0 (eliminating duplicate resize/restart dumps + `LogicalReflow` splices + sealed Zstd `PNCH007` + retiring isolated `.log` frames) targets `~1.5–2.0 MiB` raw / `~200–300 KiB` Zstd.
- **Harness-Intelligent `Ctrl-O` -> `.traj.zst` Viewer *(v3.0 additive)*:** When the pane's harness declares `tui_gestures.detail_toggle_key` (e.g., `Ctrl-O` / `0x0F`), Backmux intercepts it in both native TUI and web player to open its FNV-32 spinner-deduplicated, ANSI/case-stripped searchable & facet-filtered viewer straight over `.traj.zst` (falling back to `.pinot` text extraction), avoiding `ED 2 + ED 3` PTY floods. `Prefix + <key>` forwards the raw byte when desired. See [harness-intelligence-spec.md](harness-intelligence-spec.md).

### Remaining Wire-Level Finalizations (From Dec 22 Addendum)

1. Exact cross-endpoint serialization of `960`-beat glyph permutations/additions alongside `Primary[0..=1]` generation IDs.
2. Unifying the C/Rust holder boundary so one Rust process owns the PTY, `PinotVt`, and `PNSTRM01` across local mux, remote shim, and web cord.
3. Retiring `src/term/output.c`'s isolated-16 KiB-frame `.log` duplication in favor of `.pinot` + continuous-window `.traj.zst`.
4. Tuning and verifying the 1-bit adaptive selector (`mode = 0` Cell-XOR vs. `mode = 1` 6-Layer Byte-Plane XOR, §5.1) in `pinot_cost` (comparing `O(1)` heuristic selection vs. dual-trial crossover and checking coupled-skip planar as a secondary optimization).
