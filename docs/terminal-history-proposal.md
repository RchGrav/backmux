# Terminal history proposal

This draft records the proposed playback rules and the December 17, 2026 experiments.
The [libth specification](../crates/libth/SPEC.md) describes the existing format.
This draft assigns no production opcodes and changes no file or wire version.

## Record operations in arrival order

A beat lasts 62.5 ms. The wire cadence is 16 beats per second.
Keep the ordered terminal operations within each beat. A read from a pseudoterminal (PTY) has no playback meaning.
Splitting the same timed operations across reads must yield the same history.

For ordinary output, compare each destination cell with its value immediately before the write.
Keep the glyph, foreground, background and other attributes in separate layers.
Record the exclusive OR (XOR) of the previous and incoming values in each changed layer.
The proposed common case uses one byte for a glyph ID and one byte for an indexed color.
A color-only or style-only write still changes the cell.

A write that leaves every layer unchanged is **false destruction**.
Keep the terminal's actual cursor position in memory. Maintain a second position that describes where replay arrives from the emitted operations.

1. Apply cursor controls to the actual cursor.
2. On false destruction, advance the actual cursor as the terminal would. Emit nothing. Leave the replay cursor alone.
3. Before a genuine mutation, emit a jump only if the replay cursor would write to the wrong cell.
4. Emit the layer deltas. A normal one-column write advances both cursors implicitly.
5. At the beat boundary, preserve a different resting cursor position with one jump. Drop the intermediate travel through identical cells.

For example, start with both cursors after `HELLO`. Return to the first column and write `HELLO!`.
The first five writes emit nothing. Both cursors agree at the exclamation point. Only its glyph delta remains.
If the redraw stops after `HE`, preserve the final position once.

Keep both operations in a sequence such as A → B → A. A net XOR of zero would destroy the intermediate B.
Preserve row order even when a program visits rows 19, 3 and 9 in that order.
A scroll detector may examine several rows. Its scan order cannot replace the program's write order.

Playback distributes the retained operations across their beat. Individual times within the beat are estimates.
Pause and seek must select the same intermediate state as forward playback.
Applying a cell XOR again undoes its effect in the same map.
Reverse playback also needs the location, operation boundaries, cursor state and any displaced scroll content.

## Address the screen

The size and a position on that screen have different encodings.
Record the dimensions at each independent starting point and resize.
Keep both dimensions available throughout decoding. Width and height cannot be recovered from area alone.

The experiment uses zero-based coordinates. A jump marker identifies the operation separately from its address. It derives the address width from the active dimensions.
Both ends use the new width immediately after the resize. A jump needs no width flag.

```text
N = rows × columns
index = row × columns + column
row = index div columns
column = index mod columns
```

| Cells in the grid | Address bytes | Example in columns × rows |
|---:|---:|---|
| 1–65,536 | 2 | 512 × 128 or 480 × 135 |
| 65,537–16,777,216 | 3 | 4,000 × 2,000 or 32,768 × 512 |
| 16,777,217–4,294,836,225 | 4 | 65,281 × 257 or 65,535 × 65,535 |

Use unsigned arithmetic with room for the product. Validate the dimensions before allocation.
Reject addresses outside the grid. Require a known, positive size before decoding a cell address.
The final cell uses the highest index, including 0xffff on a 65,536-cell grid.
Keep pending wrap separate. The position just beyond the right margin would otherwise alias the next row.

A fixed three-byte size field can encode 512 rows and 32,768 columns with nine and fifteen bits for the dimensions minus one.
That split excludes a 1,000 × 1,000 grid. The proposal retains the separate variable-length dimensions in [libth keyframes](../crates/libth/src/rec/frame.rs).
A 3840 × 2160 display divided into 512 × 128 cells allows 7.5 × 16.875 pixels per cell before window controls.
With 8 × 16 cells the same rectangle holds 480 × 135 cells. Both use two-byte addresses.

### Resource limits

