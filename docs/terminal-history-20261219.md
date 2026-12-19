# Terminal recording verification, 2026-12-19

The [recording specification](../crates/libth/SPEC.md) describes the format.
This report records measurements with libth b64b605 in a Linux worktree.

## Replaying an existing ACP session

A private comparison replayed 6,203 visible transcript updates through
Backmux's ACP writer at their original timestamps. The original process
history occupied 85,010,567 bytes plus 127,443 bytes of closed screen data
and 11,774 bytes of open screen data. The old line journal repeatedly
stored revisions and updated its persistent index during incremental output.

The replay produced 214,612 bytes of screen data before Zstandard and
88,964 bytes stored, plus 72 bytes of process start and exit records.
The comparison sought to 103 sample times in ascending and descending
order using the respective readers. The primary grid's text and style
layers, dimensions, cursor, cursor flags and active buffer agreed at all
206 seeks. This sampled comparison covers a single session. The original
content and old decoder are excluded from this repository.

## Repeatable measurements

Run `BACKMUX_TEST_BIN="$PWD/backmux-test" bash experiments/terminal-history/run.sh --capture --strict`.
The storage check expands each chunk, includes framing, indexes and run
records, and lists the output log separately. Byte counts can vary with
read timing.

| Input | PTY bytes | Before Zstandard | Stored |
| --- | ---: | ---: | ---: |
| 128 lines | 6,400 | 8,052 | 535 |
| 1,536 spinner writes | 3,072 | 281 | 220 |
| 1,536 unchanged writes | 3,072 | 222 | 204 |
| 1,536 nonperiodic overwrites | 3,072 | 1,765 | 1,621 |
| Repeated redraw | 177,024 | 9,983 | 520 |
| Dense redraw | 177,024 | 142,255 | 2,677 |

The spinner test checks the sequence at 0.001× and in both directions
in the HTML reader. The idle test in `tests/test_record.sh` compares file
sizes and nanosecond modification times across 168 beats. The PTY test in
`crates/libth/tests/stream_pty.py` sends keyboard input, mouse events and a
resize, checks the final display and exit status, and compares both files.
It produced identical 277-byte recordings with a 257-byte open tail
unchanged over eight idle beats.

Gemini CLI 0.73.0 ran against a disabled local endpoint. Its local
`/help` output scrolled back to the banner and returned to the prompt
with Home and End. Wheel scrolling also retrieved earlier help text in
the paused pane recording. No model response was requested.

## Deployment

Restart existing brokers, compositors and remote holders to move them
to the new writer. Earlier recordings are outside this reader's format.
The installation does not delete them. The run metadata gap fields in
Backmux output are `runs_incomplete` and `runs_good_ns`. Screen and log
gaps remain independent.
