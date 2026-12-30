# Pinot Transport & Recording Specification (Format v8)

> **Status:** Authoritative implementation specification for `PINOT002` v8, `PNCH008` chunks, and `PNSTRM02` live wire streaming.
>
> This single document replaces all earlier draft, proposal, and intermediate format notes.

## 1. Overview & Design Goals

Pinot is a lossless, reversible terminal transport, recording, and playback format shared by Backmux and `crates/libth`. It stores two complementary views inside a single synchronized stream:

1. **Secondary buffer (`?1049h` full-screen TUIs and bottom spatial widget bands):** Two fixed spatial grids (`KF` and Secondary `CURR`), reversible cell-by-cell XOR transitions, orthogonal relational cursor moves (`0xF2`), `16 Hz` beats × `16` sub-beats (`256 Hz` max FPS), and a two-keyframe windowed fixed-slot glyph table.
2. **Primary buffer (`ED 3` 1D Carry-EOL scrollback and `thalt` alternate primary views):** Soft-wrap-preserving 1D logical lines (`PNLG`), a reversible undo arena (`PNUN`), self-inverse resize reflow (`0x08` with `0xF3` canonical tail conceal/reveal), and resident alternate primary `thalt` buffers (`PNTH` / self-inverse `ThaltSwitch` `[0x09][prev ^ next]`).

Key invariants:
- **Zero-cost silence (`0 B`):** Idle beats emit no records, no filler bytes, and no recurring background work.
- **Never mutate live PTY output:** Capture observes bytes emitted to the terminal without rewriting, stripping, or masking terminal output.
- **Lossless and directly reversible:** Both forward replay and backward rewind apply the same self-inverse cell XOR and undo operations.
- **No required Pinot sidecars.** No `.skey`, `.ekey`, or `.sidecar` files are written alongside chunks.

### Optional effects recording

Backmux can record the display's FluiTTY scene in a sibling `<id>.fbeh`. This opt-in stream has its own FBEH v1 framing, simulation clock, source revisions and checkpoint index. It adds zero bytes to Pinot and requires no libth codec, search, copy, selection or terminal wire changes. A missing or incompatible track leaves the terminal playable. See the [record and HTTP contracts](fluitty/integration.md#behavioral-recording-and-playback) for the origin, ordered inputs, seek and failure behavior.

A 100×30 blizzard with 32 one-cell edits produced 95,430,907 bytes on the earlier Linux probe. The sparse macOS regression wrote a 3,413,196-byte initial stream with the unified engine and added 32,906 bytes including progress, for 3,446,102 bytes total.

---

## 2. Timing Model: `16 Hz` Beats & Unindexed Ordered Sub-Beats

All timestamps use exact integer nanosecond ratios (no floating-point accumulation):

| Unit | Rate | Duration | Representation |
|---|---:|---:|---|
| Beat | `16 Hz` | `62.5 ms` (`62,500,000 ns`) | Deepest indexed unit (`beat = elapsed_ns / 62,500,000`) |
| Sub-beat | Unindexed | Smoothed across `62.5 ms` | Ordered `SubBeatEntry` list paced at playback refresh rate |
| Block (`PNK2`) | `1 / 15 s` | `15 s` (`240` beats) | `block_index = beat / 240` |
| Chunk window | `1 / 240 s` | `4 min` (`3,840` beats) | `window = beat / 3840` |

### Unindexed Sub-Beats (`0x13`)
Beats are the deepest indexed unit. Each `SubBeatEntry` inside `BeatOp::SubBeat` (`0x13`) stores zero `subtick` index byte:
- `[0x13][varint(count)]` followed by `count` ordered entries `[varint((payload.len() << 1) | is_run)][payload]`.
- `is_run` marks a progressive contiguous glyph run (`a -> ab -> abc`) so it costs one XOR packet while still unwinding glyph-by-glyph.
- During playback (`< 8×`), all `N` ordered steps inside a beat yield `P = N + 1` evenly spaced pictures smoothed continuously across `62.5 ms` (`k = floor(rem_ns * P / BEAT_NS)`) at the target display's refresh rate, caching each beat's end state to avoid per-frame keyframe rebuilds.

