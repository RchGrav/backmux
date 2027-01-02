# FluiTTY Recording & Reversible Transport Specification

> Authoritative, permanent engineering specification for pure-Blood `fluitty` (`caps: []`, zero FFI, zero floating-point math).

## 1. Five Emergent Rules

Everything in FluiTTY emerges from five simple rules:

1. **VT owns the terminal state.** `blood/vt` interprets every incoming byte and control sequence and emits resolved cell mutations and structural events inline as they execute. There are zero periodic screen polls, zero full-buffer comparisons, and zero intermediate frame copies.
2. **False damage = do nothing.** Comparing `old_cell` against `new_cell` across all 7 planes (`glyph`, `fg`, `bg`, `attrs`, `underline`/`ul_color`, `link_id`, `width`): when `old_cell == new_cell`, emit **nothing** — no `0x00` null byte, no pen move, no damage entry.
3. **Two independent cursors (`true_cursor` vs. `pen_cursor`) & zero `\r`/`\r\n`.**
   - `true_cursor` (inside `blood/vt`) follows every application write, identical write, absorbed spinner write, CR, LF, CUP, wrap, scroll, and erase.
   - `pen_cursor` (`RecordingPen`) sits idle during false damage and absorbed spinner ticks. When genuine damage arrives at `(row, col)`, emit orthogonal relative movement (`0xF2` `Up`/`Down`/`Left`/`Right` or 1-byte `0x80..=0xBF` same-row right skip) from `pen_cursor` to `(row, col)`.
   - `\r` (`col := 0`) and `\r\n` (`NextRowCol0`) are **permanently banned** across spatial, logical, and reflow streams because they are irreversible many-to-one projections.
4. **Arrive at the damaged cell, drop self-inverse XOR.**
   `delta = old_cell XOR new_cell`. Applying the exact same `delta` forward transforms `old_cell -> new_cell`; applying it in reverse transforms `new_cell -> old_cell`. Every genuine transition (`A -> B -> C -> D -> A`) is recorded in exact execution order.
5. **16 Hz IS THE HIGHEST PRECISION TIMING INTERVAL USED DURING CAPTURE (`3,840` beats per 4 minutes — NEVER HIGHER).**
   - Idle beats and false-damage-only beats emit **0 bytes**.
   - **`16 Hz` (`BEAT_NS = 62,500,000 ns`, calibrated to `< 100 ms` human double-clicks) is the absolute maximum timing precision during capture.** A 4-minute chunk spans at most **`3,840` beats** (`240 * 16`). Raising capture timing precision to sub-beats/cycles (e.g. `64x`–`256x`) explodes **both** the count of timing signals and the bit-width of every timing varint (`3,840` beats -> `245,760..1,000,000` ticks per 4 minutes), destroying wire density.
   - Discrete pointer actions (button down, button up, click) align to the end of `16 Hz` ticks, while pointer motion between click endpoints is Bezier-interpolated across touched cells without subbeat indexing.
   - There is **no** `0x13` subbeat container, **no** subbeat index, **no** subbeat capture metric, and **no** floating-point math (`f32`/`f64`) anywhere. Inside a beat, capture ONLY preserves exact execution order.
   - **`64` cycles/beat is STRICTLY a playback presentation divider (NEVER stored or referenced in capture):** During playback only, the player paces a beat's `N` ordered damage steps evenly across power-of-two integer presentation cycles (`1x = 64`, `2x = 32`, `1/2x = 128`, `cycles_per_beat = (64 << slow_shift) >> fast_shift`, `cycle(k) = (k * cycles_per_beat) / N`), executing relative pen moves immediately before their cell update.

## 2. Inline DEC Mode `?2026h/l` Sync Holds & Universal Single-Opcode `ED2`/`ED3` Buffer Swaps

