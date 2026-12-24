# Backmux & Pinot Unified Protocol Specification (2026-12-24)

- **Date:** 2026-12-24
- **Related specs:** [general-spec.md](general-spec.md) · [harness-intelligence-spec.md](harness-intelligence-spec.md) · [../crates/libth/PINOT5.md](../crates/libth/PINOT5.md)
- **Code baseline:** Built on `backmux` `0.6.8-c2e1899f` (`dev`) + `crates/libth` `813a6af` (`feat/pinot-unified-transport`), updated with the four implemented §10.3 fixes.
- **Documents consolidated:** `Backmux-Pinot-v3-Proposed.md`, `Pinot Unified Protocol Specification and Design Addendum.md`, `Backmux-Pinot-Unified-Specification.md`, `Backmux-terminal-protocol-design.md`, `libth_addendum.md`, `crates/libth/PINOT5.md`, `docs/pinotcord-spec.md`, and verified source files at `libth 813a6af`. Existing Dec 21–22 files and `Backmux-Pinot-v3-Proposed.md` under `/home/rich/brain/` remain untouched.
- **Safety:** Both repositories are clean and committed. No code will be modified or reverted until Rich reviews this document. All future implementation happens in an isolated `feature/` git worktree.

---

## Subsystem Status Matrix

- **`[VERIFIED @ 0.6.8-c2e1899f / libth 813a6af]`** — Implemented and verified against source code and tests.
- **`[IMPLEMENTED — §10.3]`** — Four minimal changes implemented to fix scrollback duplication, `...` truncation, and `Ctrl-O` handling without rewriting `PNCH006`.
- **`[PROPOSED — §12]`** — Discrepancies and separate follow-on work tracked independently of §10.3.

| Subsystem | Status | Primary Source Files |
| --- | --- | --- |
| Six foundational invariants & two-buffer (`spatial_kf` + `spatial_curr`) model | `[VERIFIED]` | `recorder.rs`, `recorder_commit.rs` |
| Strict `> 50%` full-keyframe gate (`2 * direct_bytes > full_bytes`, no periodic/arbitrary keyframes) | `[VERIFIED]` | `recorder_commit.rs`, `recorder_grid.rs` |
| `16 Hz` beat / `64` sub-beat integer clock + `SUBBEAT_RUN_FLAG = 0x80` | `[VERIFIED]` | `clock.rs`, `subbeat.rs`, `beat_op.rs` |
| `PNLG` (`LOGICAL_ARENA`), `PNUN` (`UNDO_ARENA`), `PINOT002` v6 archive | `[VERIFIED]` | `logical.rs`, `undo.rs`, `archive.rs`, `block.rs` |
| `48 B` `PNCH006` chunk header, `64/256/288 KiB` split/rotate, frame-ordinal `PNBM` | `[VERIFIED]` | `chunks.rs`, `chunks/writer.rs` |
| Simultaneous source & destination recording over `LIVE_STEP` | `[VERIFIED]` | `chunks/writer.rs`, `chunks/relay.rs` |
| Neighbor-named `.ekey`/`.skey` gap sidecars + exclusive-`flock` tail repair | `[VERIFIED]` | `chunks/recover.rs`, `chunks.rs` |
| Single-pass 4-tier Cell-XOR stream (`[u32; 6]` cells, no byte-plane layers) | `[VERIFIED]` | `rle.rs`, `rle_decode.rs`, `layers.rs` |
| Independent `1 + 2..4 B` packed resting cursor (never `CURSOR_XOR`) | `[VERIFIED]` | `cursor.rs` |
| Keyframe-scoped `0xF5` inline UTF-8 glyph dictionary + sequential newcomers | `[VERIFIED]` | `glyphs.rs`, `rle.rs` |
| Lost-chunk glyph resilience (Option 1 vs. Option 2) | `[PROPOSED — §6.2 / §12.2]` | `glyphs.rs`, `chunks.rs` |
| Clear Hold, `?2026h..l` sync latch across `SIGWINCH`, read-split invariance | `[VERIFIED]` | `vt.rs`, `vt_hold.rs`, `src/screen/screen_hooks.c` |
| 1:1 no-wrap native scrollback (`LiveRows`) & playback scrollback anchoring | `[VERIFIED]` | `crates/backmux-app/src/live_rows.rs`, `src/console/mux_play.c`, `ffi_rec/native.rs` |
| `PNSTRM01` bidirectional wire, `64 KiB` `POLLOUT` ring, `SpoolDir` contiguous ACK | `[VERIFIED]` | `wire.rs`, `wire_frag.rs`, `pty_ring.rs`, `spool.rs`, `mouse.rs` |
| 37-pos Jog (`19` = pause, shifts `-7..=+10`) + 10-stop `IdleSkip` (`1/16..15 s, Off`) | `[VERIFIED]` | `player_seek.rs`, `player_step.rs`, `live_seek.rs`, `include/backmux/vcr.h` |
| Tight `h_spatial` + remove `band_above_chatbox` / `find_partial_old_end` / stale `depth` | `[IMPLEMENTED — §10.3.1]` | `vt_inline.rs`, `vt_repaint.rs`, `vt_seam.rs`, `logical_reflow_anchor.rs` |
| Two-stage `ED 3` staging + resident `thalt1`, `thalt2`, ... (3-case `FNV-1a` routing) | `[IMPLEMENTED — §10.3.2]` | `thalt.rs`, `vt_repaint.rs`, `beat_op.rs`, `undo.rs`, `archive.rs`, `chunks/relay.rs` |
| Canonical longest-line copy + `0xF3`/`0xF5` whiteout conceal/reveal + `0xF2` inline XOR | `[IMPLEMENTED — §10.3.3]` | `logical.rs`, `logical_reflow.rs`, `logical_reflow_diff.rs`, `logical_reflow_cut.rs`, `logical_reflow_cut_apply.rs`, `web/pinot_step.js` |
| Multi-`thalt` Search indexing across `thalt1`, `thalt2`, ... | `[IMPLEMENTED — §10.3.4]` | `rec/regions/search/pinot.rs`, `web/pinot_reader.js` |
| Payload-local stateless `0xE0..=0xEF` style table (remove move-to-front rotation) | `[PROPOSED — §12.1]` | `rle.rs` |
| Playback copy while rewound/paused; slow-start shuttle & `Prefix ,` `-8×` reverse | `[PROPOSED — §12.3–12.4]` | `src/console/mux_play.c`, `include/backmux/vcr.h` |
| Single Rust PTY owner, `RUN_BOUNDARY` restarts, continuous `.traj.zst` | `[PROPOSED — §12.5]` | `src/term/output.c`, `crates/backmux-app` |

---

## 1. Architectural Intent, Foundational Invariants & Locked Rules

Backmux is a reversible, bidirectional terminal transport protocol with inherent recording and playback. Transport, retention, and time-travel playback operate as one state machine governed by one question: what information actually changed, and what is the minimum work required to communicate, retain, and subsequently reverse that change?

### 1.1 Six Foundational Invariants (`[VERIFIED]` unless noted)

1. **Meaningful-change transmission (zero-cost silence):** Transmission and storage occur strictly in response to meaningful state changes. Temporal marks and idle intervals emit `0` transmitted bytes, `0` disk writes, and `0` empty blocks.
2. **Persistent unchanged state:** Unchanged screen regions, logical lines, and terminal modes persist across beats without retransmission or periodic refresh.
3. **Suppression of false destruction (Clear Hold):** Transient full-screen clears followed by immediate redraws are held rather than emitted as destructive blank frames, preventing flicker and redundant full keyframes (`A ^ A = 0`).
4. **Logical and spatial separation:** Reflowable/1D console output and fixed-geometry spatial grids remain distinct streams so scrollback text never carries 2D padding and fixed UI chrome never pollutes text history.
5. **Pre-compression efficiency:** Protocol efficiency is measured in CPU operations, memory accesses, and encoded bits before external compression. Zstandard is strictly an offline export, archival, and trajectory-logging codec — never a mask for wire or live-chunk redundancy.
6. **One holder, one truth:** One Rust holder owns the PTY, monotonic clock, VT parser, live terminal modes, and durable spool so native viewers, browser players, search extractors, and exporters consume one authoritative history without running independent VT emulators. *(Note: current Backmux still bridges C broker/mux/shim layers while migrating PTY ownership fully into Rust; see §12.5.)*

### 1.2 Locked Design Rules