### `0 B`-Steady-State Per-Cell Behavioral Spinner Glyphs (`twiddle()`, Braille Loops & Larson Scanners)
Unthrottled console spinners such as FreeBSD's `twiddle()` can emit at `~5,400 FPS` (~338 writes per `62.5 ms` beat) in memory, while 64-symbol Braille loops and multi-cell bouncing Larson scanners cycle across multiple beats. Pinot detects repeating loops **strictly per cell** and non-invasively using a lazy `256 × 32-bit` per-cell ring buffer (`1 KiB` allocated only when a non-alphanumeric cell suffers a **second actual Cell-XOR damage transition on the same row** with the same style and a distinct non-alphanumeric grapheme):
- **Non-invasive evidence gathering:** Until a cell reaches 256 actual-damage transitions and passes back-to-back glyph-only repeat matching (`128..=2`), the existing recording stream runs completely untouched. Any cursor departure from the row evaluates already-full (`>= 256`) rings and abandons incomplete candidates; alphanumeric counters/letters are rejected immediately.
- **Strict fake-damage dwell preservation:** Overwriting a cell with an identical glyph and style produces zero Cell-XOR damage and is skipped as usual — it never pushes to the ring, never manufactures animation frames, and never resets observed dwell timestamps.
- **`16 Hz` beat-boundary timing from monotonic start:** Each cell tracks transitions strictly on monotonic-start `16 Hz` beat boundaries (`beat * 62.5 ms`). When a cell mutates at most once inside a beat (`M == 1`), its duration uses the exact measured monotonic dwell between actual-damage beats. When that *same cell* mutates `M > 1` times inside a single beat, spacing those `M` transitions evenly across the beat is strictly an **order-preserving estimate** — it cannot mathematically recover lost kernel write timestamps.
- **32-bit slot packing & wire format:** Each ring slot packs `(pack_dt_us(dt_us) << 16) | old_gid` (`(shift << 13) | mantissa`, `1 µs` exact up to `8,191 µs`, scaling up to `~134.2 s`). Promoted definitions live in fixed slots of the 2-keyframe `GlyphTable` (`id >= 96`) as `"\x1f{phase_us}:{dt_part}:{frame_0}\x1f...\x1f{frame_{K-1}}"` (`2 <= K <= 128`), where `dt_part` is either one uniform integer or `K` comma-separated microsecond dwells, rotated so `frames[0]` begins at the cell's initial glyph when present in the cycle.
- **Steady state (`0 B`):** While a cell keeps matching its cycle (including silent resting holds and fake-damage redraws), `L_GLYPH` stays pinned to `spinner_id` and emits `0 B` across subsequent beats, resolved via exact `u128` cumulative-µs lookup from continuous playback time `elapsed_ns`.
- **Disruption / stall:** A non-matching overwrite, style change, erase, resize, or silent beat past the expected dwell plus commit tolerance emits a single normal `Cell-XOR` retiring `L_GLYPH` back to the static disrupting/resting glyph.
- **Full slow-motion fidelity:** Playing back at `1/128×`–`1/1024×` reveals every captured revolution smoothly forward and reverse without bloating wire or disk transport.

### Playback Modes
- **Smooth playback (`1/128× .. 64×`):** Advances continuously up to display refresh / `240–256 Hz` (`MUX_PLAY_FRAME_MS = 4 ms`, `250 Hz` compositor cadence bypassing the `16 ms` live output throttle while actively playing).
- **Seek / scrub / high-speed (`128× .. 1024×`):** Wraps viewport updates in DEC Mode `?2026h ... ?2026l` synchronized output so jumping anywhere across a recording renders atomically without showing intermediate frames.

---

## 3. Secondary Buffer (`?1049h` & Spatial Widget Band)

### Cell Encoding & False Damage
- **Printed space (`' '`):** Interned as `L_GLYPH = 1` (wire value **`32`**).
- **Unwritten / erased cell:** Stored as **`0`** (null). Printed spaces and erased nulls remain distinct.
- **False damage:** Writing an identical cell (same glyph ID, colors, attributes, underline color, and hyperlink ID) emits **`0 B`** (no-op) and does not mark the cell dirty.
- **Colors:** `0` = default, `1..=256` = indexed 0..255, `257 + 0xRRGGBB` = exact 24-bit TrueColor (never folded or approximated).

### Spatial Delta Opcodes
- **Orthogonal relational cursor moves (`0xF2`):** Encodes `Up`, `Down`, `Left`, or `Right` relative steps (`dir` 2 bits + distance), never non-reversible absolute jumps.
- **Extended skip (`0xF1`):** 16-bit cell skip (`u16 LE`).
- **Short skip (`0x80..=0xBF`):** `1..=64` unchanged cells.
- **Self-inverse Cell-XOR:** XORing a delta onto `prev` produces `curr`; XORing the exact same delta onto `curr` restores `prev`.
- **Spatial rotation (`0xF4`):** Bijective circular row rotation `[top..=bot]` by signed `k` followed by a residual self-inverse XOR payload.