- **Keep inline `?2026h`/`?2026l` presentation sync holds intact (never drop them!):** Dropping inline synchronized-output control operations causes screen tearing and mid-frame scrolling dumps when an app's redraw spans multiple mutations, PTY reads, or `16 Hz` beats. `blood/vt` emits `SyncUpdate` inline and `FluittyRecorder` preserves `SyncHold { active: true }` before the first genuine mutation in a sync block and `SyncHold { active: false }` on `?2026l` (even across beat boundaries!), so live transport and `FluittyPlayer` hold terminal presentation (`sync_held == true`) throughout the atomic frame both forward and in reverse. (A 100% false-damage no-op `?2026h..l` block emits `0 B`.)
- **Zero harness-specific sequence fingerprinting (why old "Clear Hold" combo matching was banned):** Older recorders tried to detect scrollback redraws by matching an `agy`-specific sequence fingerprint (`?2026h` -> `CSI 2 J` -> `CSI 3 J` -> `?2026l`). FluiTTY bans multi-opcode sequence fingerprinting: `?2026h/l` is purely a presentation sync hold, while buffer swaps trigger universally on the **single relevant VT opcode itself** — exact `CSI 2 J` (`ED2` primary/alt screen clear) and exact `CSI 3 J` (`ED3` scrollback clear) — regardless of whether any app wraps them in `?2026h/l` or emits them standalone.
- **Buffer swap, never destructive wipe:**
  - On `CSI 2 J` (`ED2`), the working screen is replaced with a fresh buffer while the **old screen buffer stays in memory as the target of inbound XORs** (unchanged redraws emit `0 B`; unwritten pre-`ED2` non-`NUL` cells reconcile via typewriter whiteout `old ^ 0 = old`).
  - On `CSI 3 J` (`ED3`), retained scrollback buffers are **never cleared**; a fresh working scrollback buffer is swapped in from the top while all retained scrollback buffers stay in memory as inbound XOR/match targets.

## 3. Intact Wire Glyph, `NUL` Whiteout Tape & Cell Opcode Space

### `NUL` (`0x00`) & Typewriter Whiteout-Tape Clearing
- Every uninitialized cell and every default-cleared cell carries **`NUL`** (`internal = 0`, `wire = 0x00`, `style = [0; 5]`), strictly distinct from a printed ASCII space `' '` (`internal = 1`, `wire = 0x20`).
- **False damage (`old_cell == new_cell`, i.e., `glyph_xor == 0 && style_xor == [0; 5]`):** Emit **nothing** (`0 B`, `0` pen movements).
- **Typewriter whiteout-tape clearing (`EL`, `ECH`, `ED2`):** Clearing a cell containing `'A'` (`wire = 0x41`) to `NUL` (`0x00`) yields `delta = 'A' ^ 0x00 = 'A'`. Emitting `'A'` on top of `'A'` wipes it to `NUL` forward (`'A' ^ 'A' = 0x00`) and restores `'A'` in reverse (`0x00 ^ 'A' = 'A'`). Already-`NUL` trailing cells past `used_cols` have `0x00 == 0x00` (false damage -> `0 B`, `0` cells examined).
- **Style-only / BCE colored clear (`glyph_xor == 0 && style_xor != [0; 5]`):** Byte `0x00` encodes `wire_glyph_xor = 0` with active non-zero `style_xor` (e.g., `SGR 44m` + `EL 0` sets `bg_xor = blue` via `0xF3` and emits `0x00` + `0xC0..=0xDF` repeat runs across the colored tail).

### Wire Glyph Mapping (`GlyphTable`)
| Internal `GlyphId` | Wire Value | Meaning |
| --- | --- | --- |
| `0` | `0` | `NUL` — uninitialized / erased cell (distinct from printed space `' '`!) |
| `1..=95` | `32..=126` (`id + 31`) | Printable ASCII `' '..='~'` (`' '` = internal `1`, wire `32`) |
| `96 + slot` | `128 + slot` (`id + 32`) | Fixed-slot `GlyphEntry`: `.Grapheme(Vec<u32>)` or `.Spinner(SpinnerDef)` |

