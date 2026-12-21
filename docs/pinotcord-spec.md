# Pinot / `pinotcord` Technical Specification

**Status:** Authoritative design specification (pre-implementation cutover)  
**Format family:** `PINOT001` / `PNK1` (block) / `PNSTRM01` (live wire)  
**Scope:** Standalone `pinotcord` recorder/player/web-cord binary and embedded Backmux console recording engine (superseding `THREC006` forward-only move-bytecode VM, `src/console/broker.c`, `src/shim/*`, and `third_party/libvterm`).

---

## 1. System Overview & Core Invariants

**Pinot** (**P**ty **In** **O**u**t**) is a binary terminal recording format, deterministic bidirectional playback engine, and live transport protocol. **`pinotcord`** is the pure-Rust PTY holder and standalone tool built on Pinot—it plugs onto or cuts off the PTY cord, records silently, streams live over Unix sockets / SSH stdio / optional WebSockets, and exports self-contained HTML, MP4, or searchable standalone executables.

### Core Design Invariants

1. **Power-of-2 Temporal Clocking:** All base timing units, sub-beat subdivisions, and speed multipliers align to binary powers of two (`2^n`), eliminating cumulative floating-point drift across extended forward or backward scrubbing.
2. **Stateless Symmetric Planar Spatial XOR:** Beat transitions are bitwise XORs over flat byte planes:
   - Forward: `B_t = Shift(B_{t-1}, K) ^ Delta_t`
   - Backward: `B_{t-1} = Unshift(B_t ^ Delta_t, -K, evicted_rows)`
   Because XOR is its own inverse, the exact same beat delta steps **both forward and backward directly on raw stream bytes** with **zero `Vec<Note>` heap undo stack** and no forward pre-pass.
3. **Zero-Cost Idle & Blink Suppression:** When a PTY is silent, `pinotcord` blocks in `poll`/`epoll`/`kqueue` with `timeout = -1` (zero timers, zero polling, zero heartbeat bytes). Beats with no net cell mutations, scroll shifts, or pointer events emit **zero payload bytes**.
4. **Decoupled Viewport & Scrollback Stream:** Scrolling shifts the reference grid `B_prev` *before* spatial XOR and appends evicted rows to a separate indexed Scrollback / Evicted-Row Stream, preventing full-screen delta amplification and enabling `O(1)` scrollback synchronization on seek.
5. **Single Universal Wire Format:** `PNSTRM01` carries live screen state, sub-beat interactive typing, mouse/key/paste/resize backchannel, and out-of-band control over Unix domain sockets, SSH stdio, and WebSockets—with no transcoding and no duplicate shim protocols.

---

## 2. Temporal Model & Fixed-Point Clock

- **Base Beat Rate:** `16 Hz` (`2^4` beats/sec), fixed duration **`62.5 ms`** (`2^-4 s` = `62,500,000 ns`).
- **Sub-Beat Resolution:** Each beat subdivides into **`64` ticks** (`2^6` ticks/beat). Each sub-beat tick equals **`2^-10 s`** (`0.9765625 ms`, `1,024 Hz`).
- **Fixed-Point Position:** Playback tracks position as a 64-bit unsigned integer tick counter:
  ```text
  pos = (beat_index << 6) | sub_beat_tick   // sub_beat_tick in 0..=63
  ```
- **Exact Binary Speed Range (`2^-7` to `2^10`):** Multipliers from **`1/128×`** (`8 ticks/s` = `125 ms/tick`) to **`1024×`** (`16,384 beats/s`) execute as exact integer bit-shifts without rounding drift.
- **Event-Driven Beat Commit:** Idle `pinotcord` waits indefinitely (`timeout = -1`). Only upon receiving PTY output does it arm a single one-shot `62.5 ms` beat-commit timer (while forwarding sub-beat mutations immediately to any attached live cord).

---

## 3. Lazy Bit-Sliced Cell Layers, Color Escalation & Glyph Table

Each `Frame` holds **two screens** (`0` = primary, `1` = alternate), and each screen holds **6 independent cell layers**:

| Index | Layer | Contents | Typical Footprint |
| --- | --- | --- | --- |
| `0` | `L_GLYPH` | Unified glyph ID (`0` blank, `1..=95` ASCII, `96..` table) | `1 B/cell` (`2 B` only if `> 255` active glyphs) |
| `1` | `L_FG` | Foreground color (`0` default, `1..=255` indexed, `>= 256` RGB) | `1 B/cell` (`0 B` if all default) |
| `2` | `L_BG` | Background color (`0` default, `1..=255` indexed, `>= 256` RGB) | `0–1 B/cell` |
| `3` | `L_ATTR` | Attribute flags + underline style + wide-cell width bit | `0–1 B/cell` (`2 B` only for wide/special flags) |
| `4` | `L_UL_COLOR` | Underline color (`0` default, `1..=255` indexed, `>= 256` RGB) | `0 B` unless colored underline used |
| `5` | `L_LINK` | OSC 8 hyperlink ID (`0` none) | `0 B` unless links used |