### Two-Buffer Cascade (`KF` + Secondary `CURR`)
Each recorder/receiver maintains two spatial grids:
- **`spatial_kf` (`KF`):** Snapshot of the active Full Keyframe (`M.0`).
- **`spatial_curr` (`CURR`):** Latest committed screen state.

On each changed beat:
1. Compute `direct = RLE(KF ^ CURR)` (using `0`-RLE Diff).
2. Track `stream`, the cumulative byte size of `LIVE_STEP` transitions emitted since the last Diff/Keyframe anchor.
3. **Promotion rule (`> 50%`):** If `2 * direct.len() > kf_rle.len()` (or on geometry/alt-screen barrier), promote this beat to a new **Full Keyframe `M.0`**.
4. **Diff anchor rule:** Otherwise, if `direct.len() < stream`, clear `LIVE_STEP` and store `diff_from_kf = direct` on this beat.
5. **Reversible step preservation:** **Every** Diff and Keyframe beat retains its reversible step and sub-beat `ops` (`SpatialXor`, `SpatialRotate`, `SubBeat`) so stepping backward or forward works cleanly from any beat without dropping intra-beat motion.

### Two-Keyframe Windowed Fixed-Slot Glyph Array
- ASCII printable characters (`0x20..=0x7E`) map statically to `L_GLYPH = 1..=95`.
- Non-ASCII grapheme clusters live in fixed slots `slot = 0, 1, 2, ...` (`L_GLYPH = 96 + slot`).
- **Alive slots are never renumbered.** An empty string `""` denotes a freed (`0`) slot.
- At **Full Keyframe `M.0`**, keep every slot that was:
  1. present on `KF (M-1).0`,
  2. seen anywhere in `((M-1).0 .. M.0)`, or
  3. present on `KF M.0`.
- Only slots unused across the entire two-keyframe span `[(M-1).0 .. M.0]` are freed (`""`).
- **Spare Keyframes (`M.1`, `M.2`, ...)** never free any slots and leave `spatial_kf` anchored to `M.0`.

---

## 4. Primary Buffer (`ED 3` 1D Carry-EOL & `thalt`)

Primary console output uses the same `16 Hz` beat clock, `PNCH008` chunk alignment, and `PNUN` undo arena:
- **1D Carry-EOL scrollback (`PNLG`):** Logical lines store unwrapped text, `StyleSpan` runs, `hard_newline`, and optional concealed resize tail metadata.
- **Self-inverse reflow (`0x08` `LogicalReflow`):** Reuses `0x80..=0xBF` short skips and `0xF1` extended skips so unchanged styled text carries forward at zero span bytes. Opcodes `0xF3` (`OP_CANONICAL_CUT`), `0xF5` (`OP_CANONICAL_EXTEND`), and `0xF6` (`OP_TAIL_META`) conceal and restore truncated tails reversibly across terminal width changes.
- **Alternate primary views (`thalt` / `PNTH`):** Up to 16 resident primary histories in live RAM (LRU-evicted without losing archived rewind fidelity). Switching emits self-inverse `BeatOp::ThaltSwitch { delta: prev ^ next }` (`0x09`) and `UndoEntry::ThaltSwitch` (`0x06`).
- **Compact closed line (`0x42`):** A single completed plain logical line (`spatial_h == 0`, `base_kf_major <= 1`, `undo_arena_offset == 1`, default cursor) encodes in 3 bytes plus varint head/tail.

### Native scrollback and retrieval

The console presents recorded history, a bounded ring of displaced primary rows and the published grid as a single document. The ring retains up to 32,768 rows or 32 MiB of glyph and style payload. It clips and pads captured rows. The worker reflows recorded logical lines. A held clear or synchronized repaint publishes the replacement and grid together. A selection pins its pressed cells and ring, preserving row continuations across page joins and live updates. Clipboard reads resume on page completion before sending one OSC 52 payload.