### Intact Cell-XOR Opcode Table (Inside `0x11` Runs)
| Opcode | Meaning | Inverse / Notes |
| --- | --- | --- |
| `0x00..=0x7F` | 1-byte `wire_glyph_xor` (`0` valid ONLY when `style_xor != [0; 5]`; `'X' ^ 0 = 'X'` whiteout tape) | Self-inverse XOR at `pen`, `pen.col += 1` |
| `0x80..=0xBF` | 1-byte same-row right skip `1..=64` | Inverse: `Left(n)` |
| `0xC0..=0xDF` | 1-byte repeat run `1..=32` of last cell XOR | Self-inverse XOR over `count` cells |
| `0xE0..=0xEF` | 1-byte 16-slot style-XOR palette recall (`Slot 0` = `[0; 5]`) | Payload-local round-robin style cache |
| `0xF0` + varint | Extended `wire_glyph_xor >= 128` (`val + 128`) | Non-ASCII / spinner dictionary XOR |
| `0xF1` + `u16 LE` | Extended same-row right skip `1..=65535` | Inverse: `Left(n)` |
| `0xF2` + `hdr` | Orthogonal relative move: `dir = hdr >> 6`, `mag = (hdr & 63) + 1` (`63` -> `u16 LE`) | `0=Up, 1=Down, 2=Left, 3=Right`; **`inverse = hdr ^ 0x40`** |
| `0xF3` + `mask` + planes | 5-plane style-XOR `[fg, bg, attr, ul_color, link]`, RGB direct bits `[32, 64, 0, 128, 0]` | Stored into next round-robin slot `1..15` |
| `0xF5` | Inline dictionary entry (`Grapheme` or `SpinnerDef`) | Delta-transmitted once when first defined |
| `0xF6` | `WIPE_TO_EOL` — 1-byte wipe-to-end-of-line after prior reversible printable-char / whiteout-tape XORs on a truncated scrollback line | Forward wipes `col..`; reverse restores `col..canon.len()` from canonical longest-width scrollback line |
| `0xFF` | End of cell-XOR opcode run | — |

### Intact Structural Beat Opcodes (Interleaved In Execution Order)
| Opcode | Meaning | Inverse / Notes |
| --- | --- | --- |
| `0x11` | `CellXorRun` — flat ordered cell-XOR stream (`0x00..=0xFF`, NO `0x13` subbeat wrapper) | Reverse step list `[S_{m-1}^-1 .. S_0^-1]` |
| `0xF4` | `ScrollRotate` — explicit VT scroll (`SU`/`SD`/`IL`/`DL`/`ICH`/`DCH`/`IND`/`RI`) or bounded inferred scroll | Carries region, signed `k`, `fill_bg`, whiteout-XOR displaced edge rows & wrap bits |
| `0x08` | `LogicalReflowOp` — reversible 1D styled reflow (`0x00..=0x7F` `op ^ 0x40`, `0xC0..=0xDF` `op ^ 0x10`, `0xF2`, `0xF3`, `0xF4`, `0xF5`) | Single-pass inversion |
| `0x09` | `ThaltSwitch` (`[0x09][varint(prev ^ next)][start][count]`) | Self-inverse history switch (`active ^= delta`) |
| `0x10` | `Resize` / `BufferSwitch` (`(old_r, old_c) <-> (new_r, new_c)`, `Primary <-> Alternate`) | Preserves unified logical `first_seen: u32` |
| `0x12` | `RestingCursor` (`2–4 B` spatial/logical cursor, emitted ONLY when changed) | Independent of `pen_cursor` |

## 4. Per-Cell `(glyph, interticks)` Behavioral Spinner Compression

