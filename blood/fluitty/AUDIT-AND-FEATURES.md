# FluiTTY Forensic Spec-to-Code Audit & Byte/Memory Feature Delta Ledger

> Governed by `blood/fluitty/SPEC.md §9` (Mandatory Recorder & Renderer Change-Gate Rule).
> Every change to `blood/fluitty/`, `blood/vt/rec_sink.blood`, or Behavioral Reflow rendering requires a verified 1:1 Spec-to-Code audit and a cell-by-cell, byte-by-byte, memory-structure-by-memory-structure ledger entry here **before** production code is modified.

---

## Part I — Forensic Spec-to-Code Audit (`2027-01-01` Baseline)

### 1. Verified 1:1 Traceability Matrix (`SPEC.md §1..§7` vs. Live Code)

| Spec Section & Invariant | Live Implementation (`file:lines`) | Status |
| --- | --- | --- |
| **§1.1** `blood/vt` inline mutation & structural event sink (`full_buffer_acquisitions == 0`) | `blood/vt/rec_sink.blood:1-180`, `blood/vt/ops.blood`, `blood/fluitty/src/recorder.blood:350-463` | **Verified 1:1** (`T1..T14` assert `full_buffer_acquisitions == 0`) |
| **§1.2** Character-level 7-plane false damage suppression (`0 B`, `0` pen moves) | `blood/vt/rec_sink.blood:96-148`, `blood/fluitty/src/recorder.blood:123-132`, `types.blood:71-130` | **Verified 1:1** (`100,000` identical + `1` change = `4 B` raw, `0` extra cells examined) |
| **§1.3** Dual cursors (`true_cursor` in `vt.Terminal` vs. `RecordingPen`) & banned `\r`/`\r\n` | `blood/fluitty/src/rle_pen.blood:83-228`, `logical_reflow.blood:1-95` | **Verified 1:1** (all moves use `0x80..=0xBF`, `0xF1`, or `0xF2` `hdr ^ 0x40`) |
| **§1.4** Self-inverse `old_cell XOR new_cell` & exact `A->B->C->D->A` execution order | `blood/fluitty/src/rle_pen.blood:183-270`, `recorder.blood:123-189` | **Verified 1:1** (sub-step order preserved; `KfDiffMap` prunes back to `0`) |
| **§1.5** `16 Hz` beats (`62,500,000 ns`), `0 B` silence, zero `0x13` subbeats, zero floats (`f32`/`f64`) | `blood/fluitty/src/types.blood:7-13, 396-419`, `recorder.blood:488-548` | **Verified 1:1** (`cycle(k) = (k * cycles_per_beat) / N`, `0` floats in package) |
| **§2** Inline `?2026h/l` `SyncHold` preserved (`0 B` on no-op block); single-opcode `ED2` / `ED3` buffer swaps | `blood/fluitty/src/recorder.blood:116-121, 196-308, 418-432`, `chunk_io.blood:71-125`, `logical_thalt.blood:70-76` | **Verified in code** (see **Finding F1** for stale doc comment at `recorder.blood:6`) |
| **§3** `NUL` (`0x00`) vs. `' '` (`0x20`), typewriter whiteout tape (`'X' ^ 0 = 'X'`), `0xF6 WIPE_TO_EOL`, `0x00..=0xFF` opcodes | `blood/fluitty/src/types.blood:20-69`, `rle_pen.blood:183-477`, `logical_thalt.blood:288-370` | **Partial wire gap** — see **Findings F2 & F3** (`0xF5` dictionary bytes & `decode_chunk_raw_body`) |
| **§4** Per-cell `(xor_delta, zero_count)` spinner ring (`256` entries, period `2..=128`, Ink false-damage survival, `0 B` steady state) | `blood/fluitty/src/spinner.blood:1-368`, `types.blood:132-246`, `recorder.blood:141-177, 545` | **Recorder verified** — see **Finding F4** (`FluittyPlayer` does not yet step `active_spinners`) |
| **§5** Separate zero-timecode `FLTSB001` scrollback file, unbounded `thalt` buffers, longest-width extension, normalized region LCS + SGR mouse wheel hints, session-end recompression | `blood/fluitty/src/logical_thalt.blood:1-448`, `inferred_scroll.blood:1-373`, `recompress.blood:1-165` | **Core verified** — see **Finding F5b** (`extend_canonical_row` value-rebinding bug) & **Finding F4** (`Player` `LogicalReflow`) |
| **§6** Frame 0 = `0`, new rows = `0`, self-contained Zstd-12 chunks (`64..256 KiB` @ `3,840`-beat 4m marks), intra-file KF iff `run_bytes > new_kf_bytes`, `KfDiffMap`, `TransportConnectPlan`, 3 `CompressionMode`s | `blood/fluitty/src/kf_diff.blood:1-279`, `recorder.blood:465-577`, `chunk_io.blood:246-352` | **Verified** except **Finding F3** (`encode_live_slice_since` writes headers without item payloads) and **Finding F5a** (`Resize` grid wipe) |