Each layer is stored in RAM as **lazy little-endian 8-bit byte planes** (`Vec<Vec<u8>>`). An unused layer allocates **0 bytes**. Plane `p` (`p = 0, 1, 2, ...`) is allocated on the first write whose value requires more than `8 * p` bits, and trailing all-zero upper planes (`p >= 1`) are deallocated on Full Keyframes whenever glyph compaction or scrolled-off TrueColor cells bring all live values back within `<= 255` (`1 B/cell`).

### 3.1 Color Encoding (`<= 255` 1-Byte Palette + Lazy 24-Bit TrueColor)

Eliminating the old 9-bit `1..=256` cliff keeps standard indexed terminals strictly inside **1 byte plane (`1 B/cell`)**:

- **`0`**: Terminal default foreground / background / underline color.
- **`1..=255`**: Indexed xterm palette (`0..=254` map to `1..=255`). Palette index **`255` (`#eeeeee`)** folds to **`254` (`#e4e4e4`)** (Δ10 luminance vs Δ17 to `#ffffff`).
- **Exact-RGB Folding:** Incoming 24-bit RGB escapes matching an indexed palette entry (within the `1..=255` table) fold to that 1-byte index so themes using standard ANSI colors stay `1 B/cell`.
- **Lazy 24-Bit TrueColor (`>= 256`):** Any off-palette RGB color encodes as:
  ```text
  value = 256 + ((r << 16) | (g << 8) | b)
  ```
  Extra byte planes allocate automatically and lazily only when a genuine off-palette 24-bit color appears on screen—**zero header mode switches**.

### 3.2 Unified Glyph Layer: Seniority, Aged-Frequency Eviction & `< 128` Downward Shifting

There is **one** character/grapheme layer (`L_GLYPH`), allocated contiguously starting at `96`. Blank cells (erased, never written, unstyled `' '`, and trailing halves of double-width glyphs) normalize to `0`.

| ID Range | Partition | Policy |
| --- | --- | --- |
| `0` | Blank / empty cell | Fixed across all recordings |
| `1..=95` | Printable ASCII `0x20..=0x7e` | Fixed across all recordings (`ch - 0x1f`) |
| `96..=127` | **Prime 7-Bit Senior Slots** (`32` slots, `< 128`, MSB `0`) | First landing zone for non-ASCII glyphs (`0x60..=0x7f`). Fits in 1 byte plane *and* 1-byte LEB128 varint (`0..=127`); any XOR between `< 128` cells (ASCII ↔ box-drawing/prompt icons) also stays `< 128` |
| `128..=255` | **Upper-Byte Slots** (`128` slots, MSB `1`, `1 B/cell` Plane 0) | Crossing `128` (`next_id >= 128`) flags high-half byte pressure while keeping `L_GLYPH` in a single `u8` plane (`160` total non-ASCII glyphs before Plane 1 is needed) |
| `>= 256` | **Evictable `Plane 1+` Overflow** | Allocated only when `> 160` distinct non-ASCII UTF-8 grapheme clusters (`<= 4096 B` incl. combining marks) are live within one keyframe epoch; reclaimed back to 1 byte plane as soon as Full-Keyframe eviction shifts `max_id <= 255` |

**Per-Glyph Seniority & Aged-Frequency State (`id >= 96`):**
- `freq: u16` — saturating hit counter incremented on cell writes and active screen presence (`screens[0..2]`), aged via `freq >>= 1` on each Full Keyframe `K` so recurring borders, Braille, and prompt symbols stay hot while early boot/splash glyphs decay to `0` instead of squatting permanently.
- `seniority: u16` — consecutive Full Keyframe epochs survived (stabilizes low-ID ordering among equally hot glyphs).

**Full-Keyframe Eviction & `< 128` Downward Shift (`K` epoch boundary):**
- Within an epoch `[K_i, K_{i+1})`, assigned IDs stay immutable so stateless XOR diffs (`B_t ^ B_{t-1}`, `B_{K_i} ^ B_A`) and intra-epoch backward `Unshift` remain bit-exact; newly encountered glyphs append at `next_id++` starting at `96`.
- On every **Full Keyframe `K`** (and aggressively whenever `next_id >= 128` enters the upper half of the byte):
  1. **Age & Evict Unused Glyphs:** Apply `freq >>= 1`. Evict every glyph absent from `screens[0..2]` whose aged `freq == 0`; when `next_id >= 128`, evict all off-screen glyphs except hot senior glyphs (`aged_freq >= HOT_MIN`) that fit within spare `< 128` capacity (`96..=127`).
  2. **Rank by Frequency & Shift Downward toward `96`:** Sort surviving glyphs contiguously from `96` upward by descending `(aged_freq + live_screen_count)`, breaking ties by `seniority` (existing lower ID wins), and remap `screens[0..2]` prior to encoding `Zero-RLE(B_K)`. Vacated `< 128` slots immediately pull hot `>= 128` glyphs down into `96..=127` (7-bit clean) and pull `>= 256` glyphs back into `<= 255` (reclaiming Plane 1).
  3. **Epoch-Scoped Self-Contained Dictionary:** Each Full Keyframe `K` carries its compacted `[96 .. 96 + count)` UTF-8 table (intra-epoch additions append at `96 + count ..`), and `PRIMARY_HISTORY` scrollback slices tag their originating `keyframe_epoch` so historical scrollback decodes against the exact glyph map active at eviction while random seeks to any block remain `O(1)` self-contained.

---

