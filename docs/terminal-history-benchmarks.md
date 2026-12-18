# Terminal history benchmarks

## Production verification

The Linux test build at Backmux `31e2a40a` and libth `8ef5dc49` passes the
17 checks that failed at `92dd2ed0`. The merged baseline used for the
before and after comparison was `f5c81625` with libth `dfce0194`.

The size advantage depends on the workload. **A screen that mostly redraws
unchanged content can take much less space than the terminal output before
compression.** A short spinner and plain text are counterexamples to a
general guarantee. Count both files when estimating persistent history.
Count live updates and the sealed chunk when estimating network traffic.

### Console output and screen recording

The console test writes a line and a spinner with ordinary output.
Carriage return and backspace move the cursor within that line.
The screen test first sends `ESC[1;1H`. That command selects screen
recording even on the primary screen. Both programs use the same
Backmux terminal connection.

The strict test plays the screen file alone and again with its companion
archive. The companion records the time when a screen span begins.
That can be partway through a beat. Both players must show the same
sequence of writes. They can reach a write at different times.

With libth `3ed3fa93`, the console test shows every step of both
12-step spinners and every letter of a 12-character line at 0.001×.
It checks immediate exit, a held process, pause and backward seeks.
The Backmux and HTML tests also cover a backspace followed by a return.
New recordings preserve the order of disjoint writes. Older recordings
can lack this information.

### Console storage experiment

The [beat experiment](../experiments/terminal-history/console.rs) keeps
the output bytes in order. Each nonempty beat starts with two variable-length
integers giving the elapsed beats and byte count. Empty beats add no bytes.
The experiment compares all decoded output bytes and beat numbers.
A test splits a UTF-8 character across two nonempty beats.

| One synthetic beat | Output | Before compression | Compressed packet | Encoding time |
| --- | ---: | ---: | ---: | ---: |
| 1,536 spinner steps | 3,072 B | 3,075 B | 47 B | 89 ns |
| 128 lines | 6,400 B | 6,403 B | 227 B | 118 ns |

Times average 1,000 in-memory encodes on one Linux run. They exclude
parsing, compression and I/O. The packet uses the libth level 12 packet
compressor. These counts exclude archive framing and indexes. Production
still uses THST version 4 for console text.

In one production spinner recording, the two line indexes accounted for
100,320 of 111,696 bytes. Each index stored 1,537 entries, including
the line ending. The 1,536 glyph bytes occupied 21 compressed bytes.
Writing the same glyph 1,536 times instead produced a 2,413-byte recording
after the change to skip identical writes.

### Verify production paths

```sh
make backmux
BACKMUX_TEST_BIN="$PWD/backmux" experiments/terminal-history/run.sh --capture --strict
BACKMUX_TEST_BIN="$PWD/backmux" python3 experiments/terminal-history/storage.py
cargo run --locked --release -p libth --example ordered_cost
cargo test --locked -p libth --test rec6_ordered --test rec6_stream --test rec5_presentation
```

- The two no-delay spinner variants, a 12-character line and three disjoint
  rows all preserve arrival order. The probe tests each through libth and
  a real PTY with a full interval and an early exit. It checks fractional
  playback at 0.001× and pause. Explicit atomic redraws are controls.
- The original multi-row wrap failure now returns `111`. Additional cases
  cover mixed hard and soft breaks (`101`) and displacement of 65 rows.
- `make test` includes strict capture, a Backmux player pause on the
  intermediate text `ab`, and a JS check of all intermediate frames after
  immediate exit. The dual-pane test forces each redraw through separate
  4,096-byte broker reads. The two panes scroll independently and reverse.
- The live socket test requires the final seal before End. The Rust and JS
  clients apply the final writes after the last live publication. The
  benchmark compares all six screen layers, cursor, active buffer and
  metadata at each beat against the receiver and a reopened archive in
  reverse order.

### Measure the production PTY recorder

The [storage probe](../experiments/terminal-history/storage.py) sends
synthetic bytes to an 80 × 16 PTY. It disables newline expansion for
the CRLF fixture. Each
row is one separate run. Raw screen bytes include the file header, chunk
headers, expanded chunk lengths and file index. The logical and span
archive (`.thst`) is measured as stored. The combined column adds it to
the stored `.th5`. The separate Backmux `.log` column shows the actual
stored output log for comparison. The totals exclude snapshots, indexes
outside the two history files and process metadata. File sizes can vary
with read timing and beat alignment.