---

### 2. Baseline Memory Structure & Footprint Audit (Current `blood/fluitty` Code)

Every struct below was audited directly against `blood/fluitty/src/*.blood` and `blood/vt/rec_sink.blood` (64-bit `aarch64` / `x86_64` ABI):

| Structure | Exact Fields & Layout | Exact Size | Scaling & Typical / Worst-Case RAM per Pane |
| --- | --- | ---: | --- |
| `CanonicalCell` (`types.blood:71`) | `glyph: u32`, `fg: u32`, `bg: u32`, `attr_word: u32`, `ul_color: u32`, `link_id: u32` (`6 x 4 B`, zero heap pointers) | **`24 B`** | `160x48` (`7,680` cells) = **`184,320 B`** (`180 KiB`)/grid; `232x60` (`13,920` cells) = **`334,080 B`** (`326 KiB`)/grid |
| `vt.VtRecCell` (`rec_sink.blood:16`) | `glyph_tag: u8`, `underline: u8`, `width_bits: u8`, `[1B pad]`, `attrs: u16`, `[2B pad]`, `payload: u32`, `fg: u32`, `bg: u32`, `ul_color: u32`, `link_hash: u64` | **`32 B`** | Transient inline event buffer (`rec_events`), drained & cleared on every `feed_bytes` call (`~0 B` resting) |
| `FluittyRecorder` authoritative grids (`recorder.blood:20-21`) | `primary_grid: Vec<CanonicalCell>` + `alt_grid: Vec<CanonicalCell>` | **`48 B` x `rows*cols`** | `160x48`: **`360 KiB`** total; `232x60`: **`652.5 KiB`** total |
| `KfDiffMap` (`kf_diff.blood:9`) | `row_slot: Vec<u32>` (`4 B * rows`) + sparse `slot_diffs: Vec<Vec<(u16, CanonicalCell)>>` + `slot_live: Vec<Vec<(u16, CanonicalCell)>>` (`28 B`/entry aligned, **`0 B` for `NUL` cells**) | **`28 B` x2 per non-`NUL` cell** | `0 B` on empty cells; at 20% screen density (`2,784` live cells @ `232x60`): **`~156 KiB`** (`~780 KiB` worst-case 100% dense screen) |
| `CellSpinnerSlot` (`spinner.blood:14`) | `coord_key: u32`, `row: u32`, `col: u32`, `mutations: u32`, `base_glyph: u32`, `cur_glyph: u32`, `zero_count: u32`, `last_zero_beat: u32`, `promoted_gid: u32`, `style_fg..link_id: u32 x5`, `ring: Vec<SpinnerObs>` | **`80 B` header** + lazy **`2,048 B`** ring | `0` slots on static text; lazy `256 x 8 B = 2 KiB` ring allocated **only** on 2nd qualifying non-alnum mutation and freed (`ring = Vec.new()`) upon promotion |
| `CanonicalSbRow` (`logical_thalt.blood`, `types.blood:295`) | `cells: Vec<CanonicalCell>` (`24 B * trimmed_used_cols`), `wrapped: bool`, `[7B pad]`, `prefix_hash: u64`, `informative: bool` | **`40 B` header + `24 B * used_cols`** | Trimmed of trailing `NUL`s: `10,000` lines @ avg `90` used cols = **`~21.0 MiB`** uncompressed in RAM (`~1.2–2.5 MiB` in `FLTSB001` raw, `~150–350 KiB` Zstd-12) |

---

### 3. Nine Concrete Discrepancies Uncovered by This Forensic Audit (Must Fix / Align)

#### Internal `blood/fluitty` Spec-vs-Code Findings (`F1..F7`)

1. **Finding F1 — Stale Header Comment on `?2026h/l` (`recorder.blood:6` vs. `SPEC.md §2` & `recorder.blood:418-432`):**
   - `recorder.blood:6` still reads `"DEC Mode ?2026h/l is 100% transparent (zero holds, zero deferred scans)"` — an over-broad phrasing left over from banning the old `agy`-specific `?2026h + ED2 + ED3` combo-fingerprint "Clear Hold". The actual code (`recorder.blood:116-121, 418-432`) and `SPEC.md §2` do the exact right thing: **universal single-opcode `ED2` / `ED3` swaps** (zero harness sequence fingerprinting) while **preserving inline `?2026h/l` presentation `SyncHold`s** so playback never tears. Comment at line 6 will be updated to state that distinction clearly.