## 4. Dual-Buffer Capture, Scroll-Shift Decoupling & Planar Zero-RLE

### 4.1 Dual-Buffer Fake-Destruction & Blink Suppression

During each `62.5 ms` beat window, the recorder keeps:
1. **`B_prev` (Committed Buffer):** Exact terminal grid state at the end of Beat `T - 1`.
2. **`B_curr` (Candidate Buffer):** Live terminal grid state mutated by PTY output during Beat `T`.

- **No Per-Escape Damage Hooks:** `pinotcord` **never** records intermediate `EL`/`ED` erase callbacks before subsequent `write` bytes in the same burst (eliminating the old `SPEC.md` *"Keep the intermediate B in A → B → A"* rule that turned `\r\x1b[K` + a 200-column rewrite into 400 recorded operations).
- **Drain-Before-Diff (Beat & Sub-Beat / Live):** The VT parser drains all ready PTY `read()` bytes into `B_curr` first (holding across `CSI ? 2026 h ... l`, and coalescing any bare `EL`/`ED` erase landing on a `read()` boundary when rewrite bytes arrive within the sub-tick window) before comparing against `B_prev` (or `B_sub_prev` for sub-beat and live `PNSTRM01` ticks). Every fake-destroyed/rewritten cell (`A → 0 → A` or `A → A`) XORs to `0x00` and is skipped by a single forward cursor jump without touching memory.
- **Cursor Blink Filtering:** `DECTCEM` (`CSI ? 25 h/l`) visibility toggles and reverse-video inversions occurring solely at the cursor coordinate without character/color changes are suppressed. Cursor `(row, col)` records as lightweight beat metadata only on movement.
- **Idle Beat Elision:** If `B_curr == B_prev`, no rows scrolled, and no pointer events arrived, the beat is **Idle** (bit `0` in `ActiveBeatBitmap`, **0 bytes** emitted).

### 4.2 Recording Modes & Scroll-Shift Decoupling

| Mode | Condition | Spatial XOR Grid | Evicted-Row Stream |
| --- | --- | --- | --- |
| **Fixed-Frame** | Alternate screen active (`DECSET 1049/47/1047`), or primary-screen full-grid mouse TUI with `footer_rows == 0` and zero top-scroll history | Full `rows × cols` viewport XORed vs `B_prev` | Primary scrollback disabled; interior/reverse `DECSTBM` evictions tagged `REGION_EVICT` for bit-exact backward `Unshift` |
| **Scrollback-Split** | Primary screen active, `footer_rows == 0` (shell, build logs, `tail -f`) | Full viewport (`H = rows`) shifted by `K` before XOR | Upward evictions from `top == 0` append to `PRIMARY_HISTORY` with soft-wrap continuation bitmasks (`wrap_mask`) |
| **Hybrid-Composer** | Primary screen active, `footer_rows = N >= 1` (Antigravity `agy`, Gemini CLI, Claude Code, Codex, OpenCode, Ink / Crossterm / BubbleTea inline TUIs) | Partitioned at `H = rows - N`: upper transcript `[0 .. H - 1]` shifts before XOR; pinned bottom composer/HUD `[H .. rows - 1]` stays stationary in `B_prev` | Displaced transcript rows (`< H`) append to `PRIMARY_HISTORY`; bottom `N` composer rows never enter scrollback |

#### Split-Zone Shifting, Exact `Unshift`, and Bounded Dirty-Row Scan

- **Forward Beat Transition (`H = rows - N`, with `N = 0` in `Scrollback-Split`):** When `K > 0` transcript rows displace upward above the bottom `N` lines:
  1. Append all `K` displaced transcript rows (plus `wrap_mask`) to `PRIMARY_HISTORY`—never pushing footer rows `>= H` so fossilized prompt boxes never enter scrollback.
  2. Shift **only `B_prev[0 .. H - 1]`** upward by `k_clamped = min(K, H)` (zeroing `[H - k_clamped .. H - 1]`) while keeping **`B_prev[H .. rows - 1]` stationary in place**.
  3. Compute `Delta_t = B_prev_shifted ^ B_curr`: shifted transcript `[0 .. H - k_clamped - 1]` XORs to `0x00`, and unchanged composer/HUD cells in `[H .. rows - 1]` also XOR to `0x00`—avoiding full-composer XOR churn when inline CLIs scroll via `\n` and redraw their bottom `N` lines.
  4. Track `dirty_row_min..=dirty_row_max` per beat so spinner/typing ticks confined to the bottom `N` rows scan `O(N × cols)` cells while upper rows collapse to a single leading `JUMP_LONG` forward cursor jump (or trailing-zero elision).