Attaching a local program with a recording starts a background tail request at the first known pane size. On the first wheel step a matching ready page supplies the frame immediately, including when the live ring is empty. Pending work retains its wake descriptor. Synchronized output defers publication. A ring that covers the first step can serve it directly. When the ring and archive need joining, the worker matches at most the ring's candidate suffix against an immutable snapshot. Text alone cannot disambiguate every repeated sequence. The console uses the longest verified suffix and accounts for ring evictions during the request. The worker owns the player, tail and row index. Wheel steps within eight viewport heights coalesce behind the current page request. A new layout or more distant jump cancels it. The console polls the nonblocking wake pipe and keeps the previous frame until the requested cells are available. See the [C interface and ownership rules](../crates/libth/SPEC.md).

Local chunk filenames and file metadata supply time and byte ranges. A linked stream supplies an eight-byte length and 48-byte header per range. A request decodes the target window and required anchors, edits and picture context. Missing chunks retain Format 8 recovery. The worker caches six decoded chunks and twelve rendered pages, including the join and up to two pages on either side of the viewport. Home starts at the oldest window. As the reader moves from either end, measured wraps replace the provisional one-row height of untouched logical lines. The scroll thumb can adjust accordingly. The prefix index is reusable up to the earliest changed line. Full exports, exact synchronous counts and complete history searches can require the entire requested history.

The attach and cancellation tests enforce **≤500 µs normally and ≤1000 µs with C sanitizers** (previously <5 ms). The first interval starts immediately before wheel dispatch after the worker signals readiness and ends after the first blit, row checks and archive counters. The second starts inside an outstanding read, just before cancellation or teardown, and ends on return from worker free, linked cache free or leave. Worker startup, waiting for readiness, stream closure and the final drain are outside these intervals.

The [attach regression](../tests/scroll_prewarm_test.h) uses 16 small sealed chunks. Before prewarming the first wheel had to start retrieval. Preparing a full neighborhood at attach initially decoded three chunks without a ring and four with two live rows. Preparing the first step alone reduced both to one chunk and 129 B on macOS. With the worker ready, input through blit took 14 µs and 45 µs respectively with zero further chunk reads. The first hit starts normal prefetch. A required anchor or older edit can increase the initial window.

#### Native playback