2. **Finding F2 — `GlyphTable` (`0xF5`) Byte Serialization & `decode_chunk_raw_body` Missing on Disk (`types.blood:31`, `chunk_io.blood:362`, `player.blood:150`):**
   - `SPEC.md §3` defines `0xF5` inside `0x11` runs as an inline delta-transmitted dictionary entry (`Grapheme` or `SpinnerDef`), while `types.blood:31` reuses `0xF5` as `BEAT_OP_KEYFRAME` at the `BeatItem` outer layer.
   - Neither `encode_chunk_raw_body` nor `encode_flthalt` currently serializes `GlyphTable` (`entries` for slots `96+` and OSC-8 `links`) to bytes, and `FluittyPlayer.from_chunk` (`player.blood:150-165`) verifies `zstd_decompress_bytes(zstd_body).len() == raw_body.len()` but constructs `PlayStep`s from in-memory `chunk.beats` rather than parsing `raw_body` bytes via a `decode_chunk_raw_body` decoder.
3. **Finding F3 — `encode_live_slice_since` Emits Beat Headers Without `BeatItem` Payloads (`chunk_io.blood:316-352`):**
   - `encode_live_slice_since` writes `[CHUNK_MAGIC][rows][cols]` and `(bf.beat: u32, bf.raw_bytes: varint)` per beat, omitting the beat's cursor and `BeatItem` bytes needed by a remote socket client during `TransportConnectPlan` catch-up.
4. **Finding F4 — `FluittyPlayer` Skips `LogicalReflow` Items and Active Spinner Beat-Stepping (`player.blood:59, 118`):**
   - `flatten_beats_into_steps` (`player.blood:118`) ignores `.LogicalReflow(_)` and `.FullKeyframe { .. }`, and `FluittyPlayer.active_spinners` is never populated when a `CellXor` lands a spinner `GlyphId` nor stepped on beat boundaries via `step_spinner_forward` / `step_spinner_reverse`.
5. **Finding F5a (CRITICAL FOR RESIZE) — `VtRecEvent.Resize` Wipes `FluittyRecorder.primary_grid` & `alt_grid` to All-`NUL` (`recorder.blood:434-449`):**
   - When `r.term` (`blood/vt`) resizes, `blood/vt` **reflows and retains** its existing cells via `screen_reflow_resize`. However, `recorder.blood:442-445` resets `r.primary_grid` and `r.alt_grid` to `Vec.filled(new_total, CanonicalCell.nul())` and `r.kf_diff.reset_dimensions(...)`!
   - **Consequence if left unfixed:** After any resize, `r.term` compares incoming characters against its surviving reflowed screen (suppressing unchanged writes as false damage and emitting changed writes), whereas `r.primary_grid` thinks every cell is `NUL` (`0`) — corrupting `old_cell XOR new_cell` on every surviving cell!
6. **Finding F5b (CRITICAL FOR BACKFILL) — `extend_canonical_row` Rebinds Local Value Parameter (`logical_thalt.blood:83-87`):**
   - `priv fn extend_canonical_row(mut dst: CanonicalSbRow, src: CanonicalSbRow)` executes `if src.cells.len() > dst.cells.len() { dst = CanonicalSbRow.clone_row(src); return }`. Verify/replace whole-struct parameter rebinding with explicit field mutation (`dst.cells.clear(); dst.cells.push(...)` + updating `dst.wrapped`, `dst.prefix_hash`, `dst.informative`) so `store.histories[hid].rows[idx]` is guaranteed to extend in place across Blood struct/slice passing semantics.
7. **Finding F6/F7 — Live Screenshot Behavioral Reflow Bugs Outside `blood/fluitty`:**
   - `blood/screen/src/screen.blood:80`: `if row <= 0 { return false }` severs `ROW_WRAP` continuity between scrollback and visible row `0` (also failing `tests/scroll_copy_async_test.h:35`).
   - `src/console/mux_display_mode.c:130-154`: copies only the `48` visible PTY rows into `PaneProjector`, starving taller viewports of scrollback rows and creating the dead black gap above the chat bar.
   - `blood/receiver/src/cell_projection.blood:207`: checks `is_prompt_row` per physical row (`starts with "> "` OR `rb2 == cur_r`), causing lines `2..11` of a multi-line `───...───` input box to fall into the spatial status-bar stretcher (`project_spatial_cells_row`) and stretch two spaces after a period (`".  "`) into a 55-space chasm.
   - `src/console/mux_control.c:26-31`: plots `<pane>`-targeted mouse reticle activity at raw unprojected `(x, y)` instead of projected `(vis_col, vis_row)`.

#### Cross-Repo Legacy Pinot Findings (`R1..R2`)

- **Finding R1 (`docs/pinotcord-spec.md`):** Still documents superseded Pinot v8 (`PINOT002`, `PNCH008`, `0x13` subbeats, microsecond `dt_us` spinners, `50%` 2-buffer `spatial_kf`, `Spare Keyframe M.1`, LRU-16 `thalt`, and retired `.fbeh` sidecars). Must be replaced or redirected to `blood/fluitty/SPEC.md` when `BrokerTap` cuts over.
- **Finding R2 (`crates/backmux/src/pinot_blood_writer.rs`):** Live `backmux` panes still invoke `blood/pinot` (`PNCH008`), not `blood/fluitty` (`FLTCHK01` + `FLTSB001`).