| Workload | PTY bytes | Raw .th5 | Stored .th5 | Stored .thst | Combined | Stored .log |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Plain lines | 6,400 | 36 | 36 | 12,649 | 12,685 | 353 |
| Console spinner | 3,072 | 36 | 36 | 111,663 | 111,699 | 25 |
| Repeated identical writes | 3,072 | 36 | 36 | 2,376 | 2,412 | 19 |
| Screen spinner | 3,078 | 6,297 | 156 | 3,194 | 3,350 | 31 |
| Mostly unchanged redraw | 177,024 | 9,902 | 493 | 3,194 | 3,687 | 17,411 |
| Dense redraw | 177,024 | 142,174 | 3,144 | 3,194 | 6,338 | 24,515 |

The baseline used 12,805 bytes for plain lines and 3,471 for the screen spinner.
The redraws used 4,839 and 8,203 bytes. Plain lines use the logical archive. The 36-byte screen file
has no screen data. Two 128-entry index leaves alone account for 8,208
payload bytes in this logical fixture. A short spatial run also pays for
the initial logical span, span transitions, state records and commit
locators. Closing an already published run now saves 120 bytes.

### Measure the encoder and transport

The [libth example](../crates/libth/examples/ordered_cost.rs) generates
128 beats at fixed timestamps. It submits single cells to the recorder,
polls one subscriber per beat and sends the seal and End. Its ASCII case
explicitly exercises screen recording with scroll operations, unlike the
plain logical lines above. The comparison uses atomic updates for each
redraw or spinner step. Both modes use the same encoder build.

| Workload | Input | Raw THK6 | Raw T6 | T6 level 1 | .th5 level 12 | Atomic CPU µs | Ordered CPU µs |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Spinner | 3,072 | 6,358 | 16,172 | 9,901 | 150 | 1,457 | 597 |
| ASCII screen | 6,400 | 8,297 | 19,032 | 11,091 | 467 | 1,553 | 1,241 |
| Mostly unchanged redraw | 177,024 | 9,832 | 23,121 | 12,782 | 449 | 35,751 | 34,479 |
| Dense redraw | 177,024 | 142,104 | 287,792 | 38,472 | 3,133 | 44,963 | 37,157 |

CPU is the median of five runs on the test host. It includes motion search
and sealing, excluding fixture generation, packet encoding, compression,
disk I/O and verification. Raw THK6 counts complete chunks. T6 counts
framed server packets including hello, bootstrap and complete sealed
archive data after the live deltas. It excludes the optional greeting and
network headers. The delivery of a complete chunk explains why dense
traffic can exceed input size. Applying existing packet compression to
sealed chunks reduced level 1 dense traffic from 174,890 to 38,472 bytes.

### Limits of this verification

These tests exercise existing V6 glyph, pen, repeat, scroll and region
operations. The XOR payload trials, longest-up glyph rotation, sparse
truecolor layers and non-row-aligned soft-wrap inference below remain
experiments. Row comparison spans reads within a beat. Explicit scrolls,
screen changes, publication requests, the staging bound and beat boundaries
can end a comparison. The 65-row test verifies the wrap mask across two
scroll operations. It does not require a single atomic scroll across them.
A stopped compositor gives connected subscribers a shared 250 ms deadline
to drain outstanding output. A stalled receiver can observe EOF without
End. The size figures cover synthetic fixtures only.

## Original experiments

Backmux grouped a 12-character line into one playback step. The same terminal preserved all 12 spinner ticks in the complete beat.
Splitting a scrolling redraw into four batches also split one region into four overlapping regions.

These measurements use Backmux `e80a2145` and libth `dfce0194` on Linux.
The [proposal](terminal-history-proposal.md) describes the intended behavior.
The experiments leave the production format and readers unchanged.

## Reproduce the measurements

Run these commands from the Backmux repository root with the pinned libth submodule initialized.

```sh
git submodule status
backmux --version
experiments/terminal-history/run.sh
experiments/terminal-history/run.sh --capture
experiments/terminal-history/run.sh --capture --strict
```

The default run builds libth and exercises deterministic fixtures.
The optional `--capture` run also starts short-lived processes in isolated Backmux stores.
It requires Python 3 and uses `BACKMUX_TEST_BIN` or the `backmux` on the search path.
The script removes its temporary recordings on exit.