Addressability gives no guarantee that a renderer can allocate the screen.
[Backmux size validation](../src/core/util.c) currently uses a [1,000-cell limit per axis](../include/backmux/config.h).
The [libth keyframe decoder](../crates/libth/src/rec/frame.rs) caps a grid at 4,194,304 cells.
These limits remain in force. A 4,000 × 2,000 grid fits a three-byte address and exceeds both limits.
The experiments make no throughput or rendering claims for large grids.

## Longest-up glyph map

Keep the previous and current maps in memory. Reserve stable IDs for the empty cell and printable ASCII.
An independent decoding point must supply the initial mapping or a way to reconstruct it.
Dependent updates carry only removals and additions. Omit unchanged updates.

1. Identify removals by their IDs in the previous map. Keep every glyph referenced in either terminal buffer.
2. Compact the survivors in their previous order. Each survivor moves down by the number of removed IDs below it.
3. Append new glyphs in transmitted order. Both ends derive the same IDs.
4. Translate references in the primary and alternate screens before computing the next XOR. Renumbering emits no cell mutation.
5. When reversing across the boundary, recover the previous map before interpreting earlier operations.

| ID | Previous | Current |
|---:|:---:|:---:|
| 96 | │ | │ |
| 97 | ⠋ | ─ |
| 98 | ─ | ┌ |
| 99 | ⠙ | ┐ |
| 100 | ┌ | ◆ |
| 101 | ┐ | ● |

Removing 97 and 99 and appending ◆ and ● produces the current map.
The line at old ID 98 now has ID 97. An identical redraw still has a zero delta.
Repeated compaction favors long-lived entries. Frequency ranking is a separate policy.

Two maps permit an immediate reversal. Older transitions need a retained mapping or replay from an independent starting point.
Removed IDs alone cannot recover discarded UTF-8 definitions.

## Start truecolor capture on a truecolor sequence