---

## Part II — Future Spec Ledger (SPEC ONLY — DO NOT IMPLEMENT UNTIL BASELINE RECORDER & LIVE PLAYER ARE VALIDATED)

> **HARD HOLD:** Entry 0 is committed (`ad885506`). **Entries A–F below are recorded as future design specifications ONLY.** Do NOT iterate on the recording format or implement Entries A–F until the baseline FluiTTY recording and a working end-to-end player are verified live by Rich.

---

### Entry 0 — `16 Hz`-Only Capture Isolation, `varint(beat_delta)` Timing & Permanent Anti-Subbeat Ratchets

- **Audit Findings Addressed:**
  1. `BASE_CYCLES_PER_BEAT = 64u64` sat in `types.blood:8` (visible to capture modules) instead of `priv` inside `player.blood`.
  2. `encode_index_footer`, `encode_chunk_raw_body`, and `encode_live_slice_since` (`chunk_io.blood:234,334,374`) wrote a fixed 4-byte `u32` absolute beat timestamp on every active beat instead of `start_beat: u32` once + `varint(beat_delta)` (`1 B` for `0..127` beats, `<= 2 B` across a full `3,840`-beat 4-minute chunk).
- **Byte-by-Byte Wire Impact (Strictly Smaller):**
  - `FLTIDX01` index footer: `["FLTIDX01" (8 B)][beat_count: varint][start_beat: u32 (if count > 0)]` followed by `[beat_delta: varint (1..2 B)][words: varint][dirty_row_bits...]` (**saves `3 B` per active beat** for `delta < 128`, `2 B` for `128..3839`; **zero subbeat index fields**).
  - `FLTCHK01` chunk raw body & live slice: writes `start_beat: u32` once when `beats.len() > 0`, then `varint(beat_delta)` per beat (**saves `3 B` per active beat**).
- **Memory Impact:** **`+0 B` RAM**; `DecodedIndexEntry { beat: u32, dirty_row_bits: Vec<u64> }` added for lossless byte-level `decode_index_footer` verification.
- **Anti-Regression Enforcement:**
  - `scripts/lint_architecture.sh` (`make lint`) bans `SubBeat`, `subbeat`, `sub_beat`, `0x13`, `OP_SUBBEAT`, `cycles_per_beat`, `BASE_CYCLES`, `f32`, `f64`, `dt_us`, `phase_us`, and `mono_ns` across all non-player capture files in `blood/fluitty/src/` and `blood/vt/rec_sink.blood`.
  - `verify_core_tests.blood` (`T10_zero_subbeat_indexing_and_16hz_beat_delta_ratchet`) verifies byte-for-byte that 8 intra-beat overwrites produce 1 beat record (`0` subbeat index records) and a `3,840`-beat 4-minute footer with 3 active beats encodes in exactly `44 B`.

---

### Entry A — Post-Resize Authoritative Grid Sync (`Fix F1 + F5a + F5b`)

- **Why:** Fixing `F5a` and `F5b` is a hard prerequisite for Dual-VT settled resize and longest-line scrollback backfill. When `Shim/Recorder VT` resizes once at drag-settle, `FluittyRecorder.primary_grid` (and `KfDiffMap` + `FluittyPlayer.primary`) MUST reflect the exact same post-reflow cell grid that `r.term` (`blood/vt`) holds after `screen_reflow_resize`.
- **Cell-by-Cell & Byte-by-Byte Behavior:**
  - On `VtRecEvent.Resize { old_rows, old_cols, new_rows, new_cols }`:
    - Wire opcode emitted in beat stream: **unchanged `9 B`** (`[0x10][0x02][old_r: u16][old_c: u16][new_r: u16][new_c: u16]`). **Zero cell-XOR bloat (`0 B`)** for deterministic VT reflow!
    - In `FluittyRecorder`: synchronize `primary_grid` (and `KfDiffMap` live cells) directly from `r.term`'s post-resize authoritative primary screen (`new_rows * new_cols` cells, occurring **only once per settled user resize**, never on ordinary writes — tracked under a separate `resize_grid_syncs` counter so `full_buffer_acquisitions` on mutations remains strictly `0`), and replay the identical deterministic reflow rule inside `FluittyPlayer` on `PlayStep.Resize`.
    - Subsequent unchanged redraw bytes from the app match `prev_c == new_c` -> **`0 B` emitted**! Subsequent genuine cell mutations compute exact `prev_c XOR new_c`.
  - In `logical_thalt.blood`: `extend_canonical_row` mutates `store.histories[hid].rows[idx].cells` in-place via index/push so wider backfilled lines persist 100% reliably.
