# FluiTTY Reversible Terminal Transport, Recording & Playback Specification

> **Single Authoritative Specification:** **[blood/fluitty/SPEC.md](../blood/fluitty/SPEC.md)**
> **Mandatory Pre-Change Audit & Parked Features Ledger:** **[blood/fluitty/AUDIT-AND-FEATURES.md](../blood/fluitty/AUDIT-AND-FEATURES.md)**

This file replaces the retired `PINOT002` / `PNCH008` specification and redirects all repository and agent references exclusively to **[blood/fluitty/SPEC.md](../blood/fluitty/SPEC.md)**. Do not maintain a second copy of format rules here.

---

## 1. Active Canonical Architecture (Plain-English Summary of `blood/fluitty/SPEC.md`)

1. **Standard VT Buffers Only (Zero Artificial Screen Slicing):**
   - A terminal has only its **Primary 2D screen**, its **Alternate 2D screen**, and **Primary Scrollback** (rows pushed off row `0` of the primary screen, including top-anchored scroll regions `0..bottom` scrolling above static bottom rows).
   - `[Primary Scrollback + Primary Screen]` forms one continuous vertical document. User scrolling simply shifts the viewer's window along that document and is **100% independent of primary-buffer updates** (inbound primary writes, clears, or sync frames never bottom-pin, clamp scrollback, or exit an active scrollback view).
   - Live PTY output is observed passively and **never mutated or rewritten**.

2. **Two-Cursor Relative Moves, Self-Inverse Cell XOR & `0 B` False Damage:**
   - Identical cell writes (`old_cell == new_cell`) emit **0 bytes** and do not move the recording cursor.
   - `true_cursor` tracks the VT cursor; `pen_cursor` moves only when genuine cell damage occurs, using reversible orthogonal relative moves (`0x80..=0xBF`, `0xF1`, `0xF2` `hdr ^ 0x40`). Non-reversible `\r` and `\r\n` jumps are banned.
   - Damaged cells emit `old_cell XOR new_cell`. Clearing a cell back to `NUL` (`0x00`, distinct from printed space `' '` = `0x20`) XORs the existing character with itself ("whiteout tape").

3. **`16 Hz` Maximum Capture Timing (`3,840` Beats per 4 Minutes):**
   - Capture ticks at **`16 Hz` (`62.5 ms`)** and **never** indexes or timestamps anything finer. Idle beats emit **0 bytes**.
   - Intra-beat mutations are stored strictly in execution order; `64` cycles/beat (`1x`, power-of-two scaled by playback speed) is purely a private player presentation divider.
   - Pointer clicks/buttons align to `16 Hz` beat ends; pointer motion between clicks is Bezier-interpolated across touched cells.

4. **Inline Sync Holds & Universal Single-Opcode Buffer Swaps:**
   - Inline synchronized-output hold/release markers (`?2026h` / `?2026l`) are preserved intact so playback never tears or dumps scrolling mid-repaint, with zero harness-specific multi-opcode sequence fingerprinting.
   - Screen clear (`CSI 2 J`) swaps in a fresh working screen while keeping the old screen in memory as the inbound XOR target.
   - Scrollback clear (`CSI 3 J`) **never** deletes saved scrollback; it swaps in a fresh working scrollback buffer and matches incoming lines from the top (prefix hash + ordered LCS) against retained scrollback buffers, reusing a match or populating an additional scrollback buffer when unmatched.

5. **Separate Zero-Timecode Master Scrollback (`FLTSB001`) & Single-Cell Spinners:**
   - Master scrollback lives in a separate `FLTSB001` file outside `FLTCHK01` Zstd blocks with **zero timecodes**, storing one canonical copy of each line extended monotonically to the widest length observed during the session (fitting narrower truncated lines via printable-char XOR + whiteout tape + 1-byte `0xF6 WIPE_TO_EOL`).
   - Spinners are detected strictly **per single cell** and stored in `GlyphTable` as direct `(glyphs, interticks)` arrays (`0 B` steady-state screen cost, $O(1)$ direct character lookup on seek).

6. **Self-Contained `FLTCHK01` Chunks & Compositor-Only Diagnostic Floating Window:**
   - Frame `0` (`t = 0`) is implicitly all-`0` (`0 B`). Every ~4-minute (`64 KiB..256 KiB`) `FLTCHK01` chunk starts in a **Full Keyframe**; intra-file keyframes emit **only** when `run_bytes_since_last_kf > new_kf_bytes`.
   - Every `16` beats (`1,000 ms` on the monotonic session clock), capture records one signed 3-byte `i24` differential (`pty_bytes - raw_pre_zstd_fluitty_bytes`), driving the compositor-only borderless floating `Ratio` window (`1s`, `1m`, `Tot` ratios & exact byte counts + the 12-character **Zero-Center Bipolar Rate-of-Change Delta Gauge** on a $2^{\text{block}}$ octave velocity scale, delayed `1` second for `60fps` linear interpolation).

---

## 2. Permanently Banned Legacy `PINOT002` / `PNCH008` Rules (NEVER Reintroduce)

Every item below belonged to the retired `PINOT002` / `PNCH008` design and is **permanently prohibited**:

- **`0x13 SubBeat` containers, subbeat indices, microsecond spinner dwell strings, or floating-point math (`f32`/`f64`)** in capture.
- **Three-Zone primary-buffer slicing (`ThreeZones`, `detect_chatline_floor`, `>= 5`-row bottom chatbox heuristics, `upward_reach` band ratchets, `h_spatial` / `h_logical` splitting).**
- **`PINNED_BOTTOM` or coupling primary-buffer updates to user scrollback position** (primary updates must never bottom-pin or exit scrollback).
- **Two-buffer `> 50%` cascade keyframe promotion (`2 * direct > kf`)** or **`Spare Keyframe` (`key M.1`, `SPARE_KEYFRAME`)** cross-chunk dependencies.
- **`1D Carry-EOL` (`PNLG`), `PNUN` undo arenas, `16`-slot LRU-evicted `thalt` caps, or `1024× IdleSkip` chunk-0 replay catch-up.**
- **Multi-cell or named-animation ("Larson scanner") spinner special cases.**