Spinners are detected strictly **per cell** (zero multi-cell or pattern-specific special cases, zero internal XOR chains inside the 1D dictionary entry, zero subbeat indexing):
- **Lazy allocation:** First qualifying non-alphanumeric mutation on `(row, col)` records a lightweight watch slot; the second allocates a `256`-entry `(glyph: u32, interticks: u32)` ring.
- **Actual-damage-row survival:** False-damage cursor sweeps across other rows (e.g., Ink full-screen redraws) never invalidate unpromoted candidates on row `r`. Candidates survive while row `r` is the sole row taking real non-spinner damage. Once promoted, a spinner persists until `(row, col)` itself is disrupted.
- **Mutually exclusive `#1` vs. `#2` intertick counting (`old ^ new == 0` as fast binary false-destruction counter):**
  - `old_cell ^ new_cell == 0` detects false destruction in $O(1)$ without storing XOR deltas in the spinner itself.
  - Each **intertick** between real glyph transitions represents **either** (**#1**, Ink-style sync-framed compositors) one `?2026l` frame end where `(row, col)` remained unchanged, **or** (**#2**, purposeful `ncurses`/CLI redraws without `?2026`) one interval where the real cursor returned to a lower column than its previous column in row `r` (`cursor_col < last_col_in_row`) without changing `(row, col)` (or an idle beat tick when sleeping) — **never both `#1` and `#2` together**.
- **Cycle proof & 1D `(glyphs, interticks)` dictionary promotion:** Repeating `(glyph_i, interticks_i)` of period `K` (`2 <= K <= 128`) promotes into `GlyphTable` as `GlyphEntry.Spinner(SpinnerDef { glyphs, interticks, uniform_interticks })` (`UNIFORM` flag collapses uniform `interticks` to one varint; **no** `base_glyph`, **no** `deltas`, **no** `prefix_xor`). Placing or removing the spinner on the 2D screen uses standard self-inverse cell XOR (`old_glyph ^ spinner_gid`); steady-state spinning emits **0 spatial bytes** and **0 pen movements**.
- **Forward, reverse & frame seek:**
  - Current character is always direct 1D lookup **`glyphs[idx]`**.
  - Forward 1 tick: `if sub < interticks[idx] { sub += 1 } else { sub = 0; idx = (idx + 1) % K }`.
  - Reverse 1 tick: `if sub > 0 { sub -= 1 } else { idx = (idx + K - 1) % K; sub = interticks[idx] }`.
  - Frame seek: zero subbeat index required — starts cleanly at step `0` (`glyphs[0]`, or beat-aligned step on beat boundaries) with $O(1)$ array access.

## 5. Separate Zero-Timecode Extended Scrollback File (`FLTSB001`) & Unified Relational-Move Mutations

- **Separate file, never inside Zstd temporal blocks:** Full canonical scrollback buffers live in a separate `FLTSB001` file outside `FLTCHK01` Zstd blocks. They can be attached **at the start or at the end** of playback, are **always read from the top**, and carry **zero per-line timecodes** — the complete VT operation stream (`Scroll`, `Resize`, `ThaltSwitch`) rolls `scroll_top` automatically!
- **Monotonic longest-width / longest-row-count storage:** Each retained scrollback buffer stores **one single canonical copy** of every row, extended monotonically to the **longest observed width per line** and **longest observed number of rows** over the course of the recording (never duplicated per layout width, never shrunk by narrower views, never cleared on `ED3`).
- **Unbounded multi-scrollback buffer swaps (typically 2 full scrollbacks, no limit):** On `CSI 3 J` (`ED3`), inbound lines from the top are matched via informative row prefix hashes + ordered LCS against all retained scrollback buffers in memory:
  - **Match:** Reuse the matched buffer as the inbound XOR target, extend any wider line or appended rows, and emit `0x09 ThaltSwitch(prev ^ id)` if switching buffers.
  - **Hash / LCS fails** (e.g. expanded `Ctrl-O` transcript view): Cleanly populate a new full scrollback buffer (`thalt2`, `thalt3`, ...) while keeping all prior buffers untouched in memory.
- **Standardized relational moves + XOR everywhere (zero `\r`/`\r\n`, zero ellipsis tables):**
  - Both live primary/alt buffers AND scrollback layout-fitting mutation scripts (`0x08`) use the exact same two-cursor (`real_cursor` + `buffer_cursor` / `RecordingPen`) relational orthogonal moves (`0x80..=0xBF`, `0xF1`, `0xF2` `hdr ^ 0x40`) and self-inverse cell XORs — even when `\r` occurs mid-row in primary/logical output!
  - Truncated lines (whether ending in `"..."`, `"…)"`, or any other pattern) are identified naturally because the cells getting XORs are **printable characters** (not control codes); which characters get whiteout-taped to `NUL` (`old ^ 0 = old`) vs. which remainder gets 1-byte `0xF6 WIPE_TO_EOL` emerges automatically from comparing the actual scrollback buffer against the single reference complete scrollback history file, preserving full reversibility.
- **Unified terminal-owned & app-owned logical region capture + mouse/motion hinting:** Normalizing `[reg_top..=reg_bot]` + LCS prefix matching (`capture_normalized_scroll_region`) captures the logical reflow region identically whether the terminal owns scrollback (primary screen) or an app owns scrollback (alt-screen TUI viewport); rudimentary SGR mouse-wheel (`<64`/`<65`) and motion-tracking (`<32..`) monitoring (`parse_sgr_mouse_scroll_hint`) pinpoints the scrolled sub-region and direction (including wheel-up prepends of unseen earlier history) without full-screen scanning.
- **Standard VT primary + scrollback geometry (zero artificial screen slicing):** `[Primary Scrollback + Primary Screen]` is one continuous vertical strip of rows. Top-anchored scroll regions (`0..bottom`) scrolling above static bottom rows push displaced row-`0` lines naturally into unbounded primary scrollback without clamping, truncating, or disabling primary scrollback (never slice the primary buffer with Three-Zone / `chatline_floor` / `upward_reach` heuristics, and never lump primary bottom rows into the `?1049h` alternate buffer).
- **Viewport scroll & primary-buffer independence:** User scrollback position is strictly viewer state and completely independent of primary-buffer updates. Primary buffer writes, cursor moves, `ED2`, `ED3`, and `?2026h/l` frames must never bottom-pin (`PINNED_BOTTOM`), reset `scroll_offset`, or exit an active scrollback view; only explicit user navigation or input returns the viewport to live bottom.
- **Session-end recompression (`recompress_at_session_end`):** During live recording, `ScrollRecord.displaced_xor` is self-contained for instant live detach/rewind. When the session ends, FluiTTY recompresses the archive using the final full master scrollbacks (`FLTSB001`) as the reference source, replacing duplicated displaced scrollback rows with **`0 B`** (when identical to master) or tiny printable-XOR + whiteout + `0xF6 WIPE_TO_EOL` mutations of the master scrollbacks before Zstd Level 12 re-sealing.

## 6. Keyframes, Self-Contained Compressed Files & Anti-Regression Ratchets

- **Implicit all-`0` Frame 0 & zero-initialized new rows:**
  - At `t = 0` (start of File `0`), the initial screen is implicitly all `0` (`NUL`, `style = [0; 5]`) — **0 cell bytes** emitted for Frame 0.
  - Every newly scrolled-in or resized-in row initializes all cells to `0` (`NUL`), so first writes simply XOR directly onto `0` (`0 ^ char = char`).
- **Every compressed chunk file starts in a Full Keyframe (100% self-contained):**
  - File `0` opens on the all-`0` Full Keyframe (`t = 0`).
  - Every subsequent compressed chunk file (`file_index >= 1`) **starts with a Full Keyframe** of the current screen state and active `GlyphTable` entries (`run_bytes_since_last_kf = 0`), with zero cross-file `base` dependencies and zero spare-keyframe hacks.
- **Intra-file keyframe rule:**
  - Accumulate `run_bytes_since_last_kf` across delta beats since the file's opening keyframe or most recent intra-file keyframe.
  - Emit a new intra-file Full Keyframe **ONLY when `run_bytes_since_last_kf > new_kf_bytes`** (where `new_kf_bytes` is the encoded byte size of a Full Keyframe built strictly from the tracked non-zero cells, without scanning `0` cells), then reset `run_bytes_since_last_kf = 0` while preserving the beat's reversible step delta for continuous reverse stepping.
- **Transport connect (closest keyframe + draw-hold real-time catch-up + connectivity-rate XOR coalescing + dual-copy backfill) & 3 compression modes:**
  - **Transport connect (`prepare_transport_connect`):** Connecting to a live FluiTTY stream loads the **closest keyframe in the current 4-minute chunk**, **holds terminal draw** while fast-forwarding through the remaining beats up to real time, unholds draw for instant live interaction, and then **backfills** earlier chunks/history in the background while connected — keeping a synchronized **dual copy** on both the machine running the process and the connecting system (and on brief disconnect, `deliver_recording_since` delivers only the missing recording slice).
  - **Connectivity-rate live XOR coalescing + lossless idle-link backfill:** When a remote socket link is slower than `16 Hz` or congested, the local `fluitty` holder continues draining the PTY at full RAM speed into its local lossless recording while coalescing pending outbound live display updates via associative cell XOR (`(A ^ B) ^ (B ^ C) = A ^ C`, promoting to a Full Keyframe if net diff exceeds `new_kf_bytes`) at the exact rate the socket drains — giving zero bufferbloat lag on slow links, while background dual-copy backfill streams skipped intermediate beats and `FLTSB001` scrollback whenever idle link headroom opens up.
  - **Three compression modes (`CompressionMode`):**
    1. `.LiveZstd`: compress each sealed 4-minute (`64 KiB..256 KiB`) chunk with Zstd Level 12 (`window_log = 22`) while recording.
    2. `.DeferUntilFinal`: leave chunks uncompressed during live capture and compress at session end (`finish`).
    3. `.MenuRecompress`: leave uncompressed until an on-demand menu option or 3D-monitor web player export runs `recompress_at_session_end()` (deduplicating against the final master scrollbacks `FLTSB001` + Zstd Level 12).
  - **4-minute (`3,840`-beat) split law (`64 KiB..256 KiB` sweet spot):** `WINDOW_BEATS = 3,840`, `MIN_FILE_BYTES = 65,536`, `MAX_FILE_BYTES = 262,144`. Crossing a 4-minute mark with `< 64 KiB` keeps another window in the same file; `64..=256 KiB` splits cleanly at the 4-minute mark; mid-window `>= 256 KiB` splits immediately into multiple self-contained files within that window.
- **Incremental `KfDiffMap`:**
  - Maintains `diff[row_slot[row], col] ^= old_cell ^ new_cell` in $O(1)$ per genuine mutation, pruning zeroed entries immediately (`A -> B -> C -> D -> A` leaves `active_cells == 0`) and rotating `row_slot` in $O(\text{region\_rows})$ on vertical scroll.
- **`FLTIDX01` search bitmap:** Stores a `1-bit/row/active-beat` search bitmap + beat offset table.
- **Signed 3-byte (`i24`) 16-beat (`1.0 s`) PTY-vs-FluiTTY differential & ratio overlay:**
  - Every `16` beats (`1.0 s` at `16 Hz`), FluiTTY records one signed 3-byte little-endian `i24` differential (`[-8,388,608 .. +8,388,607]`):
    $$\Delta_{16} = \text{clamp}_{i24}(\text{pty\_bytes}_{16} - \text{fluitty\_bytes}_{16})$$
  - Positive `+\Delta_{16}` indicates bytes saved vs. raw PTY over those 16 beats; negative `-\Delta_{16}` immediately flags encoding bloat/regression.
  - Stored as a compact `3 B / 16-beat` `i24` table in `FLTCHK01` (`diff16_i24`), driving a toggleable live & playback overlay updating every `16` beats (`1.0 s`) with both **recent 16-beat deviation** and **cumulative session deviation** ($\sum \Delta_{16}$).
- **Hard ratchet invariants (never weaken or delete tests):**
  - `full_buffer_acquisitions == 0`
  - `cells_examined_beyond_mutated == 0` on ordinary writes, identical redraws, and opposite-corner writes
  - Primary density metric is **raw uncompressed bytes before Zstd**.

## 7. Permanent Anti-Regression Charter (Banned Anti-Patterns)

No future change or agent pass may EVER reintroduce any of the following:
1. **Periodic screen polling, full-buffer diffing, or grid cloning** on ordinary mutations (`full_buffer_acquisitions` MUST stay `0`).
2. **Dropping inline `?2026h`/`?2026l` sync holds (causes screen tearing), OR requiring/mutating `?2026h`/`?2026l` to trigger `ED2`/`ED3` buffer swaps or collapse mutations.**
3. **Emitting `0x00` nulls for false damage** (false damage outside spinners = do nothing, `0 B`).
4. **`\r`, `\r\n`, or `NextRowCol0` opcodes** in spatial, logical, or reflow streams (use orthogonal `0xF2` `hdr ^ 0x40` moves only).
5. **`0x13 SubBeat` containers, subbeat indices, subbeat timestamps, or floating-point math (`f32`/`f64`).**
6. **Multi-cell or named-animation ("Larson scanner") special cases, or internal XOR delta chains inside 1D spinner definitions** (all spinners are independent 1-cell `(glyphs, interticks)` dictionary objects).
7. **Forced non-zero initial Frame 0 keyframe headers, `50%` cascade bloat, cross-file `header.base` dependencies, or `Spare Keyframe M.1` hacks** (Frame 0 is `0`, intra-file KF iff `run_bytes > new_kf_bytes`, every compressed file starts in a Full Keyframe).
8. **Deleting, weakening, or bypassing any Section-20 invariant or telemetry ratchet test.**
9. **Debouncing the local viewer VT OR spamming the recording shim VT with intermediate drag-resize `SIGWINCH` bursts** (drag resizing MUST emit `0 B` of intermediate resize churn into the FluiTTY recording).

## 8. Dual-VT Live Behavioral Reflow, Single-Settle Shim Resize & Learned Truncation Backfill

> **STATUS: PARKED FUTURE DESIGN SPEC (`HARD HOLD` — DO NOT IMPLEMENT OR ALTER BASELINE RECORDING FORMAT UNTIL BASELINE RECORDER + PLAYER ARE VERIFIED LIVE AND SIGNED OFF BY USER).**

FluiTTY decouples **live local viewport responsiveness** from **authoritative recording density** by running two cooperating custom `blood/vt` instances (`Mux/Viewer VT` + `Shim/Recorder VT`) backed by the same dual-copy `FLTSB001` canonical reference scrollback:

1. **Zero Arbitrary Fixed Floor or Ceiling Geometry:**
   - Neither VT relies on a hardcoded `160x48` floor or ceiling. Any pane can start at `80x24`, `198x50`, `232x60`, or any user/window geometry and transition smoothly across experimental reflow modes (`native` Mode 1, `pin` Mode 2, `live-settle` Dual-VT Behavioral Reflow, and `mirror` multi-viewer projection).
2. **Un-Debounced `Mux/Viewer VT` (60+ Hz Zero-Cost Live Reflow During Drag):**
   - Re-projects on every mouse-drag pixel/column directly from unified `scrollback + visible` history (`blood/vt` paged history + local secondary `FLTSB001` master scrollback cache):
     - Pulls scrollback lines smoothly across physical row `0` (`row_continues(0)` intact) so no vertical dead gap ever opens above the bottom input region when growing taller or unwrapping wider.
     - Unwraps and rewraps soft-wrapped (`ROW_WRAP`) chains and indent-aligned prose continuations in real time, preserving hanging gutters (`min(gutter_cols, viewer_cols / 2)`) and clean copy-seam stripping.
     - Treats any cursor-containing region enclosed between full-width horizontal rules (`─`, `━`, `═`) as one atomic **Input/Editor Region** (every line inside wraps/unwraps as text with cursor-fold tracking and `(vis_row, vis_col) -> (src_row, src_col)` pointer/reticle projection — never misclassified as a status bar).
     - Applies bidirectional fill collapse/expansion **only** to true spatial chrome rows carrying a flush-right cluster separated by `>= 6` contiguous identical fill cells (`' '`, `'─'`, `'━'`, `'═'`, `'-'`, `'_'`).
     - Any truncatable line whose wider canonical tail has **already** been backfilled in `FLTSB001` reveals and re-truncates **immediately at 60 Hz** using its learned truncation suffix glyph.
3. **Debounced `Shim/Recorder VT` (Single Refresh on Drag Settle -> `0 B` Drag Bloat):**
   - While the user is actively dragging a divider or window edge, the `Shim/Recorder VT` receives **zero** `TIOCSWINSZ` / `SIGWINCH` events and emits **`0 B`** of resize churn while the running program keeps working undisturbed in the background.
   - Once the resize settles, the `Shim/Recorder VT` applies **one** `TIOCSWINSZ` to the settled `(rows, cols)`, triggering **one** native application redraw (and matching `blood/vt`'s deterministic reflow state on `FluittyRecorder`'s authoritative grid so post-resize XORs never desync).
4. **Empirical LCS-Learned Truncation Suffix Glyphs & Temporal Master-Scrollback Backfill:**
   - When a wider post-settle redraw aligns via prefix/suffix LCS against a previously narrower `CanonicalSbRow` in `FLTSB001` (`prefix` matches `>= 8` printable cells, wider row extends further, narrow row ended with `1..=8` unmatched printable cells such as `"..."`, `"...)"`, or `"…"`):
     - FluiTTY observes the recurring unmatched suffix across `>= 2` distinct truncated lines (zero harness-specific rules), interns that cell sequence into a fixed non-Unicode `GlyphTable` slot (`GlyphEntry.TruncSuffix`), tags the `CanonicalSbRow` with `trunc_glyph`, and **backfills** `CanonicalSbRow.cells` in-place to the newly revealed longer canonical length (still **zero timecodes** in `FLTSB001`).
     - Narrow layout mutations encode the learned suffix as **one** fixed-slot wire glyph XOR + `0xF6 WIPE_TO_EOL` (`2..3 B` raw instead of `4..20 B` of individual ellipsis characters).
     - Temporally, once a wider width has been observed at any point in the session, `FLTSB001` retains those backfilled canonical line lengths permanently — so subsequent narrow/widen drags react at 60 Hz with zero debounce lag on backfilled history, and **saved recordings automatically play back with fully scalable fonts and arbitrary viewer widths up to the widest width observed over the session**.

## 9. Mandatory Recorder & Renderer Change-Gate Rule

> **HARD ENGINEERING GATE — NO EXCEPTIONS:**
> Before modifying **any** code in `blood/fluitty/`, `blood/vt/rec_sink.blood`, or Behavioral Reflow / player projection (`blood/receiver/`, `blood/screen/`, `src/console/mux_display_mode.*`), the author or agent **MUST** complete all three steps below **in writing first**:

1. **Full Spec-to-Code Audit:** Audit every section of `blood/fluitty/SPEC.md` (`§1..§9`) line-by-line against the live implementation and update `blood/fluitty/AUDIT-AND-FEATURES.md` with exact file/line verification and any discrepancy found.
2. **Cell-by-Cell, Byte-by-Byte, Memory-Structure-by-Memory-Structure Feature Delta Entry:** Append or update the feature's entry in `blood/fluitty/AUDIT-AND-FEATURES.md` specifying:
   - Exact cell transitions and wire opcode byte sequences before vs. after (proving zero flattening of existing encoding mechanisms).
   - Exact struct definitions, field types, alignment/byte sizes, ownership/lifetimes, and how each structure is mutated in memory.
   - Expected worst-case and typical RAM usage (bytes per cell, per row, per `10,000`-row scrollback, and per pane).
   - Exact list of files and functions involved.
3. **Post-Change Anti-Regression Ratchet Proof:** Run `blood check && blood lint && blood test` and verify every `T1..T14`+ telemetry ratchet passes with `full_buffer_acquisitions == 0`, `cells_examined_beyond_mutated == 0`, `100%` execution-order forward/reverse XOR fidelity, and equal or strictly smaller `raw_uncompressed_bytes` (before Zstd).

---

## 10. Signed 3-Byte 16-Beat Differential & Compositor Floating Diagnostic Window

### 10.1 Capture-Side Differential (`3` Bytes / `16` Beats = `1,000 ms`)
- Every `16` beats (`1,000 ms` at `16 Hz`, `62.5 ms/beat`), the recorder emits one signed 3-byte two's-complement little-endian integer (`i24`, `[-8,388,608 .. +8,388,607]` = `±8 MiB/s` = `±512 KiB / 62.5 ms`):
  `diff_i24 = clamp_i24(pty_bytes - raw_pre_zstd_recorded_bytes)`.

### 10.2 Compositor-Only Floating Diagnostic Window (`1s`, `1m`, `Tot` + Zero-Center Bipolar Rate-of-Change Delta Gauge)
- Rendered **exclusively in the compositor overlay layer** inside a floating window (`0 B` impact on VT buffers, pane layout, or recording bytes; visible by default during testing and toggleable via `r` / `[×]`):
  1. **Rows 0–2 (`1s`, `1m`, `Tot`):** Two-decimal-place `fluitty / pty` ratio to the left of exact integer `fluitty / pty` byte counts, delayed by `1` second (`16` beats) and linearly interpolated at `60fps` (`1/60th` delta per frame).
  2. **Row 3 — Zero-Center Bipolar Rate-of-Change Delta Gauge (Bipolar Differential Velocity Meter):**
     - **Geometry & Resolution:** `12`-character-wide zero-center bipolar indicator providing `±48` sub-cell steps (`6` character cells per side at `1/8`-block increments).
     - **Polarity & State Representation:**
       - **Center (`0` steps / empty bar):** Steady, unchanging differential rate across consecutive `1`-second intervals (`d_curr == d_prev`), regardless of absolute compression or expansion ratio.
       - **Left Half (Green, `-1` to `-48` steps):** Positive efficiency acceleration (`d_curr > d_prev`: net byte reduction is increasing, or net byte expansion is decreasing, relative to the prior interval).
       - **Right Half (Red, `+1` to `+48` steps):** Negative efficiency acceleration (`d_curr < d_prev`: net byte expansion is increasing, or net byte reduction is decreasing, relative to the prior interval).
       - **Clamp Pegging:** Pegs solid `-48` green on `+MAX_I24` (`+8,388,607`) and solid `+48` red on `MIN_I24` (`-8,388,608`).
     - **Scale Curve:** Binary octave scale (`2^block`) where each whole character block (`8` sub-cell steps) represents a `2×` shift in differential rate, spanning `1×` at center to `64×` at full `6`-block (`48`-step) deflection (`2^(n/8)` ≈ `9.05%` per sub-cell step).
     - **Sampling & 1-Second Delayed Interpolation:** Ingests one signed `i24` differential sample every `16` beats (`1,000 ms`), computes the sample-to-sample derivative against the immediately preceding `1`-second capture, and delays display output by `1` second so both boundary endpoints of the active interval are known for `60fps` linear interpolation (`1/60th` of delta per frame).