A complete truecolor sequence triggers allocation for the affected color layer immediately.
For example, `38;2;R;G;B` selects foreground RGB and `48;2;R;G;B` selects background RGB.
Use the [terminal parser's color selections](../third_party/libvterm/src/pen.c). A sequence can span several PTY reads.

1. On the first truecolor selection, allocate the extra storage and start a keyframe for the affected color layer.
   Preserve existing indexed and default colors. Record the exact RGB selection even if no cell has been painted yet.
2. Keep the layer active for every frame containing a truecolor selection.
   A repeated selection, an exact palette match or a reset in the same frame still counts.
   Do not sample colors, search the palette or wait for a changed cell.
3. Include the active RGB state in subsequent color keyframes. Keep foreground and background independent.
   Preserve earlier keyframes so seeking back across a transition restores the original values.
4. When a frame has no truecolor selection, check whether the state still needs RGB.
   Return to compact keyframes once that state no longer depends on the extra data.

False destruction applies to cell mutations. It has no effect on the decision to allocate or capture a color layer.
A literal red stays literal even when an indexed red currently looks identical.
The extra keyframe bytes are a cost of preserving the application's output.

### When a frame has no new sequence

The trial keeps RGB while the active pen selects it or any retained cell uses it.
A program can select RGB once and continue writing for many frames.
A reset changes future writes and leaves earlier cells on screen.
For example, select red, paint a letter, then reset the foreground.
The next keyframe still needs the red letter. Clearing that letter permits release if no other state needs RGB.

Production integration must also preserve saved pen state and both terminal buffers.
A source that supplies resolved screen snapshots alone cannot report a selection that paints nothing.
The [current screen adapter](../src/console/record_moves.c) reports the resulting cells.
The sequence trigger needs a parser event before that step.

## Mouse events

Keep the mouse trajectory and terminal operations ordered separately within a beat.
Movement leading to a button action ends at the action's recorded cell.
Apply the action at the end of the beat. Carry subsequent movement into the next beat.
Interpolate between recorded positions without moving the pointer past a pending action.

A matching press and release in one cell within one beat can represent a click if no intervening action or drag requires separate events.
Keep a held button across beats. Retain distinct wheel ticks and button transitions even when the pointer stays in one cell.

### Implemented behavior

[libth A53](../crates/libth/SPEC.md#a53-recorded-mouse-endpoints-and-playback-time) keeps one endpoint per active beat.
A click takes one beat. Further button actions take successive beats in arrival order.
Stopping capture extends the recording through any deferred beat that has yet to start.
The live program receives the original input. The recording samples consecutive wheel reports at their last position and direction.
Preserving each wheel tick separately remains a proposal.

[The browser test](../tests/check_html_chapters.cjs) measures the visible pointer tip during forward and reverse playback.
[The exit test](../tests/test_record_exports.sh) sends two clicks and a move before exit, then relaunches the process.
With `CHROMIUM` set and `playwright-core` available, it also checks the exported pages in Chromium.

## Experiment results

See the [recording benchmarks](terminal-history-benchmarks.md) for terminal capture, slow playback, scroll regions and compressed size comparisons.

Run from the Backmux repository root.

```sh
experiments/terminal-history/run.sh
python3 experiments/terminal-history/pty_size.py
```

The [address experiment](../experiments/terminal-history/address.rs) passed 46,243,638 address round trips across 21 synthetic grids.
It checked every address in the two- and three-byte examples and seven addresses per four-byte example.
A separate check decoded two-, three-, four- and two-byte addresses in sequence using the supplied grid sizes.
The separate [Linux PTY check](../experiments/terminal-history/pty_size.py) read back all eight requested sizes, including 65,535 × 65,535.
It set size metadata on an isolated PTY. No renderer or terminal screen allocation was involved.

The [cursor experiment](../experiments/terminal-history/main.rs) uses one glyph layer and a zero byte to introduce a little-endian address.
Every nonzero byte is a glyph XOR. This trial encoding leaves the full range of cell addresses available.
The comparison uses raw operation bytes before compression, excluding keyframes and container overhead.

| Synthetic input | Measured result |
|---|---|
| 1,000 identical redraws of five cells, each ending at the original cursor | 0 extra bytes |
| Append one new character there | 1 byte |
| End a partial identical redraw at a different column | 3 bytes including the jump marker |
| 11 replacements after the first spinner glyph | 44 bytes in the trial and 66 bytes with libth at `dfce019` |

The spinner uses one libth change per tick. The trial includes one jump marker, two address bytes and one delta per replacement.
It verifies each intermediate glyph and reverses the cell mutations. This comparison covers only the specified workload.

The [map experiment](../experiments/terminal-history/glyphs.rs) uses one byte per count, removed ID and UTF-8 length.
It reserves IDs 0–95 and tests 160 custom slots. It sends 12 bytes for the six-entry example, seven for one replacement in a full table, and zero for an unchanged table.
It rejects removal of a referenced glyph and tests remapping both screens.
The map trial measures the table independently of operation framing. The [existing move stream](../crates/libth/src/rec/moves.rs) reserves byte values 224–255 for instructions.

The [color experiment](../experiments/terminal-history/color.rs) round-trips synthetic keyframes for one 64-cell layer.
The compact payload contains 64 index bytes, eight default-mask bytes and four bytes for the selected color.
RGB adds an eight-byte mask and 192 bytes of literal color data. Payloads measure 76 and 276 bytes before compression.
The experiment uses payload length to identify the extra plane. These sizes exclude framing and heap overhead.

The checks cover all 256 palette indices, a split foreground sequence, a literal matching indexed red, a repeated selection and a reset without painting.
They also cover later writes with the selected color, retained cells after reset, independent background capture and restoring an older RGB keyframe.
The fixture recognizes only the tested semicolon-separated color sequences. It exercises one buffer and takes keyframes at explicit test boundaries.

## Decisions still open

- Choose framing for layer masks, color escapes, jumps, scrolls, explicit synchronized redraws and pending wrap.
- Specify wide cells, continuation cells, combining marks and automatic wrapping. Preserve each change to the displayed glyph.
- Set the map rotation and eviction policy. Define an overflow representation for more than 160 simultaneous custom glyphs.
- Bound the distance between independent decoding points. Test backward seeks and reconnects across several map transitions.
- Verify mouse ordering, style-only changes, resize replay and logical text with an integrated encoder and decoder.

See the [production verification](terminal-history-benchmarks.md#production-verification) for the implemented subset, reader coverage and remaining experiments.