1. **Reversible live transport records at source and destination simultaneously.** The source emits compact reversible cell and line transitions (`LIVE_STEP`). Both the source (`ChunkWriter` in `chunks/writer.rs`) and the destination (`Receiver` in `chunks/relay.rs`, native viewer, and web player) independently construct their own seek keyframes, direct differentials, and inverse `PNUN` undo records from that single live stream without sending `PNUN` or local seek checkpoints over the wire.
2. **Two-buffer precedence.** The two-buffer model (`spatial_kf` + `spatial_curr`) permanently supersedes earlier three-tier designs using periodic 16-beat anchors (`ANCHOR_INTERVAL = 16`), chained inter-beat `SPATIAL_XOR` deltas, and the 8-delta replay budget.
3. **Six-layer byte-plane encoding is permanently eliminated.** Live transport and recording operate on single-pass cell and 1D line instructions over contiguous 6-field cells (`[glyph, fg, bg, attr, ul_color, link]`). No planar codec, no mode bit (`varint((len << 1) | mode)`), and no planar re-evaluation remain in this specification. *(Editorial resolution of Design Addendum §§3/5, matching Editorial Note A of `Backmux-Pinot-Unified-Specification.md`: legacy text referencing six lazy byte-plane layers is preserved only as historical context and never authorizes restoring planar encoding.)*
4. **No inter-frame LRU caches; keyframe-scoped glyph dictionary.** An inter-frame LRU does not carry enough state to seek directly to an arbitrary frame without replaying prior frames. Style selection (`0xE0..=0xEF`, 16 slots) is scoped strictly to the current payload. Each full keyframe rebuilds the glyph dictionary from its active non-ASCII glyphs via inline `0xF5` definitions. New glyphs append sequentially between keyframes (`FLAG_KF_NEWCOMERS` / `PNGL`).
5. **Strict `> 50%` full-keyframe gate (keyframes for seeking only).** Capture a full keyframe strictly when `2 * direct_bytes > full_bytes` (plus unavoidable initial-frame and geometry or alternate-screen barriers where the prior grid cannot be XOR-diffed). Exact equality (`== 50%`) does **not** promote. Periodic timers, heartbeats, chunk rollovers (`3,840`-beat windows and `64/256/288 KiB` splits), and arbitrary full-frame generation are prohibited. Local seek checkpoints never transmit a full frame over the live link.
6. **Raw uncompressed live chunks and wire packets (`Codec::Stored`).** Every byte on `PNSTRM01` and in live `PNCH006` chunk files is raw protocol output written through the OS page cache. Zstandard is used only for offline `.pinot` archive exports, the optional numbered-keyframe backup sidecar (§6.2, Option 2), and separate `.traj.zst` structured harness logs.

---

## 2. Four Independent Timing Mechanisms & Fixed-Point Clock

The beat clock, sub-beat clock, recording window, and content-dependent full-keyframe gate run independently. A recording file boundary never forces a full keyframe, and the glyph dictionary resets solely with each full keyframe.

| Mechanism | Interval | Frequency | Primary Role |
| --- | --- | --- | --- |
| Sub-beat | `976.5625 µs` (`2^-10 s`) | `1,024 Hz` | Intra-beat ordering and slow-motion scrubbing |
| Beat | `62.5 ms` (`2^-4 s`) | `16 Hz` | Primary state commit and frame emission |
| Recording file window | `3,840 beats` (`240 s`) | `1 / 4 min` | Macro-grid file alignment (never forces a keyframe) |
| Full keyframe | Content-dependent / barrier | Variable | Seek baseline reset strictly when `2 * direct_bytes > full_bytes` or barrier |

### 2.1 Integer Clock & Fractional Carry (`[VERIFIED]`)

- A 64-bit fixed-point tick combines the 16 Hz beat index and the 6-bit sub-beat offset:
  ```text
  Tick = (beat << 6) | (sub & 63)
  ```
- Elapsed ticks from the run origin use widened integer arithmetic to eliminate floating-point drift:
  ```text
  elapsed_ticks = floor(elapsed_ns * 1024 / 1_000_000_000)
  ```
  Never accumulate rounded tick durations. Fractional progress (`1/128 ns` units in `vcr_elapsed`, `include/backmux/vcr.h`) is carried across pauses, rate changes, and reversals.
- Because silent intervals emit zero beats, zero empty blocks, and zero idle packets, an idle hour (`57,600` beats) occupies **`0 B`** while preserving exact elapsed-time gaps. Periodic cursor blink renders deterministically from mode, phase origin, and playhead (`(at_ns - first_ns) % 1s < 0.5s`), freezing cleanly on pause.

### 2.2 Semantic Position & Sub-Beat Ordering (`libth_addendum.md` §3.1)

Every consumer addresses retained intra-beat state with the same semantic locator:

```text
position = (run, beat, sub_tick, ordinal_within_sub_tick)
```

- Read order is preserved across both logical and spatial domains. Ordinary `A -> B -> A` retains `B` even inside one sub-tick; a synchronized update (`?2026h..l`) exposes its committed result as one atomic step.
- For an unresolved group of `N` retained steps over interval `[L, R)`, step `i` (`0`-indexed) is placed at:
  ```text
  t_i = L + (2i + 1) * (R - L) / (2N)
  ```
  The number of steps already exposed at time `t` inside `[L, R)` is:
  ```text
  count(t) = floor((2N * (t - L) + (R - L)) / (2 * (R - L)))
  ```
  computed with widened integers. Reverse traverses the identical states in reverse order. Exact timestamped events keep their recorded positions; ties resolve by ordinal.
- **`SUBBEAT_RUN_FLAG = 0x80` (`subbeat.rs`, `beat_op.rs`, `web/pinot_cells.js::peelRun`) `[VERIFIED]`:** Bit `7` of `SubBeatEntry.subtick` marks a single contiguous progressive cell run (`a -> ab -> abc`) so initial intra-beat typing costs one XOR payload while reverse sub-tick peeling steps individual graphemes (keeping wide-character lead+trail pairs atomic).
- The final interval ends at actual process exit (including runs shorter than one beat).

---

## 3. Quad-Stream Split-Plane Architecture, `PNLG`/`PNUN`/`PINOT002` v6 & Viewport Modes

Terminal history and live interaction partition into four synchronized streams backed by copy-on-write undo storage (`PNUN`), plus an optional separate immutable harness-log sink (`.traj.zst`, §12.5).

| Stream | Arena / Wire Channel | Authoritative Content | Derived Consumers |
| --- | --- | --- | --- |
| Stream 1: Logical Output | `LOGICAL_ARENA` (`PNLG`) + `UNDO_ARENA` (`PNUN`) | Unwrapped UTF-8 lines, hard-break flags, inline OSC 8 / `StyleSpan`s, sparse 64-line offset directory | Scrollback, text extraction, search, reflow (1:1 no-wrap for summarizing hybrid TUIs) |
| Stream 2: Spatial Grid | Spatial chunk files | Contiguous 6-field cell grid sized strictly to `(W_rec, H_spatial)` (`0 B` when `H_spatial == 0`) | Fixed UI panels, bottom chatboxes, alternate-screen apps, hybrid composition |
| Stream 3: Keyboard & Control | `UP_TEXT`, `UP_KEY`, `UP_PASTE`, `CTRL_*` | Live viewer intent translated once against active child modes | Child PTY input ring (never duplicated into archive history) |
| Stream 4: Mouse & Pointer | `UP_MOUSE` + `BeatOp::Mouse` | Interactive pointer reports and coalesced Corridor-Bézier overlay | PTY mouse reporting (`?1000`/`?1002`/`?1003`) and visual cursor overlay |

### 3.1 `PNLG` (`LOGICAL_ARENA`) Binary Layout (`logical.rs`) `[VERIFIED]`

`PNLG` encodes:
1. `inherited_rows: u16 LE` — separates parent launching shell rows from application-scoped history.
2. `Osc8Table` — `count: varint` followed by `len: varint | utf8[len]` entries (`0` = no link, `1..=N` = URI index + 1).
3. `line_count: varint`.
4. Sparse `meta_overrides` — `count: varint`, emitted **only** for lines where `truncated == true` or `version > 0`: `(line_id: varint, truncated: u8, version: varint, [prev_undo_off: varint if version > 0])`.
5. Sparse 64-line offset directory (`SPARSE_STRIDE = 64`) — `count: varint` followed by `u32 LE` byte offsets into the line body at every 64th line (bounding cold line lookup to scanning at most 63 records inside the group).
6. Line body (`byte_len: varint` followed by concatenated compact `LineRecord` entries):
   - 1-byte header: `(min(byte_len, 63) << 2) | (has_spans << 1) | hard_newline`.
   - When `byte_len >= 63`: append `varint(byte_len - 63)`.
   - Raw UTF-8 text (`byte_len` bytes).
   - If `has_spans == 1`: `span_count: varint` followed by delta-encoded, adjacent-coalesced `StyleSpan` entries (`offset`, `byte_len`, `fg`, `bg`, `attrs`, `ul_color`, `link_id`).

### 3.2 `PNUN` (`UNDO_ARENA`) Binary Layout (`undo.rs`) `[VERIFIED]`

Append-only byte buffer storing tagged undo entries addressed by **1-based byte offset** (`0` = null sentinel):