Embedded and standalone Record Manager use the same full-screen image registration. In-pane playback registers a private image only in that pane. The console keeps the last picture while its local loader seeks. A run selection requests its opening timestamp and an in-pane open requests the tail. The window accounts for every requested frame and the playback height. [The reader contract](../crates/libth/SPEC.md#playback-and-search) describes readiness, refresh and cancellation. An alternate-screen resize without repaint preserves overlapping recorded cells and clears the wide-lead flag at a clipped right edge. This change cannot recover blank pictures already recorded.

#### Closing a scrollback view

Leaving a local view cancels the request and can park the worker with its published pages. A linked view can reuse an idle stream. Leaving during a linked read discards that stream because a partially consumed reply cannot be reused. The worker owns the stream through `th_scroll_new_owned`. A nonblocking cancellation pipe wakes the same poll that waits up to ten seconds for a helper reply. Cancellation takes priority if both descriptors are ready. The worker closes the stream after the last callback. Pane teardown returns without joining the worker. An independent monitor joins it after cleanup. Hosts that lend a callback context through `th_scroll_new` must retain it through the blocking shutdown barrier `th_scroll_drain`. See the [lifetime rules](../crates/libth/SPEC.md#cancellation-and-ownership).

The [C regressions](../tests/scroll_cancel_io_test.h) synchronize on entry into the size callback or the linked transport read. The previous Linux review measured 300.228 ms inside cancel and free for a 300 ms callback. A macOS arm64 run measured 1 µs for the same calls and 301.556 ms including the separate drain. With a silent linked helper pipe, a later run measured 1 µs to free the cache and 49 µs through drain. With C sanitizers these were 14 µs and 167 µs. The tests require prompt closure of the linked stream with the reply writer still open and zero change in descriptor and thread counts after shutdown.

#### Locality measurements

The libth test `localized_scrollback_visits_only_requested_chunks` compares the eager reader with a window for the same 24 × 128 ASCII cells. The fixture doubles unrelated sealed history while retaining the requested bytes. One macOS arm64 debug run gave the following results. CPU time varies by run. Allocations and copies cover the instrumented buffers, excluding allocator and codec internals.

| Reader | Chunks decoded / available | Read B | Zstd output B | Records | Lines indexed | Copied B | Allocated B | Allocations | CPU ms |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Eager | 16 / 16 | 2,621,283 | 3,334,060 | 256 | 25,600 | 3,279,872 | 9,510,687 | 25,635 | 29.77 |
| Window | 2 / 16 | 327,777 | 416,778 | 32 | 3,200 | 412,672 | 1,253,499 | 3,207 | 5.20 |
| Eager | 32 / 32 | 5,243,730 | 6,668,284 | 512 | 51,200 | 6,556,672 | 18,948,958 | 51,267 | 56.03 |
| Window | 2 / 32 | 327,712 | 416,778 | 32 | 3,200 | 412,672 | 1,253,434 | 3,207 | 5.29 |

The adjacent page required zero further reads, decompression or indexing. A one-line append read 202 bytes and indexed two lines. A half-width reflow read zero bytes. A three-beat search and a middle playback seek each decoded two chunks. With 300 ms injected on the worker, the longest timed consumer call was 13.04 µs. The [console test](../tests/scroll_async_test.h) separately requires under 5 ms per call through entry, wheel, blit, completion and resize. The same 300 ms delay produced maxima of 146 µs normally and 329 µs with C sanitizers. The [clipboard test](../tests/scroll_copy_async_test.h) compares OSC 52 bytes across 16 sealed chunks, the ring and the primary screen during live output.

---

## 5. Binary Format v8 (`PINOT002` v8 & `PNCH008`)

### Standalone Archive (`PINOT002` v8)
- Magic + version: `"PINOT002"` followed by `version = 8` (`0x08`).
- `KeyframeHeader` fields: `kf_major` (varint), `kf_minor` (varint), `logical_line_head`, `logical_tail_bytes`, `undo_arena_offset`, `active_thalt`, `term_rows` (u16 LE), `term_cols` (u16 LE), `spatial_h` (u16 LE), `spatial_flags` (u8), `mouse_mode` (u8), `spatial_snapshot`.
- `Differential` fields: `base_kf_major` (varint), `logical_line_head`, `logical_tail_bytes`, `undo_arena_offset`, `spatial_w` (u16 LE), `spatial_h` (u16 LE), `spatial_flags` (u8), `diff_from_kf`.
- Record flags: `KEYFRAME (1<<0)`, `DIFFERENTIAL (1<<1)`, `HAS_GLYPHS (1<<2)`, `HAS_MOUSE_MODE (1<<3)`, `IS_RESIZE_BARRIER (1<<4)`, `IS_ALT_BARRIER (1<<5)`, `SPARE_KEYFRAME (1<<6)`, `LIVE_STEP (1<<7)`.
- Portable exports (`th_play_archive_fd`) default to Zstd compression (`Codec::Zstd`).

### Chunk Files (`PNCH008`) — `3,840`-Beat Grid & `> 64 KiB` to `~256 KiB` Sweet Spot
Chunk files are named `<index>_<start_ns_hex>` inside `<session_16hex>/`, aligned strictly to exact **`3,840`-beat (`4`-minute)** multiples on the absolute session grid (`beat / 3840`, `beat % 3840`).

Header (48 bytes):
- `0..7`: `"PNCH008"`
- `7`: flags (`1 << 0` = `FLAG_KF_NEWCOMERS`, `1 << 1` = `FLAG_CHUNK_ZSTD`)
- `8..16`: `rows`, `cols`, `inherited`, `active_thalt` (u16 LE each)
- `16..40`: `session`, `ns`, `window` (`ns / BEAT_NS / 3840`) (u64 LE each)
- `40..48`: `index`, `base` (u32 LE each)

Rotation and split rules (targeting the **`> 64 KiB` to `~256 KiB`** Zstd compression sweet spot):
1. **Under `3.5 min` (`beat % 3840 < 3360`) and `>= 256 KiB` (`SPLIT_BYTES`):** Split immediately. The next chunk runs only the **remainder** of that `3,840`-beat window.
   - *Example:* Chunk 0 hits `256 KiB` at **`3:00` (`beat 2880`)** → splits at `3:00`. Chunk 1 starts at `3:00` and runs the remaining **`1:00`** to close at **`4:00` (`beat 3840`)**.
2. **At or past `3.5 min` (`beat % 3840 >= 3360`):** **Let it ride** to the `3,840`-beat boundary regardless of size (no `288 KiB` cap).
3. **At a `3,840`-beat boundary with `< 64 KiB` (`MIN_ROTATE_BYTES`):** Keep appending across the boundary with **no spare keyframe** until the file reaches `>= 64 KiB` on a `3,840`-beat multiple.
4. **Open vs sealed chunks:**
   - While open/active, frames append raw (`FLAG_CHUNK_ZSTD == 0`) so live tailing (`tail.rs`) and crash recovery work at beat granularity.
   - On close (`rotate_before`, `split_after`, or `seal()`), the frame body is compressed with Zstd level 12 (`FLAG_CHUNK_ZSTD` set when smaller), followed by an **uncompressed** `PNBM` bitmap footer (`[0x00][bitmap][bitmap_len: u16 LE]["PNBM"]`), written atomically via temp file + `fsync` + `rename`.

### Spare Keyframes (`key M.1`, `key M.2`, ...)
- Full Keyframes are numbered `M.0` (`kf_major = M`, `kf_minor = 0`).
- When a chunk closes with size `>= 64 KiB` and **contains no keyframe**, its final beat is promoted in place to a **Spare Keyframe `M.1`** (then `M.2`, ... if consecutive chunks also lack full keyframes) with `KEYFRAME | SPARE_KEYFRAME`, preserving all reversible `ops` intact and freeing **zero** glyph slots.
- A chunk that already contains a keyframe writes no extra beat.
- An under-`64 KiB` chunk never receives a spare keyframe.

### Zero-Sidecar Gap Handling & Recovery
- No `.skey`, `.ekey`, or `.sidecar` files exist.
- **Missing chunk gap:** Seeking into an absent beat range holds the last surviving beat prior to the gap and reads as idle.
- **Lost `KF k.0` recovery:** If the chunk holding `KF k.0` is deleted, `recover.rs` searches forward across contiguous surviving chunks for a Spare Keyframe `key k.m` or consecutive Full Keyframe `KF (k+1).0` (whose 2-KF fixed-slot glyph table covers all of `k.*`). It steps backward through reversible `ops` to reconstruct the first surviving frame in memory. Whenever a surviving non-`LIVE_STEP` direct Diff `D_t` with `base_kf_major == k` exists, `KF_{k.0} = Screen(t) ^ D_t` recovers `KF k.0` cleanly and rebases diffs in memory.
- **Player anchor rule:** Direct `diff_from_kf` anchors are only applied against their matching Full Keyframe `M.0` (`!SPARE_KEYFRAME && base_kf_major == kf_major && kf_minor == 0`). Against a Spare Keyframe, playback steps directly through retained reversible `ops`.

---

## 6. Live Wire Streaming (`PNSTRM02`)

- **Initial catch-up:** A late-joining client downloads existing sealed Zstd chunks starting from chunk 0 and plays forward at **`1024×` with `1/16 s` IdleSkip** to catch up to real time.
- **Pure live transitions:** After `t = 0`, the live wire never sends full keyframes or direct `diff_from_kf` anchors — only compact `LIVE_STEP` transitions (keeping wire bandwidth minimal and burst-free even when local storage promotes a Full Keyframe).
- **Deterministic dual-side spooling:** Both sender (`ChunkWriter`) and receiver (`chunks::relay::Receiver`) execute identical cascade, `key M.m` spare-keyframe, `3,840`-beat alignment, and Zstd seal rules so source and destination archives match bit-for-bit.
- **Wire framing:** `WireFrame::Sidecar` (`0x09`) is removed.

---

## 7. Playback Controls & Speeds

| Control | Range / Behavior |
|---|---|
| `Prefix + ,` (`Ctrl-Space ,`) | Enter playback **rewinding immediately at `-8×`** (pauses at `00:00:00:00`). |
| `Prefix + f` (`Ctrl-Space f`) | Open playback **paused** in search. |
| `,` / `.` (and `◀◀` / `▶▶`) | Shuttle steps from pause at **`1/4×`**, stepping **`1/4× .. 1024×`** (pauses below `1/4×`). Paused at `start` + `,` wraps to `end` at `-1/4×`; paused at `end` + `.` wraps to `start` at `+1/4×`. |
| Jog / `Left` / `Right` | Fine geometric steps **`1/128× .. 1024×`** (through pause). |
| `Space` | Toggle pause / `+1×` forward (wraps from `end` to `start`). |
| `?` | Jump to `-8×` rewind (wrapping from `start` to `end`). |
| `Home` / `End` | Pause at start / end of the recording. |
| `Up` / `Down` | Pause one bar column earlier / later. |
| `Esc` / `Enter` / `q` | Return to the live pane. |