- **Memory Impact:** **`+0 B` permanent RAM** (`primary_grid` already holds `new_rows * new_cols * 24 B`).
- **Files & Functions Involved:**
  - `blood/fluitty/src/recorder.blood` (header doc fix `F1`, `.Resize` arm in `feed_bytes`)
  - `blood/fluitty/src/kf_diff.blood` (`rebuild_from_authoritative_grid` used **only** on `Resize`)
  - `blood/fluitty/src/logical_thalt.blood` (`extend_canonical_row`)
  - `blood/fluitty/src/player.blood` (`step_forward` / `step_reverse` `.Resize` arm with reversible pre-resize edge snapshot)

---

### Entry B — Self-Contained `GlyphTable` Wire Codec & Full Byte-Stream Player (`Fix F2 + F3 + F4`)

- **Why:** Makes every `.flt` chunk + `FLTSB001` archive 100% byte-decodable from disk or socket without in-memory struct shortcuts, and activates `FluittyPlayer` spinner stepping + `LogicalReflow` execution.
- **Byte-by-Byte Wire Format:**
  - Keep outer `BeatItem` keyframe tag `BEAT_OP_KEYFRAME = 0xF5` (valid only at beat-item boundary) and add outer `BEAT_OP_GLYPH_DEF = 0xF7` (or chunk dictionary table header right after `[CHUNK_MAGIC][rows][cols]`) delta-transmitting each newly interned `GlyphId >= 96` **once**:
    - Kind `0x01` (`Grapheme`): `[slot_varint][0x01][len_varint][scalar_u32_varint...]`
    - Kind `0x02` (`Spinner`): `[slot_varint][0x02][flags: u8 (bit0 = uniform_interticks)][K_varint][glyph_wire_varint x K][intertick_varint (1 if uniform else K)]` (no `base_glyph`, **1 glyph smaller** than delta encoding!)
    - Kind `0x03` (`TruncSuffix`, added in Entry C): `[slot_varint][0x03][cell_len: u8 (1..=8)][compact_cells...]`
    - Kind `0x04` (`Hyperlink`): `[link_id_varint][0x04][id_bytes][uri_bytes]`
  - `encode_live_slice_since`: reuses `encode_beat_frame` so every catch-up beat carries full cursor + `BeatItem` payloads.
  - `decode_chunk_raw_body`: exact inverse byte parser reconstructing `opening_kf`, `GlyphTable` entries, and `Vec<BeatFrame>` purely from decompressed bytes.
- **Memory Impact:** **`+0 B` per cell**; `FluittyRecorder` adds `emitted_glyph_watermark: u32` + `emitted_link_watermark: u32` (**`+8 B` total** per recorder).
- **Files & Functions Involved:**
  - `blood/fluitty/src/types.blood`, `blood/fluitty/src/chunk_io.blood`, `blood/fluitty/src/recorder.blood`, `blood/fluitty/src/player.blood`.

---

### Entry C — LCS-Learned Truncation Suffix Glyph & Temporal Master-Scrollback Backfill (`FLTSB001`)