| Tag | Entry Variant | Status | Fields |
| ---: | --- | --- | --- |
| `0x01` | `LogicalPatch` | `[VERIFIED]` | `target_line_id`, `old_version`, `prev_undo_off`, compact `old_line` |
| `0x02` | `LogicalTruncate` | `[VERIFIED]` | `old_head`, `new_head` |
| `0x03` | `SpatialResize` | `[VERIFIED]` | `old_w: u16 LE`, `old_h_spatial: u16 LE`, `old_term_rows: u16 LE`, `old_flags: u8`, `old_planes` |
| `0x04` | `LogicalSplice` | `[VERIFIED]` | `target_line_id`, `prefix`, `old_bytes`, `new_len` |
| `0x05` | `LogicalReflow` | `[VERIFIED]` | `LogicalReflowOp` (§10.1) |
| `0x06` | `ThaltSwitch` | `[PROPOSED — §10.3.2]` | `delta: varint` (`prev_thalt ^ next_thalt`; `2 B` local `PNUN` entry, `0 B` on the wire) |

### 3.3 `PINOT002` v6 Offline Export Archive Layout (`archive.rs`) `[VERIFIED]`

`ARCHIVE_VERSION = 6`; readers reject every other version. Layout:
- `22 B` header: `"PINOT002"` (`8 B`) | `version = 6` (`1 B`) | `codec` (`1 B`: `Stored`/`Zstd`/`ZstdDict`) | `initial_rows: u16 LE` | `initial_cols: u16 LE` | `total_beats: u64 LE`.
- Concatenated `240`-beat (`15 s`) `PNK2` blocks, each prefixed with `codec: u8 | raw_len: u32 LE | comp_len: u32 LE`.
- `PNLG` section (`"PNLG" | codec | raw_len | comp_len | payload`).
- `PNUN` section (`"PNUN" | codec | raw_len | comp_len | payload`).
- Optional `PNGL` section (`"PNGL" | codec | raw_len | comp_len | payload`) holding per-full-keyframe post-keyframe newcomer glyph lists.
- `PNIX` sparse footer index: `"PNIX"` | `entry_count: u32 LE` | `[block_index: u32 LE, file_offset: u64 LE, active_keyframe_block_offset: u64 LE]`.
- `28 B` trailer: `logical_off: u64 LE | undo_off: u64 LE | index_off: u64 LE | "PNIX"`.
- Offline Zstd export defaults to level `12`, stepping up to level `18` only on large (`>= 256 KiB`) snapshot-dense blocks where keyframes are at least half the records. Live `PNCH006` chunks never use Zstd.

### 3.4 Four Viewport Placement Modes & Scroll Anchor Preservation

At playback viewport `(W_play, H_play)`, the visible logical height is:

```text
H_logical = max(0, H_play - H_spatial)
```

| Mode | Condition | Behavior |
| --- | --- | --- |
| **Pure Console** | Primary screen, `H_spatial == 0` | `0 B` spatial allocation. Terminal owns scrollback, selection, OSC 8 links, and wheel. |
| **Top-Down Inline Hybrid** (`pinned_bottom = 0`) | Primary screen with inline TUI (no `DECSTBM`, no alt screen) | Relative upward motion (`CUU`, `CPL`, `RI`, `CUP`) keeps the active bottom widget (framed chatbox, `>= 5` rows growing dynamically as input wraps) inside `H_spatial` while graduating displaced rows into `PNLG`. Native `LiveRows` renders captured scrollback `1:1` without viewer soft-wrapping so width-summarized tool lines and dividers stay intact. |
| **Bottom-Pinned Hybrid** (`pinned_bottom = 1`) | Primary screen with `DECSTBM` (`CSI 1 ; H r`, `H < H_rec`) | Pins `H_spatial = H_rec - H` rows at the bottom while `PNLG` scrolls above `Y_spatial`. |
| **Fixed-Frame Alternate Screen** | `?47h`, `?1047h`, or `?1049h` | Sets `H_spatial = H_rec`, `Y_spatial = 0`; freezes `PNLG` behind the application. On exit, preserves last app state and restores primary screen, cursor, and line state. |

- `inherited_rows` prevents application-scoped clips from exposing parent launching shell history.
- When scrolled up during a width resize of `W_play`, preserve `(anchorLineId, anchorGraphemeOffset)` pinned at row `0`.

---

## 4. Two-Cursor Rule, `> 50%` Cascade, `PNCH006` Chunks & Gap Autorepair

### 4.1 Actual VT Cursor vs. Replay Damage Cursor (`libth_addendum.md` §4.1)

The recorder tracks two distinct cursors:
1. The **actual VT cursor** follows every control sequence and write (used for device replies, wraps, margins, and the saved resting cursor).
2. The **replay damage cursor** tracks only emitted cell writes.
   - Writing identical cell state advances the actual cursor and emits `0 B` (intermediate travel disappears).
   - Writing changed state aligns the replay cursor only if needed, emits changed cells (implicit advance by cell width; combining updates advance `0`), and reconciles the final resting cursor independently at the observable boundary.

### 4.2 Two-Buffer Frame Cascade & Strict `> 50%` Keyframe Gate (`[VERIFIED]`)

Both source (`ChunkWriter`, `recorder_commit.rs`, `recorder_grid.rs`) and destination (`Receiver`, `chunks/relay.rs`) maintain strictly two `Screen` buffers: the active full keyframe (`spatial_kf`) and the current working state (`spatial_curr`). They maintain **one** running byte counter, `stream_bytes`, which accumulates `LIVE_STEP` spatial + sub-beat bytes since the last Direct Differential Anchor or Full Keyframe (resetting `stream_bytes = 0` on either event).

1. **Full-Keyframe Gate (strictly `> 50%`):** Promote a local **Full Keyframe** strictly when the encoded direct differential against `spatial_kf` satisfies:
   ```text
   2 * direct_bytes > full_bytes
   ```
   Exact equality (`== 50%`) does **not** promote. Initial frames and geometry (`IS_RESIZE_BARRIER`) or alternate-screen (`IS_ALT_BARRIER`) transitions also emit a full keyframe under the new geometry/screen buffer **after** resolving any pending Clear Hold under the old geometry. Preserve `initial_rows` and `initial_cols` separately from final dimensions.