The default run reports differences from the proposal. Failed round trips, unexpected final cells and inconsistent backward seeks fail the experiment.
Add `--strict` to fail on missing intermediate states, pause differences or missing wrap flags.
On the measured build, strict mode reports eight cases without terminal capture and 17 with capture.
Several cases expose the same behavior. An explicitly grouped update serves as a control and does not count toward that total.

## Distinguish recording from playback

The [playback experiment](../experiments/terminal-history/playback.rs) writes each terminal sequence in one system call.
It positions the cursor explicitly to exercise screen recording. The spinner repeats `|/-\` three times, with no delay between writes.
The program either exits immediately or stays open for 150 milliseconds after the last write.
The operating system can split a write across pseudoterminal (PTY) reads.

The experiment compares the following views of each recording.

1. Sample [Recording::seek_spread](../crates/libth/src/rec/file.rs) through the full final beat at 256 intervals per beat.
   This exposes the intermediate states available to a reader, even beyond an early exit.
2. Advance [NativePlayer](../crates/libth/src/rec/native_player.rs) at 0.001× using virtual 16-millisecond ticks.
   Each tick advances the recording by 16 microseconds. Compare the watched cells against the expected state after each write.
3. Seek backward to every observed transition. Verify that the same cells appear again.
4. Pause at the first transition before the recording ends. Check whether the displayed glyphs stay in place.

| Input | Expected states | Full beat | Native playback | Complete screen file |
|---|---:|---:|---:|---:|
| Carriage return spinner, held open | 12 | 12 | 12 | 156 B |
| Backspace spinner, held open | 12 | 12 | 12 | 156 B |
| Carriage return spinner, immediate exit | 12 | 12 | 2 | 156 B |
| Twelve adjacent letters, held open | 12 | 1 | 1 | 152 B |
| Writes to rows 5, 1 and 3, held open | 3 | 1 | 1 | 154 B |
| Direct recorder, one change per tick, two beats long | 12 | 12 | 12 | 144 B |
| Direct recorder, one change per tick, quarter-beat duration | 12 | 12 | 3 | 144 B |
| Direct recorder, one explicit group for all ticks | 12 | 1 | 1 | 128 B |

Immediate exit produced one to three visible spinner states across runs. Process duration varies.
The direct quarter-beat case fixes the duration at 15.625 milliseconds.
All rows measure the spatial `.th5` recording. The logical `.thst` archive, browser and rendered Backmux pane require separate tests.

### Three independent causes

- **Grouping.** [read_batch_touch](../src/console/record_moves.c) starts a change for disjoint writes and ends it before a repeated destination.
  [MotionStage::commit](../crates/libth/src/rec/motion_stage.rs) visits dirty rows in screen order.
  [walk_beat](../crates/libth/src/rec/play.rs) counts the entire `OP_ONE` group as one step, as specified in libth A26.
  The spinner forces overlap. The letters and separate rows do not.
- **Short final beat.** The reader spreads steps over 62.5 milliseconds. The native player reaches the file's end earlier and displays the final state.
  The trial divides the available interval among retained cell mutations. It recovered each tested state for full and quarter beats.
- **Pause.** The native player's `refresh_state` requires active playback for a partial beat.
  Pausing the held spinner at its first tick displayed the final glyph.
  The [Backmux pane](../src/console/mux_play.c) uses a different condition based on the playhead position.
  The native pause result applies only to that player.

The XOR trial feeds the same bytes at every fixed batch size from one byte through the full input.
It checks byte equality, each mutation in arrival order, the final cursor and reverse reconstruction.
Its small parser recognizes only the fixture controls. Individual cell times remain estimates.

## Scroll regions and soft wrap

The [scroll experiment](../experiments/terminal-history/scroll.rs) redraws a 32-column, 16-row band of deterministic letters.
Each row advances by one row except where specified. Both snapshots round-trip through the packed production chunk.
Update bytes exclude the initial drawing. Chunk sizes include it, the keyframe, framing and scroll index.
The final column uses libth's level 12 compression.

| Redraw | Inferred regions | Raw update | Raw chunk | Packed chunk |
|---|---:|---:|---:|---:|
| All rows together | 1 | 42 B | 674 B | 490 B |
| Four rows per change | 4 | 174 B | 836 B | 549 B |
| One row per change | 0 | 562 B | 1,181 B | 521 B |
| All rows with three stationary reverse-video bars | 1 | 258 B | 902 B | 532 B |
| Two 32-column panes with independent shifts | 2 | 1,109 B | 2,283 B | 618 B |
| Seven-cell shift in continuously wrapped text | 0 | 535 B | 1,154 B | 507 B |

The four batches yielded inclusive row ranges 0–4, 4–8, 8–12 and 12–15.
This reproduces fragmentation without reverse video. It does not establish the cause of a particular earlier recording.

For the wrap test, the program writes 129 letters across 32 columns and scrolls three rows upward.
Three single-row scrolls preserved all three wrap flags (`111`). One three-row scroll preserved only the last flag (`100`).
[record_moves_rows](../src/console/record_moves.c) checks only the first surviving row and sets bit `up - 1`.
A direct [scroll_rows](../crates/libth/src/rec/recorder.rs) call preserved the supplied mixed mask `101` after packing and decoding.

### Trial for a known region

The trial samples the left, middle and right columns across eight rows.
It checks offsets up to half the band and compares every overlapping glyph before accepting a unique match.
A non-row offset requires continuous wrapping. The checks reject an intervening hard break, an unsampled edit, ambiguous periodic text and unchanged input.

The patch carries a two-byte shift, new glyphs and attribute XOR runs.
A one-row shift used 34 bytes. Fixed reverse-video bars increased that to 49 bytes. A seven-cell shift used nine bytes.
These sizes exclude region discovery, wrap metadata, timing, displaced history and framing.
The patch reconstructs the final band only. Replacing an ordered redraw with this patch alone would lose intermediate writes.

### Separate ordered writes from motion detection

A second trial writes the reverse-video fixture from bottom to top using direct recorder calls.
After the beat, it passes the original screen and completed rows to [find_all_scrolls](../crates/libth/src/rec/motion_rect.rs).
The detector identified one 32-column, 16-row region with a one-row upward shift in every case.
The trial keeps that result in memory. The measured chunks contain no scroll reference or displaced-row index for this update.

The reader exposed all 491 changed cells in arrival order at every batch size.
The trial checks each displayed glyph, attribute and cursor after every visible write.
It compares the number of changes shown and the cursor at 2,048 evenly spaced positions in the beat.

| Cells per input batch | Raw update including beat marker | Packed chunk | Positions differing from 512-cell input |
|---:|---:|---:|---:|
| 1 | 609 B | 628 B | 868 |
| 13 | 575 B | 563 B | 868 |
| 128 | 572 B | 541 B | 0 |
| 512 | 572 B | 541 B | 0 |

The glyph XOR stream was byte-identical for all four input sizes. The attributes remained fixed at each destination.
This establishes that motion detection can use a separate view of this redraw.
It leaves open how to store an inferred region and recover the evicted content without altering playback.

### Recognize an existing region across soft wraps

The [similarity trial](../experiments/terminal-history/similarity.rs) uses 32 logical log lines with three changing serial numbers per line.
The old layout wraps at 17 columns. The new layout wraps at 23 columns after a three-line scroll.
The fixture supplies the region and continuation flags. It joins soft wraps without adding spaces and preserves hard breaks.

On these unwrapped rows, libth reported seven overlapping rectangles for four-row batches, four for eight-row batches and one for all 32 rows.
Every rectangle had the same three-line displacement.

The [log filter](../crates/libth/src/search/profile.rs) compares up to 64 distinct lowercase ASCII alphanumeric terms using a Dice threshold of 0.45.
It ignores single-character terms and word order. The test also tries a 32-bit hash of ordered samples.
Each sample takes the first non-whitespace byte from one interval of the logical line and includes its offset.
Empty intervals contribute nothing.

| Candidate test | Pairs proposed | Exact matches | Nanoseconds per line on one run |
|---|---:|---:|---:|
| Log filter word profile | 1,024 | 29 | 141 |
| 4 intervals | 102 | 29 | 11 |
| 8 intervals | 29 | 29 | 22 |
| 12 intervals | 102 | 29 | 33 |
| 16 intervals | 29 | 29 | 45 |

Times cover profile construction or sample selection and hashing after unwrapping. They exclude matching, verification and region discovery.
The median covers seven runs of 256 passes over the old lines. Sample placement affected which serial digits contributed.
Eight intervals worked for this fixture. The best sample count for other layouts remains unknown.

The trial retains the previous logical lines across batches. It needs two unique exact matches with a consistent nonzero displacement.
It checks the entire overlap before accepting the shift. All 32 batch sizes recovered the shift in both directions.
Mixed shifts, stationary text and repeated identical lines produced no decision.
This ASCII trial tests continuity within known bounds. It leaves column discovery, incomplete lines at viewport edges and edited content open.

## Size comparisons

The following trials use one in-memory [stream packet](../crates/libth/src/rec/stream/wire.rs) per payload.
The harness requests level 12 compression and checks that each decoded packet matches the original.
Raw counts exclude packet framing. Packed counts include framing.
These are synthetic payload comparisons. They cannot predict complete recording sizes.

### Ordered glyph updates

The [redraw experiment](../experiments/terminal-history/redraw.rs) starts both encoders from the same initial line.
It excludes initialization, keyframes and atomic grouping. It verifies the same cursor and glyphs after every redraw.
A gap separates two changing letters with unchanged cells. The bottom-up row uses the separate scroll fixture.

| Workload | Format 6 raw | XOR raw | Format 6 packed | XOR packed |
|---|---:|---:|---:|---:|
| 1,000 identical redraws | 0 B | 0 B | No packet | No packet |
| 1,024 spinner replacements | 4,096 B | 4,096 B | 53 B | 53 B |
| 256 redraws, no gap | 1,280 B | 1,280 B | 206 B | 126 B |
| 256 redraws, one unchanged cell | 1,536 B | 2,048 B | 211 B | 133 B |
| 256 redraws, two unchanged cells | 1,792 B | 2,048 B | 218 B | 130 B |
| 256 redraws, three unchanged cells | 2,048 B | 2,048 B | 225 B | 133 B |
| Bottom-up redraw, 512-cell batch, excluding beat marker | 571 B | 596 B | 426 B | 474 B |
| 256 alternating runs of 64 identical letters | 1,536 B | 17,152 B | 48 B | 46 B |

The [Format 6 writer](../crates/libth/src/rec/moves.rs) may repeat up to two unchanged cells between mutations to avoid a jump.
The trial skips them and emits a jump when needed.
A trial three-byte repeat instruction reduced the alternating runs to 1,536 raw bytes and 42 packed bytes.
Expansion restores every original XOR in order. Escaping a single `0xff` costs two additional bytes.

The earlier 66-byte spinner result included two grouping bytes per replacement.
Direct writes removed that difference. A separate direct test preserved six foreground, background and style transitions while omitting one identical redraw.

### Longest-up glyph map

The [map trial](../experiments/terminal-history/glyphs.rs) replaces one entry in a full 160-entry map at each of 256 boundaries.
Each update retains the surviving order and translates both screens before applying the next glyph XOR.
The test reconstructs six positions from the initial map, including backward seeks.
The comparison excludes the shared initial map and the cell XORs.

| Trial representation | Raw | Packed |
|---|---:|---:|
| Send every complete map | 164,352 B | 2,004 B |
| Send removal and addition only | 1,792 B | 329 B |

Both rows use the trial map encoding. Production libth also has inline glyph definitions and dependent chunks.
Overflow beyond 160 live custom glyphs remains open.

### Truecolor allocation

The [color trial](../experiments/terminal-history/color.rs) allocates a literal color plane on a complete truecolor selection.
The sparse variant writes the mask and one exact red, green and blue triple per set bit.
A selection followed by a reset still produces the mask. The earlier 76-byte indexed frame needs no literal plane.

Each test packs 64 keyframes of one 64-cell layer together. All dense payloads contain 17,664 bytes.
Each restored sparse layer must match the dense layer, including its pen and default mask.

| Literal cells per frame | Sparse raw | Dense packed | Sparse packed |
|---:|---:|---:|---:|
| 0 | 5,376 B | 110 B | 106 B |
| 1 | 5,568 B | 901 B | 588 B |
| 8 | 6,912 B | 2,467 B | 1,714 B |
| 32 | 11,520 B | 6,216 B | 5,484 B |
| 64 | 17,664 B | 9,443 B | 9,443 B |

## Proposed next experiment

Extend the independent detector to store a reference to the screen before the first affected write.
Count visible mutations independently of cursor jump and repeat encoding.
Test the same redraw at multiple read sizes against both the intermediate states and the displaced rows.
Require a seek to reproduce the cursor, glyphs, colors, attributes and wrap flags at each step.
Measure the resulting complete chunks before selecting any new production representation.