- **Why:** Harnesses like `agy` (`"..."` / `"...)"`), `claude` (`"…"`), or CLI tools dynamically truncate status/tool lines to terminal width instead of soft-wrapping them. Learning the recurring unmatched suffix via LCS and backfilling `FLTSB001` lets previously truncated lines resize instantaneously in the local VT and shrinks narrow-view mutation bytes.
- **Cell-by-Cell Trace (Concrete Example: `80` cols -> `198` cols -> `100` cols):**
  1. **Initial capture at `80x24`:** Tool output line renders at `80` cols:
     - Cells `0..75`: `"  123: let total = compute_extremely_long_ident(arg_alpha, arg_beta, arg_ga"`
     - Cells `76..79`: `'.'`, `'.'`, `'.'`, `')'` (`4` printable cells, `wrapped == false`).
     - Stored in `FLTSB001` `CanonicalSbRow`: `cells.len() == 80`, `trunc_glyph == 0` (not yet known whether `...)` is literal text or truncation).
  2. **User drags pane to `198x50` and stops (single settled `Shim/Recorder VT` refresh):**
     - App redraws/scrolls the wider transcript at `198` cols:
     - Cells `0..96`: `"  123: let total = compute_extremely_long_ident(arg_alpha, arg_beta, arg_gamma, arg_delta);"`
     - `ThaltStore` matches row by `prefix_hash` + ordered LCS (`cells[0..76]` match 1:1, `76 >= 8` printable prefix cells; incoming `len = 97 > old_len = 80`; old row's unmatched tail `cells[76..80]` is `"...)"`, `4` printable non-whitespace-only cells in `1..=8`).
  3. **Empirical Pattern Promotion (Zero Hardcoded Harness Rules):**
     - A small fixed-capacity candidate table (`TruncLearner`, max `16` recent unmatched suffixes of `1..=8` scalars) increments hit count for `"...)"`.
     - On hit `>= 2` across distinct rows, `"...)"` is interned **once** into `GlyphTable` as `GlyphEntry.TruncSuffix(TruncSuffixDef { scalars: ['.', '.', '.', ')'] })` -> assigned non-Unicode `GlyphId` (e.g., `id = 98`, `wire = 130`).
  4. **In-Place Temporal Backfill in `FLTSB001`:**
     - `CanonicalSbRow.cells` is extended in-place from `80` cells to `97` cells (the full wider line; **still one single canonical copy, still zero timecodes**).
     - `CanonicalSbRow.trunc_glyph` is set to `98` (marking this logical row as dynamically truncatable with suffix glyph `98`; the retroactively confirmed first-hit row is also tagged).
  5. **Byte-by-Byte Encoding of Narrow Views (`diff_sb_rows_pen`):**
     - Previously, mutating canonical `97`-cell row down to `80`-cell truncated view emitted:
       - Relative move to col `76` (`1–2 B`) + **4 individual cell XORs** for `'.'`, `'.'`, `'.'`, `')'` (`4 B`) + `0xF6 WIPE_TO_EOL` (`1 B`) = **`6–7 B` raw** (or up to `12–20 B` if styled).
     - With learned `trunc_glyph = 98` (`wire = 130`):
       - Relative move to col `76` (`1–2 B`) + **`0xF0` + varint(`130 - 128 = 2`)** XORing canonical `cells[76]` with the single `TruncSuffix` glyph (`2 B`, which expands to `"...)"` inheriting prefix/suffix style and advances `4` cols) + `0xF6 WIPE_TO_EOL` (`1 B`) = **`4–5 B` raw** (and `3 B` when suffix length is `>= 3`, **saving `2..15 B` raw per truncated line** while remaining 100% self-inverse!).
- **Exact Memory Structures & RAM Budget:**
  - `pub struct TruncSuffixDef { pub scalars: Vec<u32> }` (`1..=8` scalars -> `24 B` Vec header + `4..32 B` payload = **`28..56 B` per learned suffix**; typically `1–4` suffixes per session = **`< 256 B` total**!).
  - `TruncLearner`: `16`-slot fixed ring of `(hash: u64, len: u8, hits: u8, first_row_idx: u32, scalars: [u32; 8])` = `16 x 48 B` = **`768 B` fixed per `ThaltStore`**.
  - `CanonicalSbRow`: adds `pub trunc_glyph: u32` (`0` = normal/soft-wrapped row, `>= 96` = learned truncation suffix `GlyphId`).
    - Size change: `CanonicalSbRow` header grows by **`+4 B` per scrollback line** (`+40 KiB` across `10,000` scrollback lines — `< 0.19%` of a `21 MiB` `10,000`-line scrollback buffer).
    - `CanonicalCell` stays **`24 B` (`+0 B`)**.
- **Files & Functions Involved:**
  - `blood/fluitty/src/types.blood` (`TruncSuffixDef`, `GlyphEntry.TruncSuffix`, `CanonicalSbRow.trunc_glyph`)
  - `blood/fluitty/src/logical_thalt.blood` (`TruncLearner`, prefix/suffix LCS learning in `extend_canonical_row` / `align_or_swap_rows`, compact `TruncSuffix` emission/inversion in `diff_sb_rows_pen` & `apply_sb_reflow_forward`/`reverse`)

---

### Entry D — Dual-VT Live Behavioral Reflow (`Mux VT` Live 60 Hz + `Shim VT` Debounced Settle + Scalable Playback)

- **Why:** Eliminates every visual artifact in Rich's live screenshot (`uploaded_media_1798839339222.jpg`), removes the fixed `160x48` prison, delivers instant 60 Hz drag resizing locally, keeps the FluiTTY recording completely free of drag-resize spam (`0 B`), and makes saved recordings playback-scalable to any width up to the widest observed session width.
- **Exact Behavioral VT Rulesets (100% Harness-Agnostic):**
  1. **Unified `Scrollback + Visible` Source & `row_continues(0)` Continuity:**
     - Fix `blood/screen/src/screen.blood:80` so `row_continues(0)` queries the last scrollback row's `ROW_WRAP` bit in `blood/vt`.
     - Feed projection from `blood/vt`'s unified `[scrollback_tail .. visible_bottom]` window (`max_needed_rows = viewer_rows * 2 + 32`) merged with local `FLTSB001` backfilled `CanonicalSbRow`s — pulling scrollback lines down to meet the bottom input bar so **zero vertical black gap** ever appears when taller or wider.
  2. **Atomic Rule-Enclosed Input/Editor Region (Fixes the 55-Space Mid-Sentence Chasm):**
     - Scan backward and forward from `cursor_row` for full-width horizontal divider rows (`>= 80%` of row width filled by `'─'`, `'━'`, `'═'`, or `'-'`).
     - If `cursor_row` sits inside `[top_rule + 1 .. bot_rule - 1]` (with span `<= 24` rows), classify **every row in `[top_rule + 1 .. bot_rule - 1]`** as an atomic **Input/Editor Region**: unwrap/rewrap soft-wrapped lines across `viewer_cols`, keep prompt hanging indent (`"> "` -> `gutter = 2`), track `cursor` across continuation folds, and **never** route any interior input line to the spatial status-bar fill stretcher.
  3. **Strict Flush-Right Spatial Chrome Rule:**
     - A bottom row outside the Input/Editor Region qualifies for elastic fill collapse/expansion **if and only if** it is a pure full-width divider OR has non-blank right-pinned cells touching `src_cols - 1` (within `2` cols) separated from left content by **`>= 6` contiguous identical fill cells** (`' '`, `'─'`, `'━'`, `'═'`, `'-'`, `'_'`). Ordinary double spaces after a period (`".  "`) can **never** stretch.
  4. **Bidirectional Prose Unwrap/Rewrap + Backfilled Truncation Projection:**
     - Soft-wrapped `ROW_WRAP` chains unwrap back into their full logical line before wrapping to `viewer_cols` (fixing narrow->wide staircase fragments).
     - Any row tagged with `trunc_glyph != 0` in the local secondary `FLTSB001` cache renders `cells[0 .. min(canon_len, viewer_cols)]` directly when `viewer_cols >= canon_len`, or `cells[0 .. viewer_cols - suffix_len]` + `GlyphTable[trunc_glyph]` when `viewer_cols < canon_len` — giving **instant 60 Hz dynamic truncation/expansion** across all previously backfilled widths!
  5. **Debounced Single-Settle `Shim/Recorder VT` (`250 ms` quiet settle after last drag event / immediate on mouse-up):**
     - `Mux/Viewer VT` updates `viewer_rows x viewer_cols` immediately on every drag event (`0` PTY signals).
     - `Shim/Recorder VT` holds its current PTY `TIOCSWINSZ` during active drag (`0 B` recorded) and fires **one** `TIOCSWINSZ(viewer_rows, viewer_cols)` once drag motion ceases (event-driven deadline timer in the mux wait loop — zero polling loops!), backfilling newly widened truncated lines into both sides' `FLTSB001` copy.
  6. **Projected Mouse & Reticle Coordinates + Experimental Modes (`native`, `pin`, `live-settle`, `mirror`):**
     - `mux_pane_activity` maps `<pane>`-targeted mouse coordinates through `PaneProjector.source_to_visual(src_row, src_col)` so the reticle lands on the exact wrapped visual cell, while local clicks invert `(vis_row, vis_col) -> (src_row, src_col)`.
- **Memory Impact per Pane:**
  - Local `Mux/Viewer VT` secondary backfill table references `ThaltHistory` (already budgeted above; for panes without an active `ThaltStore`, a lightweight `256..2,048`-row ring of backfilled wide lines costs `~64 KiB..512 KiB`).
  - `PaneProjector` coordinate lookup tables (`vis_to_src_row: Vec<i32>`, `vis_to_src_col_off: Vec<u16>`, `vis_gutter: Vec<u16>`): `8 B * viewer_rows` = **`480 B`** at `60` rows.
  - Settle deadline state on `struct pane`: `pending_pty_cols: u16`, `pending_pty_rows: u16`, `pty_resize_due_ns: u64` = **`16 B` per pane**.
- **Files & Functions Involved:**
  - `blood/screen/src/screen.blood` (`row_continues(0)` scrollback boundary fix)
  - `blood/receiver/src/cell_wrap.blood` & `blood/receiver/src/cell_projection.blood` (scrollback+visible feed, atomic rule-enclosed input box, `>= 6`-fill flush-right chrome rule, `ROW_WRAP` unwrap/rewrap, backfilled `trunc_glyph` projection, `source_to_visual` + `visual_to_source`)
  - `blood/cabi/src/display_modes_abi.blood`, `src/console/mux_display_mode.{h,c}`, `src/console/mux_control.c`, `src/console/mux.c` (event-driven drag-settle deadline -> single `TIOCSWINSZ`, experimental mode selector)
  - `blood/fluitty/src/player.blood` (`project_viewport(viewer_rows, viewer_cols)` using `FLTSB001` backfilled canonical rows for scalable font/window playback).

---

### Entry E — 1D `(glyphs, interticks)` `SpinnerDef` Simplification & Mutually Exclusive `#1`/`#2` Intertick Counter

- **Why:** Storing XOR deltas inside a 1D dictionary spinner forced `base_glyph` (`+1` wire value) and a redundant `prefix_xor: Vec<u32>` lookup table in RAM. Using `old ^ new == 0` strictly as the binary false-destruction gate to count **interticks** while storing actual `glyphs: Vec<u32>` in `SpinnerDef` shrinks wire bytes, shrinks RAM, removes XOR-chain seek math, and keeps `64` cycles/beat strictly playback-only (zero subbeat indexing at capture time).
- **Capture Intertick Rule (Mutually Exclusive `#1` vs. `#2`):**
  - **Mode `#1` (Sync-framed apps like Ink):** When `?2026` framing is observed, increment `interticks += 1` once per `?2026l` frame end where the tracked cell received `0x00` false destruction (ignoring intra-frame cursor sweeps).
  - **Mode `#2` (Non-`?2026` `ncurses`/CLI redraws):** When `?2026` is not active, increment `interticks += 1` when the real cursor lands in `cursor_col < last_col_in_row` on that row without mutating the tracked cell (`0x00`), or on an unchanged `16 Hz` beat tick when idle — never both `#1` and `#2`.
- **Memory & Wire Impact:**
  - `SpinnerDef` drops `base_glyph: u32` (`-4 B`) and `prefix_xor: Vec<u32>` (`-24 B - 4*K B`), keeping only `glyphs: Vec<u32>`, `interticks: Vec<u32>`, `period_ticks: u32`, `uniform_interticks: bool` (**`-28 - 4*K B` RAM per spinner**).
  - Wire dictionary entry drops `base_wire_varint` (**`-1..2 B` raw per spinner definition**); steady-state 2D stream stays **`0 B`**; frame seek uses direct `glyphs[0]` (or beat-granularity `glyphs[idx]`) with **`0 B`** of subbeat index data.
- **Files & Functions Involved:**
  - `blood/fluitty/src/types.blood` (`SpinnerDef`), `blood/fluitty/src/spinner.blood` (`SpinnerTracker` `#1`/`#2` intertick state & direct cycle equality check), `blood/fluitty/src/player.blood`.

---

### Entry F — Signed 3-Byte (`i24`) 16-Beat (`1.0 s`) PTY-vs-FluiTTY Differential & Live/Playback Ratio Overlay

- **Why:** Provides an always-available, visual + programmatic anti-regression odometer inside every recording and live session: if any change ever flattens an optimization or bloats FluiTTY relative to raw PTY traffic, the 1-second (`16`-beat) and cumulative deviation overlay exposes it immediately during real use and testing.
- **Exact Byte-by-Byte Wire Layout (`3 B` per 16 beats = `3 B/sec`):**
  - Helper codec (`types.blood`):
    - `put_i24_le(v: i32, mut out: Bytes)`: clamps `v` to `[-8_388_608, +8_388_607]` and emits `[b0, b1, b2]` (`3 B` two's-complement little-endian).
    - `read_i24_le(src: [u8], mut pos: u64) -> i32`: reads 3 bytes and sign-extends bit 23 (`if (u & 0x0080_0000) != 0 { (u | 0xFF00_0000).to_i32() }`).
  - Inside `FLTCHK01` (`encode_chunk_raw_body_with_glyphs` / `decode_chunk_raw_body`):
    - Stores `[diff16_count: varint]` followed by `diff16_count * 3 B` contiguous `i24` samples (`1` sample per 16-beat `1.0 s` window covered by the chunk: `pty_bytes_in_16beats - fluitty_raw_bytes_in_16beats`).
    - Wire cost: **strictly `3 B` per 16 beats (`720 B` raw max per full 4-minute `3,840`-beat chunk; `~9 B` after Zstd-12 when idle)**.
- **Exact Memory Structures & RAM Budget:**
  - `RatioOverlaySample` (`@derive(Copy, Eq, Show)`): `{ window_idx: u32, recent_16beat_diff: i32, cumulative_diff: i64 }` = **`16 B`**.
  - `FluittyRecorder` adds: `cur_win16_idx: u32`, `cur_win16_pty: u64`, `cur_win16_flt: u64`, `cumulative_pty_flt_diff: i64`, `last_win16_diff: i32`, `open_chunk_diff16: Vec<i32>` = **`+64 B` header + `4 B * 240 = 960 B` max per open 4-minute chunk (`< 1 KiB`)**.
  - `FluittyChunkFile` & `DecodedChunkBody` add `diff16_samples: Vec<i32>` (`960 B` per 4m chunk); `FluittyPlayer` precomputes `diff16_recent: Vec<i32>` + `diff16_cum: Vec<i64>` (`12 B/sec` = `~43 KiB` per hour of recording) for $O(1)$ overlay readout at any playhead beat forward, reverse, or scrubbed.
- **Files & Functions Involved:**
  - `blood/fluitty/src/types.blood` (`MIN_I24`, `MAX_I24`, `RatioOverlaySample`, `put_i24_le`, `read_i24_le`)
  - `blood/fluitty/src/chunk_io.blood` & `blood/fluitty/src/chunk_decode.blood` (`diff16_samples` 3-byte `i24` serialization & parsing)
  - `blood/fluitty/src/recorder.blood` (`feed_bytes` PTY byte counter, 16-beat window sealer, `ratio_overlay_sample()`)
  - `blood/fluitty/src/player.blood` (`ratio_overlay_at_beat(beat)` & `current_ratio_overlay()`)
  - TUI live/playback overlay badge (`src/console/mux_play.c`, `src/console/mux_draw.c`, `src/console/mux_display_mode.c`).