- **Exact Symmetric Backward Reversal (`Unshift`):** Compute `B_work = B_t ^ Delta_t`, shift `B_work[0 .. H - 1]` downward by `k_clamped = min(K, H)`, copy **`evicted[0 .. k_clamped]`** (always the *first* `min(K, H)` rows of Beat `t`'s `PRIMARY_HISTORY` slice, valid for both `K < H` and burst `K >= H`) into `B_{t-1}[0 .. k_clamped]`, and leave `B_work[H .. rows - 1]` untouched—recovering `B_{t-1}` bit-for-bit.
- **Interior Sub-Windows (`DECSTBM` `top > 0` or `K < 0`):** Shift strictly within `[top..=bot]`, keep rows outside `[top..=bot]` pinned in `B_prev`, and tag evicted rows `REGION_EVICT` (used for backward `Unshift`, excluded from `PRIMARY_HISTORY`).
- **Mode / Geometry Barriers:** Entering/exiting alternate screen (`1049`/`47`/`1047`) or resizing (`SIGWINCH`) forces an immediate **Full Keyframe `K`** and acts as a reverse-traversal barrier for earlier beats.

#### Zero-Wrapper Automatic `footer_rows = N` Detection

No process-name hardcoding is used; `pinotcord` detects and dynamically updates `N` from stream behavior:

- **(a) Explicit Top-Anchored `DECSTBM`:** `CSI 1 ; <H> r` (`top == 0, bot = H - 1 < rows - 1`) sets `N = rows - H` and tags `top == 0, K > 0` evictions as `PRIMARY_HISTORY`.
- **(b) VT Inline-Erase + Redraw Signature:** `CUU`/`CUP` to `y_cut = rows - N_prev` followed by `ED 0` clear-to-bottom, `\n` scroll, and footer redraw captures transcript ceiling `y_cut` prior to `\n` scrolling so even `K >= H` bursts evict pure transcript rows and keep `B_prev[rows - N_curr .. rows - 1]` pinned.
- **(c) Dual-Buffer 64-Bit Row-Fingerprint Correlation (`B_prev` vs `B_curr` at Beat / `?2026l` Commit):** When `K_vt == 0` (pure `CUP` redraws without `DECSTBM` or `\n`), detects `hash_curr[0 .. H - K] == hash_prev[K .. H]` (`>= 2` non-blank matching rows) above an unshifted bottom `N = rows - H` band (`1 <= N <= rows / 2`) and synthesizes `ScrollSlice { top: 0, bot: H - 1, k: +K }`, adapting dynamically as multi-line input grows or shrinks `N`.
- **(d) Optional Explicit Metadata Hint:** Apps/harnesses may also override `footer_rows` explicitly via OSC/metadata.

#### Mouse Coexistence, Scroll-Back Presentation & Launch Boundary

- **Mouse Reporting (`?1000h` / `?1006h`):** Primary scrollback stays **enabled** in `Hybrid-Composer` even when mouse reporting is active. In live view, wheel events over `row < H`, whenever `scroll_up > 0`, or with `Shift+Wheel` scroll local `PRIMARY_HISTORY`; wheel over `[H .. rows - 1]` at `scroll_up == 0` forwards to the app when mouse reporting is enabled.
- **Scroll-Back Slide-Out (`scroll_up = u`):** At `u == 0`, renders `[B_live[0 .. H - 1]]` + `[B_live[H .. rows - 1]]`. When scrolling back by `u > 0` lines across `[evicted PRIMARY_HISTORY] ++ B_live[0 .. H - 1]`, the live `N`-line footer slides downward off the bottom edge (`visible_footer = max(0, N - u)` rows; completely out of sight once `u >= N`) and returns cleanly at `u == 0`.
- **Hosting-Shell Launch Boundary (`inherited_rows`):** When a foreground agent starts inside an existing hosting shell (`Ctrl-Space /`) with `R_init` pre-existing rows on screen, `HasExtra` records `AppBoundary { inherited_rows: R_init }` so scoped agent scrollback skips those `R_init` pre-launch rows as they scroll off `top == 0`.

### 4.3 Planar Forward-Jump / Literal / Repeat Bytecode

Every spatial buffer (Full Keyframe `B_K`, Anchor Diff `B_K ^ B_A`, Beat Delta `B_{t-1} ^ B_t`, or Sub-Beat / Live `PNSTRM01` slice) encodes per screen and per byte plane with a 100%-dense 8-bit forward-cursor command map (`cursor` starts at `0` per changed plane and advances automatically on every jump, literal, or repeat):

1. **`changed_planes_mask`** (`varint` / `u16` covering `(screen, layer, plane_index)` bits — untouched layers emit **0 bytes**).
2. For each set plane, encode bytes `[0..cells)` using four opcodes:
   - **`0x00..=0x7E` (`JUMP_SHORT`, `jump = op + 1`, `1..=127`):** Advance `cursor += jump` past unchanged / fake-damaged (`0x00`) cells in **1 byte** (zero RAM writes on playback).
   - **`0x7F + varint(jump - 128)` (`JUMP_LONG`, `jump >= 128`):** Advance `cursor += jump` in **2+ bytes**—**200 fake damages in a row become a single 2-byte jump right (`0x7F, 0x48`)**.
   - **`0x80..=0xDF` (`LIT_RUN`, `len = (op - 0x80) + 1`, `1..=96`):** XOR-apply `len` literal non-zero bytes at `plane[cursor .. cursor + len]` and advance `cursor += len` (**0 cursor-move bytes** across contiguous characters on a row).
   - **`0xE0..=0xFE` (`REP_SHORT`, `rep = (op - 0xE0) + 3`, `3..=33` + 1 non-zero XOR byte) & `0xFF + varint(rep - 34) + 1 byte` (`REP_LONG`, `rep >= 34`):** Splat-XOR one non-zero byte `rep` times and advance `cursor += rep` (2–4 bytes for a 200-column `─` rule or highlight bar).
   - **Implicit End-of-Plane Skip:** Once the final non-zero byte of a plane is emitted, trailing unchanged cells through `rows * cols` emit **0 bytes**.
3. **Full Keyframe Encoding:** XORed against an all-zero buffer, so empty default cells compress identically to unchanged XOR cells.
4. **Sparse Typing & Fake-Damage Sizes:** Typing 1 ASCII character at col 50 of row 0 is **`4 bytes` raw** (`mask + 0x31 + 0x80 + char_xor`); `\r\x1b[K` + rewriting 200 identical chars + 1 changed char at col 200 is **`5 bytes` raw** (`mask + 0x7F, 0x48 + 0x80 + char_xor`).

### 4.4 Sub-Beat Temporal Mutation Table

When PTY reads arrive at distinct sub-beat ticks within an active beat `T`, a separate **Sub-Beat Table** accompanies the beat record:
- Each entry: `(subtick: u8 0..=63, planar forward-jump payload)` — reuses the **exact same Section 4.3 decoder** against `B_sub_prev` so sub-beat slow-motion, `120Hz–240Hz+` interpolation, and live `PNSTRM01` packets also collapse 200 fake damages into one 2-byte forward jump and remain their own exact XOR inverse forward and backward.
- Beats with only one burst omit the table (`0 bytes`).
- Seeking and playback at `>= 8×` **skip the Sub-Beat Table completely**.

---

## 5. 2-Tier Radix-16 Infinite Seek Hierarchy & 15-Second Block Layout

### 5.1 2-Tier Direct-Diff Seek Hierarchy ("2 Ops to Any 1-Second Anchor")

Random seeking across an arbitrarily long (multi-day / "infinite") recording never walks a long linear delta chain:

1. **Tier 0 — Full Keyframe `K`:** `Zero-RLE(B_K)`. Emitted at Beat 0 of the recording, on `SIGWINCH` / alt-screen switch, or when Tier-1 promotion triggers.
2. **Tier 1 — 16-Beat (1-Second) Direct Diff Anchor `A`:** Every 16th beat (`beat % 16 == 0`), encode `Zero-RLE(B_K ^ B_A)` diffed **directly against the active Full Keyframe `B_K`**—**never chained** through intermediate anchors.
   - **90% Apples-to-Apples Promotion Rule:** Compare compressed sizes of the diff vs a standalone full frame:
     ```text
     if sizeof(Zero-RLE(B_K ^ B_A)) >= 0.90 * sizeof(Zero-RLE(B_A)):
         emit Full Keyframe K' = A   (set bit in KeyframeBitmap)
     else:
         emit Direct Diff Anchor A   (reconstructed in 2 ops: B_K ^ Delta_A)
     ```
   - Reconstructing *any* 1-second boundary requires expanding **at most 2 RLE buffers (`K` and `A`) and SIMD-XORing them**.
3. **Tier 2 — Intra-Second Beats (`1..=15`):** Stateless beat-to-beat `Zero-RLE(B_{t-1} ^ B_t)`.
   - Seeking to target beat `T` picks the closer bracketing 1-second anchor (`A_prev` or `A_next`, respecting resize/mode barriers) and applies **`<= 8` tiny beat XORs** forward or backward.
   - **Worst-case seek anywhere in an infinite recording:** `1 Full K + 1 Anchor A + <= 8 beat XORs` (typically `< 20 µs` uncompressed).

### 5.2 15-Second (`240`-Beat) Block Container (`PINOT001` / `PNK1`)

```text
+-------------------------------------------------------------------+
| Block Header (16 bytes)                                           |
|  - block_index: u32 LE                                            |
|  - scrollback_stream_offset: u64 LE                               |
|  - initial_rows: u16 LE, initial_cols: u16 LE                     |
+-------------------------------------------------------------------+
| Active Beat / Anchor Records [M = popcount(ActiveBeatBitmap)]     |
|  - Flags: u8 [IsKeyframe | IsAnchor | Mode | HasScroll |          |
|               HasCursor | HasMouse | HasSubBeat | HasExtra]       |
|  - Optional Cursor (row: u16, col: u16, flags: u8)                |
|  - Optional Scroll Slice (top: u16, bot: u16, k: i16,               |
|      kind: PRIMARY_HISTORY | REGION_EVICT, evict_offset,          |
|      wrap_mask)                                                   |
|  - Optional Extra (HasExtra): compact mode transitions            |
|      (mouse_mode: u8, footer_rows: u16 on change,                 |
|      inherited_rows: u16 on AppBoundary)                          |
|  - Planar Zero-RLE Spatial Payload (Full K, Direct A, or Beat Δ)  |
|  - Optional Sub-Beat Mutation Table (skipped at >= 8x & seeks)    |
|  - Optional End-of-Beat Mouse Event Record                        |
+-------------------------------------------------------------------+
| Sparse Beat Offset Directory (M × u16 if block < 64 KiB, else u32)|
|  - Offset of active beat slot relative to Block Start             |
|  - Slot lookup for Beat T = popcount(ActiveBeatBitmap & mask(<T)) |
+-------------------------------------------------------------------+
| Fixed 60-Byte Bitmap Footer                                       |
|  - ActiveBeatBitmap: 30 bytes (240 bits, 1 = active beat present) |
|  - KeyframeBitmap:   30 bytes (240 bits, 1 = Tier-0 Full K)       |
+-------------------------------------------------------------------+
```

- Sparse `ActiveBeatBitmap` ensures idle 15-second blocks pay **0 directory bytes** and skip in **`O(1)`** during hyper-scrubbing.
- File footer index (`PNIX`) maps `block_index -> (file_offset, active_keyframe_block_offset)` for `O(1)` jump to any block in the archive.
- Optional **Zstandard** compression (`codec = 0` stored, `codec = 1` Zstd, `codec = 2` seeded dict) applies only to sealed disk archives; live `PNSTRM01` transport stays uncompressed by default because raw Pinot is already smaller than raw ANSI PTY bytes.

---

## 6. Trajectory-Inversion Corridor Cubic Bézier Pointer

Terminal mouse coordinates are coarse integer cells (`~10×20px` sensors), **not** stop-and-go waypoints the user's hand aimed at.

### 6.1 End-of-Beat Anchoring & Corridor Model
- Pointer movement, press, release, and wheel events occurring during Beat `T` coalesce and anchor at the beat boundary (`t = 62.5 ms`) against the exact rendered visual state of Beat `T`.
- Each visited cell `(col_i, row_i)` represents a **`1 × 1` unit box** `[col_i, col_i + 1] × [row_i, row_i + 1]` that the continuous pointer path passed *through*—it does **not** need to pass through `(col_i + 0.5, row_i + 0.5)`.

### 6.2 Strict Trajectory-Inversion Knot Placement
Drop a cubic Bézier anchor knot **only** when one of these three events occurs:
1. **Discrete action** (mouse press, release, or wheel) — breaks tangent continuity so clicking a button and darting away draws a crisp, honest **`V` corner**.
2. **Idle pause** (pointer came to rest across silent beats).
3. **Strict axis sign inversion** — `dx` flips strictly `+ ↔ −`, or `dy` flips strictly `+ ↔ −`.
   - **Critical rule:** `dx == 0` or `dy == 0` is **never** an inversion! A shallow diagonal staircase `(13,5) → (16,5) → (19,6) → (22,6)` drops **zero** interior knots and renders as one smooth glide instead of stepped mini S-curves.

Between consecutive knots, optimize cubic handle bars `(P_1, P_2)` to minimize curvature (straightest natural arc) while intersecting every intermediate cell's `[col, col+1] × [row, row+1]` corridor (splitting once only if a wide S-inflection exits a corridor box).

---

## 7. Multi-Speed Execution Regimes (`1/128×` to `1024×`)

| Speed Range | Power-of-2 Span | Beat Duration | Execution Strategy |
| --- | --- | --- | --- |
| **`1/128×` – `1/2×`** (Slow Motion) | `2^-7` to `2^-1` | `8.0 s` → `125 ms` | **Sub-Beat Event Replay:** Reconstruct Beat `T`, then step forward/backward through the Sub-Beat Mutation Table at `2^-10 s` tick resolution (`125 ms` per tick at `1/128×`). |
| **`1×` – `4×`** (Normal / Brisk) | `2^0` to `2^2` | `62.5 ms` → `15.625 ms` | **Sequential Beat XOR + High-Refresh Interpolation:** Step beat-by-beat (`B ^ Δ`); on `120Hz–240Hz+` displays, interpolate sub-beat ticks between `62.5 ms` boundaries. |
| **`8×` – `64×`** (Fast-Forward / Rewind) | `2^3` to `2^6` | `7.81 ms` → `~0.977 ms` | **Offscreen Delta Coalescing:** Apply sequential XOR deltas into an offscreen buffer without rendering intermediate frames; flush once per vsync (`~16.67 ms` at `60Hz`). |
| **`128×` – `1024×`** (Hyper-Scrub) | `2^7` to `2^10` | `~488 µs` → `~61.0 µs` | **2-Tier Bitmap Jumping:** Skip intermediate beat deltas entirely; use `PNIX` + `ActiveBeatBitmap`/`KeyframeBitmap` (`clz`/`ctz`) to jump straight to nearest anchor `K/A` for each vsync and apply `<= 8` beat XORs. |

- **Idle Block Skipping:** Blocks where `ActiveBeatBitmap` has zero bits set after Beat 0 advance the clock across all `240` beats (`15 s`) in `O(1)`.
- **Pointer & Audio Throttling:** Click animations and bells play at `1/128×`–`4×` and coalesce or mute at `>= 8×`.

---

## 8. `PNSTRM01` Bidirectional PTY Wire Protocol & Return Channels

`PNSTRM01` is the single full-duplex binary wire protocol used across **Unix domain sockets**, **raw SSH `stdin`/`stdout`**, and **RFC 6455 WebSocket binary messages**—with zero transcoding and identical semantics whether attached locally or over a WAN.

### 8.1 Handshake & Compact Frame Envelope

1. **Client Handshake (9 bytes):** Literal magic `"PNSTRM01"` (8 B) followed by a `caps: u8` bitmask:
   - `bit 0` (`ROLE_CONTROL`): Interactive session permitted to send upstream text, key, paste, mouse, resize, focus, and signal packets. Omitted for read-only `ROLE_WATCH` viewers.
   - `bit 1` (`WANT_MOUSE_OVERLAY`): Subscribe to recorded end-of-beat pointer overlay packets.
   - `bit 2` (`WANT_SUBBEAT`): Subscribe to live sub-beat (`2^-10 s`) delta updates in addition to beat commits.
2. **Envelope:** Every subsequent frame in either direction is:
   ```text
   tag: u8 | len: varint (LEB128) | payload[len]
   ```
   Packets exceeding a negotiated transport bound (default `1 MiB`) are rejected without crashing the holder or wedging other clients.

### 8.2 Downstream Channels (`pinotcord` → Client, `0x01..=0x05`)

| Tag | Name | Payload Layout |
| --- | --- | --- |
| `0x01` | `DN_WELCOME` | `rows: u16`, `cols: u16`, `term_modes: u16` (`DECCKM ?1`, `DECKPAM`, `BRACKETED_PASTE ?2004`, `MOUSE_1000/1002/1003`, `MOUSE_SGR_1006`, `FOCUS_1004`, `ALT_SCREEN`, `KITTY_KBD`), `footer_rows: u16`, `scrollback_rows: u32`, `keyframe_epoch: u32` |
| `0x02` | `DN_FRAME` | Live Beat or Sub-Beat spatial XOR frame (Section 5.2 beat flags/cursor/scroll/extra + Section 4.3 planar forward-jump payload + optional mouse overlay) |
| `0x03` | `DN_DICT` | Epoch dictionary `[96 .. 96 + count)` or intra-epoch glyph additions `(start_id: u16, utf8_entries)` |
| `0x04` | `DN_HISTORY` | `PRIMARY_HISTORY` scrollback slice response (`start_row: u32`, `keyframe_epoch: u32`, rows + `wrap_mask`) |
| `0x05` | `DN_EVENT` | Out-of-grid terminal notifications: `bell`, `title`, `osc52_clipboard`, `child_exit(code: i32)`, `input_backpressure(queued: u16)` |

### 8.3 Upstream Return Text, Key & Paste Channel (Client → `pinotcord` → PTY Master, `0x20..=0x22`)

Requires **`ROLE_CONTROL`**; ignored/rejected for `ROLE_WATCH` clients.

| Tag | Name | Payload & Holder Behavior |
| --- | --- | --- |
| `0x20` | `UP_TEXT` | Raw UTF-8 / committed IME text bytes (`1 B tag + 1 B len + UTF-8`; a single ASCII keystroke is **3 bytes** on wire). Written directly to the non-blocking PTY master input ring. |
| `0x21` | `UP_KEY` | Structured logical key `(key_code: u16 LE, mods: u8 [Shift\|Alt\|Ctrl\|Super], kind: u8 [Press\|Repeat\|Release])` (**4 B** payload). `pinotcord` encodes against the child PTY's **live** `DECCKM`, `DECKPAM`, `modifyOtherKeys`, or Kitty keyboard flags at write time, eliminating client/child mode-desync races. |
| `0x22` | `UP_PASTE` | Framed paste payload. `pinotcord` wraps bytes in `\x1b[200~ ... \x1b[201~` iff the child currently has `?2004h` active (stripping embedded `\x1b[201~` escape breaks while bracketed) and streams through the PTY master input ring. |

### 8.4 Upstream Return Mouse Channel (Client → `pinotcord`, `0x30`)

Requires **`ROLE_CONTROL`**. Fixed **8-byte** packed payload:

```text
kind: u8 | button: u8 | mods: u8 | subcell_q4: u8 | col: u16 LE | row: u16 LE
```

- `kind`: `Move=0, Press=1, Release=2, WheelUp=3, WheelDown=4, WheelLeft=5, WheelRight=6`
- `button`: `Left=0, Middle=1, Right=2, None=3`
- `mods`: `Shift=1, Alt=2, Ctrl=4, BypassLocalScroll=8`
- `subcell_q4`: sub-cell position (`x`: high nibble `0..15`, `y`: low nibble `0..15`) — zero extra wire bytes for smooth pointer recording
- `col`, `row`: 0-based cell coordinates (`u16 LE`)

**Three-Way Holder Routing:**
1. **Recording Capture:** Always anchors into Beat `T`'s pointer coalescer so Section 6 Corridor-Bézier paths and clicks record faithfully even when the child shell has mouse reporting disabled.
2. **Hybrid-Composer Wheel Gate (Section 4.2):** When `footer_rows = N >= 1` on primary screen, wheel events over `row < H` (unless `BypassLocalScroll` is set or alt-screen is active) scroll local `PRIMARY_HISTORY` rather than leaking wheel escapes into the PTY; wheel over `row >= H` at `scroll_up == 0` routes to the child app.
3. **Mode-Accurate PTY Encoding:** Checks the child's live `?1000` / `?1002` / `?1003` reporting filter and formats 1-based `(col + 1, row + 1)` in the child's active encoding (`?1006` SGR `CSI < Cb ; Cx ; Cy M/m`, or classic/UTF-8 fallback) directly into the PTY master input ring.

### 8.5 Out-of-Band PTY & TiVo Control Channel (`0x40..=0x46`)

- **`ROLE_CONTROL` only:**
  - `0x40 CTRL_RESIZE`: `(rows: u16, cols: u16, xpx: u16, ypx: u16)` — executes `ioctl(TIOCSWINSZ)`, delivers `SIGWINCH`, and forces an immediate Full Keyframe `K`.
  - `0x41 CTRL_FOCUS`: `(focused: u8)` — emits `\x1b[I` / `\x1b[O` to the PTY iff `?1004h` is active.
  - `0x42 CTRL_SIGNAL`: `(sig: u8)` — delivers `killpg` / `EOF` out-of-band even when child `stdin` is completely wedged.
- **`ROLE_CONTROL` & `ROLE_WATCH`:**
  - `0x43 CTRL_SEEK`: `(tick: u64)` — jumps the viewer camera to any fixed-point tick without disturbing live PTY recording.
  - `0x44 CTRL_HISTORY`: `(before_row: u32, count: u16)` — requests a `DN_HISTORY` slice from `PRIMARY_HISTORY`.
  - `0x45 CTRL_LIVE`: snaps the viewer camera back to the live cursor.
  - `0x46 CTRL_EXPORT`: triggers an on-demand export (`html` / `raw` / `log`) of the held recording.

### 8.6 Non-Blocking `64 KiB` PTY Master `POLLOUT` Ring & Zero-RTT Local VT Query Responder

- **Bounded `64 KiB` PTY Master Input Ring:** Return channels (`UP_TEXT`, `UP_KEY`, `UP_PASTE`, `UP_MOUSE`, `CTRL_FOCUS`) never block on `write(pty_master)`. Any bytes not accepted immediately queue in a bounded `64 KiB` ring buffer, arm `POLLOUT` / `EVFILT_WRITE` on the PTY master fd, and emit `DN_EVENT(input_backpressure(queued: u16))` if nearing capacity—guaranteeing `CTRL_SIGNAL`, `CTRL_SEEK`, and downstream recording stay live even if the child stops reading `stdin`.
- **Zero-RTT Local VT Query Responder:** `pinotcord` answers terminal capability/state queries locally from `B_curr` directly into the PTY master input ring:
  - `DSR` (`CSI 5 n` status OK, `CSI 6 n` CPR cursor row/col)
  - `DA1` / `DA2` (device attributes)
  - `DECRQM` (current DEC private mode status)
  - `OSC 10` / `OSC 11` (configured foreground/background color)
  This gives **`0 ms` RTT** even when headless/detached and prevents `N` attached viewers from injecting `N` duplicate `CPR` replies into the child's `stdin`.

---

## 9. `pinotcord` Standalone & Embedded Architecture

**`pinotcord`** is a single compact, pure-Rust PTY holder, recorder, and browser-terminal cord (target **~1 MB** standalone binary):

- **Zero Heavy Runtime Dependencies:** Depends only on `libc`, one authoritative Rust VT parser/screen model (replacing `third_party/libvterm` and `src/screen/screen.c`), and `zstd-safe`. **Zero** Tokio, `axum`, `hyper`, `rustls`, SQLite, or AI crates.
- **Unified Transports (`PNSTRM01`):**
  - **Unix domain socket:** Primary local attach path for standalone CLI (`pinotcord attach`) and Backmux compositor panes.
  - **Raw `stdin`/`stdout` FDs:** Direct SSH stdio transport with zero extra wrapper processes.
  - **Out-of-band control channel:** `status`, `resize`, `signal`/`kill`, `rewind`, `dump-log`, and `export` work even if the child PTY/agent is hung.
  - **Zero-Tokio HTTP/1.1 + RFC 6455 WebSocket (`pinotcord --web`):** ~200 lines of `std` Rust inside the existing `poll`/`kqueue` loop serving the embedded WebGL CRT/LCD/modern live-rewindable player (smaller than `xterm.js`) authenticated by per-process capability keys (`control_key` interactive / `watch_key` read-only).
- **Live Browser Terminal Additions (on top of `web/live.js`):**
  - Hidden `<textarea>` input bridge for mobile soft keyboards and IME composition.
  - **`● LIVE` Playhead Split:** Scrubbing backward detaches the camera into TiVo history while live PTY deltas keep recording in the background; clicking **`● LIVE`** (or typing) snaps back to the live cursor.
- **Built-in Standalone UX & Exports:**
  - Zero-arg `pinotcord` records the current shell immediately; `pinotcord attach <target>` attaches to a running cord.
  - **HTML Player (`.html`):** Self-contained WebGL CRT/LCD/modern page with chapters, corridor-Bézier pointer, pan/zoom lens, and search worker.
  - **MP4 Video (`.mp4`):** Shared Rust frame/CRT rasterizer piped into `ffmpeg -c:v libx264 -movflags +faststart`.
  - **Standalone Searchable Binary (`--binary`):** Appends the Pinot recording + `PINBIN01` trailer onto the compact player executable with embedded full-text + FNV-1a word-profile search.
- **Backmux Integration via Zero-Cost `HolderHooks` Trait:**
  - Standalone `pinotcord` compiles with `HolderHooks = ()` (zero overhead).
  - Backmux links the same crate and plugs in **Vault secret masking** and **idle-typing `pty_msg` delivery**—retiring `src/console/broker.c`, `src/shim/*`, `remote_embed.o`, and `third_party/libvterm` in one clean cutover.