2. **Stream-to-Diff Direct Anchor:** Otherwise (`2 * direct_bytes <= full_bytes`), if `direct_bytes < stream_bytes` or on frame `0` of a newly rotated chunk file (`index > 0`, keeping every chunk dependent solely on `header.base`), emit a local **Direct Differential Anchor** (`!LIVE_STEP`, `diff_from_kf` encoded against `spatial_kf`, step ops stripped) and reset `stream_bytes = 0`.
   - **Spinner / repeated-edit guarantee:** An application repeatedly rewriting a single character (e.g. `|/-\`) grows `stream_bytes` only until `stream_bytes > direct_bytes`, emits a tiny Direct Differential Anchor, and resets `stream_bytes = 0`. It **never** triggers a full keyframe while `2 * direct_bytes <= full_bytes`, and post-anchor `LIVE_STEP` replay during seek stays bounded to `<= direct_bytes <= 50%` of the base keyframe.
3. The live wire keeps sending compact `LIVE_STEP` transitions. `Receiver::receive` reconstructs local keyframes, direct differentials, and inverse `PNUN` records simultaneously at the destination without receiving sender `PNUN` bytes or local seek checkpoints.

*(Note: `recorder_commit.rs` also maintains `last_direct_len` and `cells_since_direct` strictly as a fast lower/upper-bound cache to skip re-encoding `direct` on beats that cannot beat `stream_bytes` or cross `50%`; they do not change the two-step rule above.)*

### 4.3 `PNCH006` 48-Byte Chunk Header, Naming & Split Rules (`[VERIFIED]`)

Each launch writes atomic `0600` files under `<id>.pinot/<start_ns_hex>/<ordinal>_<elapsed_ns_hex>`. `ordinal` is a dense `u32` starting at `0` (gaps in time never consume ordinals). `elapsed_ns_hex` gives the monotonic timestamp of the first changed beat relative to session origin. *(Historical note: older spool code named files `NAME.chunk-<elapsed_ns:016x>-<index>`; `PNCH006` places ordinal first.)*

| Offset | Bytes | Field (`chunks.rs`, little-endian) |
| ---: | ---: | --- |
| `0` | `7` | Magic `"PNCH006"` |
| `7` | `1` | Flags (`0x01 = FLAG_KF_NEWCOMERS`: length-prefixed newcomer glyph list follows header) |
| `8` | `2` | Initial rows (`u16 LE`) |
| `10` | `2` | Initial columns (`u16 LE`) |
| `12` | `2` | Inherited rows (`u16 LE`) |
| `14` | `2` | Reserved (`0`) |
| `16` | `8` | Session start timestamp (`u64 LE` ns) |
| `24` | `8` | First change relative to session start (`u64 LE` ns) |
| `32` | `8` | Window number (`ns / BEAT_NS / 3840`, `u64 LE`) |
| `40` | `4` | File ordinal (`u32 LE`) |
| `44` | `4` | `base` file ordinal holding the opening full keyframe (`u32 LE`) |

Standard chunks align to 4-minute (`3,840`-beat) windows from session origin without ever forcing a full keyframe:
- **Quiet-window coalescing:** Crossing a `3,840`-beat mark rotates only once the open file reaches at least **`64 KiB`** (`MIN_ROTATE_BYTES`).
- **Mid-window indivisible-beat split rule:**

| Beat Position in 4-Min Window | Soft Limit | Grace Window | Split Behavior |
| --- | --- | --- | --- |
| Beats `0..=3,359` (`< 3:30`) | `256 KiB` | None | Finish the current beat and split; subsequent shards absorb the remainder without moving the next 4-minute mark. |
| Beats `3,360..=3,839` (`>= 3:30`) | `256 KiB` | `+32 KiB` (`288 KiB`) | Allow up to `288 KiB` to complete the final `<= 480` beats and land on the 4-minute boundary; split only above `288 KiB`. |

Each varint-length-prefixed frame encloses `(beat_offset, pn_un_add, link_adds, beat_record)`. A `0` varint introduces the EOF full-frame bitmap, ending with `u16 LE` bitmap length and `"PNBM"`. Bit `k` marks whether **recorded frame ordinal `k`** is a full keyframe (`0` bits across multi-hour silence).

### 4.4 Missing-File Sidecar Repair (`.ekey`/`.skey`) & Tail Trimming (`chunks/recover.rs`) `[VERIFIED]`

- **Earlier side (`11_*.ekey`):** When file `12` is missing, play forward from the preceding surviving full frame through file `11`'s last intact beat and write neighbor-named sidecar `11_*.ekey` holding its reconstructed ending state.
- **Later side (`13_*.skey`):** Step backward from the next surviving full frame across intact reversible transitions to file `13`'s opening beat and write neighbor-named sidecar `13_*.skey` holding its reconstructed starting state.
- Missing `PNLG` lines pad with `truncated = true` stubs and `PNUN` byte offsets pad with valid no-op entries so surviving records keep consistent offsets. Neither surviving neighbor file is modified; restoring file `12` later resumes playback across the original sequence automatically.
- Unrecoverable gaps bridge identically to idle silence: playback holds the `.ekey` screen across the missing span and resumes cleanly at `.skey`.
- Interrupted tails lacking `"PNBM"` truncate back to the last complete beat/frame boundary under an exclusive directory `flock` via `pinotcord repair DIR`, keeping header-anchored monotonic timestamps intact.

---

## 5. Spatial Cell Properties, Independent Resting Cursor, 4-Tier Cell-XOR & `BeatOp` Table

### 5.1 Contiguous 6-Field Cell Encoding (`layers.rs`, `rle.rs`) `[VERIFIED]`

Each spatial cell stores `[glyph, fg, bg, attr, ul_color, link]` in row-major order (`W_rec * H_spatial`; zero height allocates zero bytes):

- **`wire(glyph)`:** `0` = blank or wide-trail, `1..=95` = printable ASCII `0x20..=0x7E`, `>= 96` = `id + 32` (`>= 128`).
- **Colors:** `0` = terminal default; `1..=255` = indexed xterm `0..=254` (`255` `#eeeeee` folds to `254` `#e4e4e4` in the common encoding; sparse exceptions are noted in `libth_addendum.md` §7.2 where exact separation of index `255` or mutable palettes from literal RGB is needed); literal 24-bit TrueColor = `256 + ((r << 16) | (g << 8) | b)` retaining bit `24` so `#FFFF01` (`0x0100_0001`) never truncates.
- **Attributes (`attr`):** bits `0..7` = `BOLD` (`1<<0`), `DIM` (`1<<1`), `ITALIC` (`1<<2`), `UNDERLINE` (`1<<3`), `BLINK` (`1<<4`), `REVERSE` (`1<<5`), `HIDDEN` (`1<<6`), `STRIKE` (`1<<7`); bits `8..10` = `UL_STYLE_MASK` (`0b111 << 8`); bit `11` = `WIDE_LEAD`; bit `12` = `WIDE_TRAIL`.

### 5.2 Independent Recoverable Resting Cursor (`cursor.rs`) `[VERIFIED]`

Every changed beat and direct differential carries its zero-based resting cursor separately from the damage write position (**never `CURSOR_XOR`**). First byte: `tag = (domain << 7) | (flags & 0x7F)`. Visibility (`flags = 0` when hidden), shape, domain, and `pending_wrap` sit outside coordinate bits.

- **`domain == 0` (Logical):** followed by `varint(byte_offset)`. At byte zero, bit `5` distinguishes an open-line `\r` from an unwritten line after a hard break.
- **`domain == 1` (Spatial):** followed by little-endian `(row << shift) | col` sized strictly by active grid dimensions:

| Spatial Dimensions | Row Bits | Col Bits | Shift | Encoded Size |
| --- | ---: | ---: | ---: | ---: |
| `rows <= 128 && cols <= 512` | `7` | `9` | `9` | `2 B` |
| `rows <= 2,048 && cols <= 8,192` | `11` | `13` | `13` | `3 B` |
| Larger supported `u16 × u16` | `16` | `16` | `16` | `4 B` |

*(Editorial note: the current VT resize guard in §7 caps dimensions at `1,024 × 1,024`, so 4-byte spatial cursors are reserved for grids exceeding that guard.)*

### 5.3 Four-Tier High-Bit Tagged Cell-XOR Delta Stream (`rle.rs`) `[VERIFIED]`

A branch-predictable `if byte < 0x80` fast path processes ASCII runs in a tight loop; `byte >= 0x80` dispatches through the upper tiers. Every mutation is self-inverse XOR.

| Byte Range | Bit Pattern | Operation | Payload & Semantics |
| --- | --- | --- | --- |
| `0x00..=0x7F` | `0xxxxxxx` | Literal 7-bit ASCII XOR | XORs 7-bit ASCII glyph in active style; advances damage offset by `1` (`1 B`). |
| `0x80..=0xBF` | `10xxxxxx` | Skip unchanged cells | `[move N]` skips `(op & 0x3F) + 1` (`1..=64`) unchanged cells (`1 B`). |
| `0xC0..=0xDF` | `110xxxxx` | Repeat cell / blank XOR | Repeats previous cell or blank XOR `(op & 0x1F) + 1` (`1..=32`) times (`1 B`). |
| `0xE0..=0xEF` | `1110xxxx` | Fast style select | Selects one of `16` styles from the **payload-local** table (`0..=15`, `1 B`). *(See §12.1.)* |
| `0xF0` | `11110000` | Varint glyph XOR | `varint(id_xor - 128)`; first `128` custom glyphs on blank cost `1` index byte. |
| `0xF1` | `11110001` | Extended skip | `[move N]` `u16 LE` count (`129..=65,535`, `3 B` total). |
| `0xF2` | `11110010` | Absolute damage jump | Moves private write position to `(row: u16 LE, col: u16 LE)`. |
| `0xF3` | `11110011` | Full style update | `5` low mask bits (`fg, bg, attr, ul_color, link`) + `3` high bits (`32, 64, 128`) for 3-B packed RGB (`16384..=0x10000FF`) + varints. |
| `0xF4` | `11110100` | Reversible row rotation | Cyclic row rotation `P` inside band + sparse residual `D = P(before) ^ after`. |
| `0xF5` | `11110101` | Inline glyph definition | Full-keyframe bit-packed UTF-8 (`0xC2..=0xF4` single codepoint = zero length byte; `0x01..=0xC1` len or `0x00 + varint` cluster). |
| `0xFF` | `11111111` | End of stream | Terminates a nonempty cell stream. |

Row-rotation algebra (`0xF4`): undo the residual **before** inverting the rotation:
```text
forward  = P(before) ^ D
backward = P^-1(after ^ D)
```

### 5.4 Complete `BeatOp` Opcode Table (`beat_op.rs`)

| Hex | Name | Status | Payload / Purpose |
| --- | --- | --- | --- |
| `0x01` | `LOGICAL_APPEND` | `[VERIFIED]` | `count: varint`, `[LineRecord]` (live/chunk form) |
| `0x02` | `LOGICAL_EXTEND` | `[VERIFIED]` | `flags: u8` (`bit 0 = hard_nl`, `bit 1 = has_spans`), `len: varint`, `utf8`, `[spans]` |
| `0x03` | `LOGICAL_PATCH` | `[VERIFIED]` | `target_line_id`, `prev_undo_off`, `version`, compact `LineRecord` |
| `0x04` | `LOGICAL_TRUNCATE` | `[VERIFIED]` | `old_count`, `new_count`, `undo_off` |
| `0x05` | `LOGICAL_ADVANCE` | `[VERIFIED]` | Archive-only compact ref: `(count << 1) \| has_tail`, `[open_tail_bytes]` |
| `0x06` | `LOGICAL_TAIL_ADVANCE` | `[VERIFIED]` | Archive-only open tail growth: `(delta_bytes << 1) \| hard_newline` |
| `0x07` | `LOGICAL_SPLICE` | `[VERIFIED]` | Self-inverse UTF-8 prefix/suffix patch (`target_line_id, undo_off, prefix, old_bytes, new_bytes`) |
| `0x08` | `LOGICAL_REFLOW` | `[VERIFIED]` / `[EXTENDED — §10.3.3]` | `undo_off`, `LogicalReflowOp` (`0xF3`/`0xF5` conceal/reveal + `0xF2` inline XOR; legacy `0xF0` decode kept) |
| `0x09` | `THALT_SWITCH` | `[PROPOSED — §10.3.2]` | `delta: varint` (`prev_thalt ^ next_thalt`; **`2 B`** total for indices `< 128`, self-inverse; `PNUN` `0x06` bookkeeping derived locally) |
| `0x10` | `SPATIAL_RESIZE` | `[VERIFIED]` | `new_w`, `new_h_spatial`, `new_term_rows` (`u16 LE`), `flags: u8`, `prev_spatial_undo_off`, `kf_planes` |
| `0x11` | `SPATIAL_XOR` | `[VERIFIED]` | Single-pass Cell-XOR delta payload |
| `0x12` | `CURSOR` | `[VERIFIED]` | Independent `CursorState` (`(domain << 7) \| flags`, offset or `row, col`) |
| `0x13` | `SUBBEAT` | `[VERIFIED]` | `count`, `[(subtick & 63) \| (subtick & 0x80), len, payload]` |
| `0x14` | `MOUSE` | `[VERIFIED]` | `count`, `[MouseEvent; 8 B]` (Corridor-Bézier overlay endpoints) |
| `0xF4` | `SPATIAL_ROTATE` | `[VERIFIED]` | `top`, `bot`, `k_zigzag`, `len`, `xor_payload` |

---

## 6. Keyframe-Scoped Glyph Management & Lost-Chunk Resilience

### 6.1 Keyframe-Scoped Dictionary (`glyphs.rs`, `rle.rs`) `[VERIFIED]`

Each full keyframe defines its active non-ASCII glyphs inline with `0xF5`. Slots start at zero, with cell glyph ID `96 + slot`. Rebuilding the table drops glyphs absent from the new keyframe.

Between full keyframes, existing slots retain their meanings. Newly encountered glyphs append sequentially (`FLAG_KF_NEWCOMERS` chunk header prefix and archive `PNGL`). A chunk that continues from an earlier `base` keeps that dictionary and its additions. Live storage promotions set `REPACK_GLYPHS` (`0x40`) with `LIVE_STEP` (`0x80`).

### 6.2 Open Gap — Glyph Table Dependency Across Lost Chunks

Differentials currently rely on the glyph array stored with their base full keyframe. Losing the chunk holding that base keyframe orphans glyph IDs referenced by later chunks. Two candidate options are open for selection:

- **Option 1 — Chunk-start growing table:** Track the growing glyph table over the course of a chunk file and write it at the beginning of each chunk file so every chunk carries its own glyph definitions.
- **Option 2 — Zstd append-only numbered-keyframe sidecar:** For chunk files that stayed below `50%` and did not emit their own keyframe, append numbered baseline keyframes (without resetting the glyph table) to a separate **Zstd-compressed sidecar file**. Live raw `PNCH006` chunks remain uncompressed (`Codec::Stored`), while the sidecar stays small under Zstd and preserves the baseline keyframe and glyph table across lost chunks.

---

## 7. VT Semantics: Clear Hold, Blank Normalization & Synchronized Output (`[VERIFIED]` unless noted)

The VT always executes commands immediately so device replies, cursor coordinates, modes, and scroll effects reflect live state. Only publication of transient blank erasures is held.

| Event | Status | Recorder Behavior |
| --- | --- | --- |
| Ordinary overwrite, `EL`, `ECH`, or partial `ED` | `[VERIFIED]` | Keep visible erasures immediately (including spaces between letters). No generic debounce. |
| `ED 2` (`CSI 2 J`), `ED 0` at `(0, 0)`, `ED 1` at `(rows-1, cols-1)`, `ESC c` (`RIS`) | `[VERIFIED]` | Trigger **Full-Clear Hold** on the transient blank erasure. Retain real `RIS` and primary-to-inline effects. |
| Consecutive clear before drawing | `[VERIFIED]` | Stay in the same hold; keep the original expiration deadline. |
| Redraw follows hold | `[VERIFIED]` | Diff against pre-clear state (`A ^ A = 0`). Preserve changed cursor, background, link, or mode. |
| Clear follows visible drawing | `[VERIFIED]` | Commit the preceding complete picture first, then start a new hold (preserving `3,000 / 3,000` continuous clear/redraw pictures, even inside one read). |
| Bare clear with no redraw | `[VERIFIED]` | Publish by `beat + 2`, at EOF, or before `on_resize` / `?1049h` / `?1049l` under the old geometry. |
| `ED 2` vs `ED 3` | `[VERIFIED]` / `[PROPOSED — §10.3.2]` | `ED 2` preserves scrollback (retaining `lines.len().saturating_sub(rows - new_top)` when entering inline spatial mode). Today, `ED 3` (`CSI 3 J`) leaves bare `clear` non-destructive and emits `0x08` resize reflow `[VERIFIED @ libth 813a6af]`; two-stage `thalt` staging is `[PROPOSED — §10.3.2]`. |
| Outer `?2026h..l` sync group | `[VERIFIED]` | Suppresses partial publication and takes precedence over Clear Hold. Stays latched across `SIGWINCH` bursts (`backmux_screen_resize_sync` in `src/screen/screen_hooks.c`). Unclosed groups auto-release on the `16th` beat boundary (`1.0 s`). |

- **Blank normalization:** Plain `' '` spaces without `UNDERLINE`, `REVERSE`, `STRIKE`, or hyperlink normalize to `pen.blank()` (`[0, 0, pen.bg, 0, 0, 0]`), keeping the live pen intact.
- **Read-split invariance:** Bulk PTY reads and 1-byte reads within a beat produce byte-identical output.
- **Resize guard:** `on_resize` rejects `rows == 0`, `cols == 0`, `rows > 1,024`, `cols > 1,024`, or `rows * cols > 262,144`.

---

## 8. Bidirectional Playback, 37-Position Jog, Sub-Beat Scrubbing & `IdleSkip`

The Jog bar is exactly `37` columns. Column `19` pauses; each side has `18` power-of-two speeds with integer shifts `-7..=+10` (`distance_from_center - 8`). Left reverses and right advances. Fractional progress is preserved across updates, pauses, reversals, and rate changes (`vcr_elapsed`).

| Shift | Speed | Regime | Behavior |
| --- | --- | --- | --- |
| `-7..=-1` | `1/128×..=1/2×` | `SlowSubBeat` | Reconstruct nearest beat and step reversible `1/1,024 s` sub-deltas. |
| `0..=2` | `1×..=4×` | `SequentialBeat` | Sequential forward/backward beat stepping with sub-beat interpolation. |
| `3..=6` | `8×..=64×` | `CoalescedDelta` | Coalesce sequential deltas offscreen and flush once per display refresh. |
| `7..=10` | `128×..=1,024×` | `BitmapJump` | Direct keyframe + differential jumps via `PNBM` and `base` ordinal; skip idle gaps in `O(1)`. |

### 8.1 Three-Step Direct Seek (`player.rs`, `player_seek.rs`) `[VERIFIED]`

Every differential and `LIVE_STEP` record in `[KF-A .. KF-B)` is encoded strictly against its **preceding active base Full Keyframe (`KF-A`)** — never against a future `KF-B`.

1. **Locate preceding base Full Keyframe (`KF-A`):** Consult the EOF `PNBM` bitmap (following `header.base` if `KF-A` resides in an earlier chunk, or hitting `.skey` after a repaired gap) to load the active full frame at or before `target_beat`, and unwind `PNUN` to `target.undo_arena_offset`.
2. **Apply direct anchor + bounded trailing `LIVE_STEP`s:** Apply the latest Direct Differential Anchor (`!LIVE_STEP`, `diff_from_kf` relative to `KF-A`) at or before `target_beat` (if present), plus any trailing `LIVE_STEP` ops since that anchor (whose total length is bounded `<= direct_bytes <= 50%` of `KF-A` by §4.2). Restore `target_beat`'s independent packed resting cursor (`1 + 2..4 B`).
3. **Peel intra-beat sub-ticks backward (when `sub_tick < 63`):** Starting from `target_beat`'s post-beat state, apply `target_beat`'s own reversible `BeatOp::SubBeat` entries (and `SUBBEAT_RUN_FLAG` peels) backward in strict reverse order to `(target_beat, sub_tick, ordinal)`.

*(Clarification: stepping backward across whole beats from a future `KF-B` occurs **only** during offline `.skey` missing-file recovery in `chunks/recover.rs`, never during normal direct seek.)*

### 8.2 `IdleSkip` (`[VERIFIED]`)

Ten stops in order: `1/16, 1/8, 1/4, 1/2, 1, 2, 4, 8, 15 s, Off`. When the gap between consecutive active updates is **strictly greater** than the threshold (`gap > threshold`), skip the entire empty interval immediately without waiting. A gap of exactly `2 s` at the `2 s` stop plays normally; a gap longer than `2 s` skips immediately. At `1/16 s`, every empty beat skips. Original timestamps and direct seek positions remain unchanged.

### 8.3 Playback Scrollback & Specified Activation Fixes

- **Scrollback during playback (`[VERIFIED @ 0.6.8-c2e1899f]`):** `PgUp`, `PgDn`, mouse wheel, and scrollbar thumb drag stay anchored in history while playback continues running (`mux_play.c`, `mux_scroll.c`, `recording_player.c`, `ffi_rec/native.rs`, `ffi_search/landing.rs`, `web/pinot_step.js`).
- **Two specified activation fixes (`[PROPOSED — §12.4]`):**
  1. In `include/backmux/vcr.h:90-95`, `vcr_shuttle` currently starts at `VCR_V0` (`1×`). Fast-forward and rewind from pause must start at the **slowest speed** (`VCR_VMIN = 1/128×` forward or `-1/128×` reverse, Jog distance `1` from center `19`) for smooth ramp-up without overshooting and stepping back.
  2. In `src/console/mux_play.c:156` (called from `Prefix ,` in `mux_keys.c`), playback currently enters paused (`vcr_stop`) while showing `8x` in the UI indicator. Pressing `Prefix ,` must enter playback **reversing immediately at `-8×`** (`dir = -1, v = 8.0`). *(Existing unit/TUI tests asserting the old `1×` / paused entry will be explicitly surfaced and updated with that separate change.)*

---

## 9. `PNSTRM01` Live Bidirectional Wire Protocol, Mouse & Durable `SpoolDir` (`[VERIFIED]`)

Handshake (`9 B`): `"PNSTRM01" | caps: u8` (`ROLE_CONTROL = 1`, `WANT_MOUSE_OVERLAY = 2`, `WANT_SUBBEAT = 4`, `WANT_TIMED_FRAMES = 8`, `WANT_CATCHUP = 16`).
Envelope: `tag: u8 | len: varint | payload[len]` (`MAX_WIRE_PAYLOAD = 1 MiB`; oversized objects fragment via `DN_FRAG = 0x07`).

| Direction | Tag | Message | Wire Contract & Fields (`wire.rs`, `mouse.rs`) |
| --- | --- | --- | --- |
| Down | `0x01` | `DN_WELCOME` | `20 B`: `rows: u16, cols: u16, term_modes: u16, h_spatial: u16, logical_lines: u64, epoch: u32` (all LE) |
| Down | `0x02` | `DN_FRAME` | Canonical beat frame payload |
| Down | `0x03` | `DN_DICT` | Referenced glyph dictionary definitions |
| Down | `0x04` | `DN_HISTORY` | `start_line: u64 LE`, `Osc8Table`, `count: varint`, `[LineRecord]` |
| Down | `0x05` | `DN_EVENT` | `kind: u8` (`0=Bell`, `1=Title`, `2=Osc52`, `3=ChildExit i32`, `4=Backpressure u16`, `5=ExportReady`, `6=ResizeOwner bool`) |
| Down | `0x06` | `DN_SPOOL_CHUNK` | `offset: u64 LE \| kind: u8 \| data` (`<= 1,048,567 B` data per unfragmented packet) |
| Down | `0x07` | `DN_FRAG` | `orig_tag: u8 \| transfer_id: u32 LE \| total_len: u32 LE \| offset: u32 LE \| data` |
| Down | `0x08` | `DN_TIMED_FRAME` | `kind: u8 (0=Live, 1=SeekPreview, 2=LiveResync) \| abs_tick: u64 LE \| snapshot_gen: u64 LE \| dict_bytes \| frame_bytes` |
| Up | `0x20` | `UP_TEXT` | Committed UTF-8 (IME sent once; duplicate key event suppressed) |
| Up | `0x21` | `UP_KEY` | `4 B`: `code: u16 LE \| mods: u8 \| kind: u8 (0=Press, 1=Repeat, 2=Release)` |
| Up | `0x22` | `UP_PASTE` | Paste body (holder sanitizes embedded `ESC[201~` and brackets once under `?2004h`) |
| Up | `0x30` | `UP_MOUSE` | `8 B`: `kind (0..6) \| button (0..3) \| mods \| subcell_q4 [hi=X, lo=Y] \| col: u16 LE \| row: u16 LE` |
| Ctrl | `0x40` | `CTRL_RESIZE` | `8 B`: `rows, cols, xpx, ypx: u16 LE` |
| Ctrl | `0x41` | `CTRL_FOCUS` | `1 B`: `focused: u8` (`ESC[I` / `ESC[O` when `?1004h` active) |
| Ctrl | `0x42` | `CTRL_SIGNAL` | `1 B`: signal identifier |
| Ctrl | `0x43` | `CTRL_SEEK` | `8 B`: `tick: u64 LE` |
| Ctrl | `0x44` | `CTRL_HISTORY` | `10 B`: `before_line: u64 LE \| count: u16 LE` |
| Ctrl | `0x45` | `CTRL_LIVE` | Empty body |
| Ctrl | `0x46` | `CTRL_EXPORT` | `1 B`: `0=Html, 1=Raw, 2=Log` |
| Ctrl | `0x47` | `CTRL_SPOOL_ACK` | `8 B`: monotonic contiguous `confirmed_offset: u64 LE` |
| Ctrl | `0x48` | `CTRL_TOMBSTONE_REAP` | `1 B`: `reason: u8` |

Golden `UP_MOUSE` vector (`wire.rs` + `mouse.rs`): centered left-press at `(col=10, row=6)` encodes `30 08 01 00 00 88 0A 00 06 00`. *(Note: `libth_addendum.md` §9.4 sketches an alternative future field order for reference only; deployed `PNSTRM01` peers use the `wire.rs` / `mouse.rs` bytes above.)*

### 9.1 Mouse Ownership & Corridor-Bézier Overlay (`mouse.rs`) `[VERIFIED]`

- Mouse tracking requires `?1000h | ?1002h | ?1003h` (`?1006h` sets SGR encoding only). Active drags retain ownership through button release. Local selection, link clicks, copy, and pure-console wheel stay local; historical clicks during playback never send reports to the child PTY.
- Overlay `MouseCoalescer` retains discrete actions and the latest move per beat (deferring subsequent actions to later overlay beats).
- Corridor-Bézier knots drop **only** on (1) discrete press/release/wheel, (2) idle pauses across silent beats, or (3) strict `dx`/`dy` sign inversion (`+ <-> -`; zero delta never inverts). One midpoint split inserts `CorridorSplit` only if the cubic misses an intermediate cell box.

### 9.2 PTY Ring, Local Queries & Durable `SpoolDir` (`pty_ring.rs`, `spool.rs`) `[VERIFIED]`

- Upstream input drains through a `64 KiB` non-blocking `POLLOUT` PTY ring retaining unsent suffixes across partial writes so oversized bracketed pastes never drop their closing `ESC[201~` delimiter. Child output keeps draining concurrently to avoid deadlocks.
- The holder answers `DSR`, `CPR`, `DA1`, `DA2`, `DECRQM`, and `OSC 10/11` locally with zero round-trip latency unless running under `--passthrough`. Saved replays never emit VT replies.
- `SpoolDir` writes atomic `0600` files: `meta.bin`, `ack.offset`, and `c_<offset:016x>_<kind>.bin`. The durable ACK watermark advances strictly across contiguous installed data (never acknowledging or pruning across out-of-order holes). On reconnect, receivers discard unsealed provisional tails, install missing complete seals in order, catch up open chunk tails from an exact cut, and resume live deltas once.

---

## 10. 1D Scrollback Engine (`0x08`), Verified `ab03d72c058a` Defects & Implemented 4-Part Fix

### 10.1 `LogicalReflowOp::stream` Sub-Opcodes (`logical_reflow.rs`)

| Range | Status | Reversible Operation |
| --- | --- | --- |
| `0x00..=0x3F` | `[VERIFIED]` | Soft-wrap join (`\n + indent` -> `' '` or empty; inverse XORs `0x40`) |
| `0x40..=0x7F` | `[VERIFIED]` | Soft-wrap split (`' '` or empty -> `\n + indent`; inverse XORs `0x40`) |
| `0x80..=0xBF` | `[VERIFIED]` | `[move N]` skip `1..=64` unchanged bytes + their `StyleSpan`s at `0 B` span overhead |
| `0xC0..=0xDF` | `[VERIFIED]` | Insert/delete `1..=16` spaces (`0xC0..=0xCF` <-> `0xD0..=0xDF`; inverse XORs `0x10`) |
| `0xF0` | `[LEGACY DECODE]` | Legacy double-stored `(old_bytes, new_bytes)` splice (kept for decoding existing `.pinot` files) |
| `0xF1` | `[VERIFIED]` | `[move N]` extended skip (`u16 LE` count, `3 B` total) |
| `0xF2` | `[IMPLEMENTED — §10.3.3]` | **`INLINE_XOR` (non-truncation edits only):** `0xF2 \| hdr \| da: varint \| db: varint \| (old_padded ^ new_padded)[max(da, db)]` (+ optional span delta); inverse swaps `da <-> db` and `hdr&1 <-> hdr&2` on identical XOR bytes |
| `0xF3` | `[IMPLEMENTED — §10.3.3]` | **`CANONICAL_CUT` (`CONCEAL` / `REVEAL`, `0` text bytes sent):** `0xF3 \| hdr \| tail_len: varint \| [custom_ellipsis if code == 7]`. `bit 0`: `0 = CONCEAL` (locally white-out `tail_len` bytes of resident `canonical` and show marker in `bits 1..=3`: `0=""`, `1="..."`, `2="…"`, `3="...)"`, `4="…)"`, `7=custom`), `1 = REVEAL` (strip marker and locally unmask `tail_len` bytes + spans from resident `canonical`). Inverse flips `hdr ^= 1` |
| `0xF4` | `[VERIFIED]` | Repeated multi-byte run (`hdr`, `count`, `ch`, optional `StyleSpan`) for horizontal dividers |
| `0xF5` | `[IMPLEMENTED — §10.3.3]` | **`CANONICAL_EXTEND` (first-ever widening past longest seen line):** `0xF5 \| hdr \| [old_custom_ellipsis] \| ext_len: varint \| new_tail_utf8[ext_len] \| [new_spans]`. Sends only newly seen suffix bytes **once** and appends them to resident `canonical` at both source and destination; inverts in local `PNUN` to `0xF3 CONCEAL(ext_len, old_ellipsis)` (`0` duplicated text bytes) |
| `0xFF` | `[VERIFIED]` | End of stream |

### 10.2 Verified Root Causes in `ab03d72c058a` (`quantum_anvil`, 40 resizes + `Ctrl-O`)

1. **`band_above_chatbox` (`vt_inline.rs`) inflated `h_spatial` to `68` rows.** Partial upward jumps locked the whole screen inside the spatial grid, delaying graduation to row `0` and dropping or duplicating rows across resizes.
2. **`find_partial_old_end` (`logical_reflow_anchor.rs`) assumed `< 90%` character count meant an incomplete dump.** Hybrid TUIs soft-wrap about half their lines and truncate the other half with `...` ellipses. Narrowing drops total character count below `90%` on a complete dump, stranding ~`25%` of prior lines (three-way `Runtime Notes` duplicates) and trapping `Repaint::Ed3Prelude` when `end_repaint_with` reused stale pre-resize `depth`.
3. **Double-stored `0xF0` splices + single scrollback buffer.** `0xF0` stored both `old_bytes` and `new_bytes` (two copies). Non-resize `Ctrl-O` verbose dumps (`947 -> 7,208` lines at beat `93,851`) overwrote the single scrollback buffer instead of switching to an alternate resident buffer.

### 10.3 Implemented Four Minimal Changes (On Top of `libth 813a6af`)

Keep `PNCH006` chunks, `Receiver` simultaneous recording, `PinotPlayer`, `rle.rs`, `cursor.rs`, `wire.rs`, and `0x08`'s `[move]` / wrap-toggle opcodes intact. Apply only these four localized fixes:

#### 10.3.1 Remove `band_above_chatbox` and `find_partial_old_end`; Clear Stale `depth` `[IMPLEMENTED]`

- Remove `band_above_chatbox` so `h_spatial` stays sized to the active bottom widget (`~5–7` rows).
- When an upward jump touches rows above the widget (such as partial OSC-8 link refreshes), materialize those rows from `rec.logical` into `self.primary` and patch changed lines in place so visible text never blanks or triggers `SpatialResize` ping-pongs.
- **Seam alignment justification (existing 3-line upward match in `vt_repaint.rs:197-291`):** Three-line upward `FNV-1a` + cell-equality seam matching immediately above the spatial widget is already `[VERIFIED]` for non-`ED 3` repaints (§3.4). Once `band_above_chatbox` is removed, keeping that same seam check for live streaming handles virtual viewport shifts where BubbleTea emits `(2 + K)` line feeds followed by `CUU 67` (verified on `ev#28846`: `4` logical lines advance while only `3` physical rows scroll off row `0`, leaving `1` row crossing the chatbox seam). Aligning at the seam graduates that crossed row cleanly instead of patching ~`60` shifted visible `row_lines` slots.
- Remove `find_partial_old_end` because event-driven `?2026h..l` already holds synchronized multi-beat `ED 3` dumps until `?2026l`.
- Clear stale pre-resize `depth` in `end_repaint_with` when handling `ED 3`.

#### 10.3.2 Two-Stage `ED 3` (`CSI 3 J`) Staging and Resident `thalt` Buffers `[IMPLEMENTED]`

1. **Stage 1 (Staging):** On `CSI 3 J`, leave active scrollback (`thalt_cur`) untouched. Buffer incoming scrollback and visible rows until `?2026l` closes. If `0` rows arrive (bare `clear`), leave history intact with a reversible scroll floor offset.
2. **Stage 2 (Match in memory — 3-case routing, no Sørensen–Dice):** Compare the staged history against the resident `thalt` buffers (`thalt1`, `thalt2`, ...). Use `FNV-1a 32-bit` lookup on line prefixes before `...` to align candidate lines in order:
   - **One match:** Reconcile the staged history with that buffer.
   - **Multiple matches:** Reconcile with the **matching** buffer that has the lowest sequential encoded differential cost. Differential cost compares only buffers that passed ordered sequence alignment; it never forces an unmatched view into an existing buffer.
   - **No match:** Create the next `thalt` buffer (`thalt2`, ...) from the staged history and retain existing buffers untouched.
   - **Example:** Appending `5,600` lines after `400` existing lines preserves the original sequence and matches `thalt1`. A `Ctrl-O` expansion to the same `6,000` lines interleaves operations throughout the original sequence; if that view is new, it becomes `thalt2`, and subsequent toggles back to it reuse `thalt2`.
   - **Blank-line & divider handling:** Consistent with existing `logical_reflow_anchor.rs` (`is_divider_line` / `extract_probe`, `[VERIFIED]`), blank lines and horizontal rules (`─`, `━`, `═`, `-`, `_`) are ignored **only** as `FNV-1a` anchor-lookup keys because they repeat identically across unrelated views (`thalt1` and `thalt2`) and carry no prefix identity before `...`. Every blank line and divider remains preserved 1:1 in its exact position during differential encoding (`0x80..=0xBF` skip or `0xF4` divider-width adjust).
   - **Switch encoding:** Emitting `BeatOp::ThaltSwitch` (`[0x09][delta: varint]`, where `delta = prev_thalt ^ next_thalt`) costs **`2 B`** on the wire/block for buffer indices `< 128` (`1^2=3`, `1^3=2`, `2^3=1`), with local archive bookkeeping stored separately in `PNUN` as `UndoEntry::ThaltSwitch` (`[0x06][delta: varint]`, `2 B` local, `0 B` on the wire).

#### 10.3.3 Single Canonical Copy (Longest Line Seen) & Zero-Retransmission Whiteout Conceal/Reveal `[IMPLEMENTED]`

Each line in a `thalt` buffer stores one **`canonical` `LineRecord`** (the longest version ever seen, growing monotonically only when newly unseen suffix bytes arrive) alongside its active visible state.

```text
Narrow view:
  (The rain in spain ...)
  Did you see where[\r\n]
  they were talking[\r\n]
  about the rain in

Resize wider:
  [move 18] falls mainly on the ...)
  [move 17][32][move 17][32]
```

- **Zero retransmission on known tails (`0xF3 CANONICAL_CUT`):** Once both endpoints hold the canonical text, narrowing or widening **never** sends `known_bytes ^ 0 = known_bytes` across the wire:
  - Example — `"The rain in Spain falls mainly on the plain"` (`43 B`), **Wide -> Narrow (`"The rain in Spain ..."`) -> Wide:** Narrow emits `0xF3 CONCEAL(tail_len=25, ellipsis="...")` (`3 B`, **`0` text bytes sent**), locally whiting out the 25-byte tail (`x ^ x = 0`). Re-widening emits `0xF3 REVEAL(tail_len=25, ellipsis="...")` (`3 B`, **`0` text bytes sent**), locally unmasking the retained tail and its `StyleSpan`s.
  - Example — **Narrow -> Wide (first time seen) -> Narrow -> Wide:** First widening emits `0xF5 CANONICAL_EXTEND(ext_len=25, new_tail_utf8[25])`, sending those `25` previously unseen bytes **once** for the session lifetime, appending them to resident `canonical` at both endpoints, and recording `0xF3 CONCEAL(25, "...")` (`3 B`, **`0` duplicated text bytes**) in local `PNUN`. Every subsequent resize toggles with `0xF3` (`3 B`, `0` text bytes).
- **Non-truncation middle edits (`0xF2 INLINE_XOR`):** Reserved strictly for genuine mutations where neither side is a concealed canonical tail, storing `da`, `db`, and `old_padded ^ new_padded` (`max(da, db)` bytes instead of legacy `0xF0`'s `da + db`). Legacy `0xF0` decoding remains supported for existing `.pinot` files.

#### 10.3.4 Multi-`thalt` Search Indexing `[IMPLEMENTED]`

Index all `thalt` buffers (`thalt1`, `thalt2`, ...) using each line's longest canonical un-ellipsized text (`rec/regions/search/pinot.rs`, `web/pinot_reader.js`), enabling dynamic filtered search over `Ctrl-O` verbose traces (`thalt2`) during live sessions and playback.

---

## 11. Empirical Measurements, Worked Accounting & Verification Matrix

### 11.1 Verified Pre-Zstd Measurements (`libth 813a6af`)

All `2,252 / 2,252` changed beats across the five locked `PNRAW001` traces verify `sequential == seek_beat` with `0` errors, `231.18 ms` total encode CPU (`151.13 ms` inside `vte::Parser` over `8.89 MB` of dense SGR in demoscene/pong), and p50 seek latency of `2.2–37.0 µs`.

| Benchmark / Real Session | Raw VT | Prior Cell-XOR Baseline | Live `PNCH006` Cell-XOR | Notes |
| --- | ---: | ---: | ---: | --- |
| `agy_build_demoscene` | `122,959 B` | `70,012 B` (`39` KF) | **`52,694 B`** (`19` KF) | `-24.7%` vs. prior baseline; p50 `7.3 µs` |
| `claude_build_player` | `82,390 B` | `71,048 B` (`11` KF) | **`34,880 B`** (`4` KF) | `-50.9%` vs. prior baseline; p50 `8.0 µs` |
| `codex_build_pong` | `383,543 B` | `212,836 B` (`14` KF) | **`49,172 B`** (`8` KF) | `-76.9%` vs. prior baseline; p50 `21.2 µs` |
| `run_demoscene_80x23` (RGB) | `6,757,352 B` | `986,376 B` (`74` KF) | **`921,795 B`** (`65` KF) | Literal 24-bit TrueColor; p50 `37.0 µs` |
| `run_pong_80x23` | `2,134,423 B` | `16,791 B` (`60` KF) | **`12,293 B`** (`5` KF) | `-26.8%` vs. prior baseline; p50 `2.2 µs` |
| **5-Trace Total** | **`9,480,667 B`** | **`1,357,063 B` (`198` KF)** | **`1,070,834 B` (`101` KF)** | **`-21.1%` bytes, `-49.0%` KF** |
| `d169215d8be4` (`16` `ED 3` resizes) | `59.45 MiB` | `23.64 MiB` (`117` files) | **`4.30 MiB`** (`8` files) | `12,137` deduplicated lines; Zstd `.pinot` = `864.5 KiB` (`70.4×`) |
| `c1bbdd10c9d2` (`29` resizes, 3 launches) | `100.4 MB` | — | **`34.76 MiB`** (raw) | Pre-§10.3 duplicate dumps; adjacent isolated-16 KiB-frame `.log`+`.output` = `43.5 MB` |

### 11.2 Worked `pinot_rainbow` Verification Accounting (`200×50`, 52 min, 1 char/min)

Diagonal true-color rainbow + phone emoji everywhere except one typing line appending `AaBb..Zz` (`49,920` beat intervals, `52` additions, zero export codec):

- Full inline-glyph (`0xF5`) keyframe: **`82,735 B`** (`1` keyframe, emitted only at session start).
- Live steps: **`52 × 5 B = 260 B`** (`408 B` total stored cell payloads across session).
- `PNBM` EOF bitmaps: **`8 B`** (down from `6,660 B` prior baseline).
- File count: **`2` files** (down from `14` files prior baseline, via `64 KiB` rotation floor).
- Total raw disk footprint: **`84,371 B`**, with **`53 / 53` verified reverse seeks**.

### 11.3 Ten-Category Verification Matrix (Design Addendum §10 & `libth_addendum.md` §14.2)

1. **Ordinary order:** `A -> B -> A`, 12 adjacent chars, rows `5 -> 1 -> 3`, spinner + seeded irregular `1,536` writes, immediate exit, pause on `ab`, identical-write `0 B` control.
2. **Timing & packetization:** Bulk vs. `1 B` vs. `4 KiB` vs. randomized reads; split UTF-8, CSI, OSC; early final beat; multiple runs in one beat; byte-identical output within a beat.
3. **Clearing:** `3,000`-picture no-delay clear/redraw loop, multiple cycles in one read, clear-only EOF, repeated bare clears, real partial erasures (`EL`/`ECH`), visible styled blanks, `RIS`, `ED 3` vs `ED 2`, resize and unclosed `?2026h` through boundary `16`.
4. **Console, hybrid & `thalt`:** Soft-wrap sequences `111`/`101`, `65` displaced rows, 50%-wrapped / 50%-`...`-ellipsized narrow->wide->narrow resizes (verifying `0` known-tail text bytes on `0xF3` and single-send `0xF5`), BubbleTea `(2 + K)` LFs + `CUU 67` (`3` physical scrolls = `4` logical lines), OSC-8 `id=jk<hex>` churn, `Ctrl-O` `thalt1 -> thalt2 -> thalt1 -> thalt2` (3-case routing + `2 B` `THALT_SWITCH`) + Search hits in `thalt2`, growing footer, no app history, drag selection through release.
5. **Dictionary & color:** `▄` vs `·`, `> 32` and `> 160` custom glyphs, `256` Braille + extras, wide/combining clusters, index `0` vs default, `254` vs `255`, literal RGB matching a changing palette entry, `#FFFF01` (`0x0100_0001`), styled blanks, OSC 8 links.
6. **Seek & recovery:** Two-buffer seeks from preceding base Full Keyframe (`KF-A`) + Direct Differential Anchor + bounded trailing `LIVE_STEP`s (including spinner runs that never trigger `> 50%` full frames, dense spans before resize/alt barriers, block `239`/`240` edges, and cross-file `header.base` lookups), `57,600`-beat `0 B` idle hour, independent `2–4 B` cursor parity on direct seeks and reverse sub-beat peels, non-destructive neighbor-named `.ekey`/`.skey` sidecar gap bridging (leaving surviving chunk files unmodified), and trimmed-tail recovery anchored to header timestamps.
7. **Live return:** Two real PTYs, native + browser, read-only follow, IME once, key mode changes, large paste with split `ESC[201~`, focus, 4 wheel directions, unpressed tracking, partial writes, simultaneous queries, `99×31` resize, final `FINAL` + exit `7`.
8. **Pointer:** Two clicks + motion at `62.5`, `125`, `187.5 ms`; idle hold; cross-boundary drag; release elsewhere; reversed seeks; exact child reports verified separately.
9. **Spool repair:** Disconnect during live tail, spool body, between write and ACK, after ACK, during seal, and before exit; contiguous durable ACK across out-of-order holes; provisional tail discard; reopened parity vs uninterrupted capture.
10. **Resource use:** Idle size/mtime, busy TrueColor animation, scrolling console, agent output, peak RSS, allocations, wakeups, capture CPU, input latency, cold/hot seek latency.

---

## 12. Known Implementation Discrepancies & Separate Follow-On Work

Tracked separately from the four minimal §10.3 fixes:

1. **Legacy style rotation in `rle.rs`:** `Palette::select` currently rotates its `16` style slots move-to-front on hit (leftover from an older spec). Target design uses a deterministic payload-local style table with no inter-beat LRU state.
2. **Lost-chunk glyph resilience (§6.2):** Differentials rely on the glyph dictionary stored with their base full keyframe. Selecting Option 1 (chunk-start growing table) vs. Option 2 (Zstd append-only numbered-keyframe sidecar) remains separate work.
3. **Text selection & copy during rewind/pause:** Native TUI and web playback do not yet allow selecting and copying historical screen and scrollback text while rewound or paused.
4. **Playback speed & rewind activation fixes:** `vcr_shuttle` (`include/backmux/vcr.h:90-95`) starts at `1×` instead of `1/128×` / `-1/128×`, and `Prefix ,` (`src/console/mux_play.c:156`) opens paused while displaying `8x` instead of reversing immediately at `-8×`. Existing test assertions checking the old entry behavior must be updated explicitly when implementing this change.
5. **C/Rust process boundary, `RUN_BOUNDARY` & `.traj.zst`:** The native C broker still writes isolated `<= 16 KiB` Zstd frames in `src/term/output.c` alongside `<id>.pinot/`. Moving PTY ownership fully into Rust, appending restarts via `RUN_BOUNDARY` onto one continuous `<id>.pinot/` timeline, and introducing continuous-window `.traj.zst` remain separate follow-on work.
