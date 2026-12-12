# Playback scrolling verification, 2026-12-12

This report covers playback changes after the [original installation and
verification](backmux_implementation_and_verification_20261212.md).
Backmux implementation `1cc9af6b3c4a3fcd27753e0cab94c7646e4328d0`
pins libth `d9f83312a087a2e50a5011831cc69b1d2b73a59b`.
The following Backmux commit adds this report.

## What changed

The previous players used one offset, stopped playback on wheel input
and discarded the offset as time advanced. A paused frame could show the
remainder of the beat. The screen hook dropped the column bounds of a
vertical move. That left no way to select between adjacent regions.

The native pane, Record Manager and HTML player now use the mouse
reporting bit at the selected operation. With reporting off the wheel
moves the terminal as a unit. With reporting on the wheel selects a
region by row and column. The agent flag does not select the model.
The terminal scrollbar overlays the right edge without changing the
grid. A native thumb on an occupied cell reverses its contrast to keep
the character visible.

The spatial reader selects index entries before the playhead's exclusive
operation position. Atomic changes appear together. A separate reader
retrieves displaced cells from the state before each move. Row
occurrences identify reading positions across output, reverse playback
and seeks. The logical reader uses the line and glyph position. See
[libth amendment A27](../crates/libth/SPEC.md) for the interfaces,
region markers and measurements.

## Installed application

I used the project build and `make install PREFIX=$HOME/.local`.
The shell resolved `backmux` to `/home/rich/.local/bin/backmux`,
version `0.5.0-1cc9af6`. Both the build and installation had SHA-256
`e2a48c0818b3bc9ed3929cadbb55d4dfdedf1c499103ab93b087f593d825141c`.
I checked the executable links for the nested interface and brokers
(PIDs 407118, 407123, 407124 and 407128) and Record Manager player
(407703). All matched the installed device 2096 and inode 209025.
A new recording of adjacent regions contained THK6 at offset 16.
The append call in record_moves.c passes BACKMUX_MOVES_LEVEL, defined
as 12 in console_internal.h. The magic does not encode the level.

I ended the isolated test workloads. Five processes in a separate
workspace still had the replaced executable open during verification.
They owned three Bash sessions, one running top. I left them running
to preserve those sessions. Existing interfaces can therefore still
show the earlier behavior. Installation did not change profiles,
layouts or recordings in that workspace.

## Observations

- **Gemini CLI 0.73.0.** A detached 100 by 32 terminal ran Backmux with
  an inner Bash shell. The authentication prompt retained some already
  visible shell rows. An upward wheel with empty history left the
  displayed content unchanged. For local help I used a placeholder key
  and a loopback endpoint. I did not send a model request. One upward
  wheel from Keyboard Shortcuts showed Windsurf, the shell command and
  the MCP description in live scrolling and native playback. Chromium
  showed Windsurf and the MCP description and returned to the shortcuts.
  Repeated upward input in native playback stopped at the Gemini banner
  without revealing earlier shell output.
- **Stacked regions.** A controlled PTY used rows 2–13 and 15–27
  with mouse reporting enabled. At 12 seconds the first visible rows
  in Chromium were UP038 and DOWN037. Scrolling the upper region showed
  UP035 and DOWN037. Scrolling the lower one showed UP035 and DOWN034.
  At 16 seconds both positions remained while READY changed to SECOND.
  The native pane showed the same sequence. In the native Record
  Manager I observed forward and reverse 1× indicators while scrolling.
  Reverse playback returned from SECOND to READY and a wheel over the
  upper region changed UP035 to UP032 while DOWN034 remained.
  Chromium kept the Pause button visible during both directions.
- **Mouse reporting off.** In the same export an upward wheel at
  30 seconds moved HEADER down three rows. DOWN084 remained first
  after seeking to 265 seconds. The scrollbar thumb shrank from
  16.67% to 13.76%. In a logical text export the top line stayed
  at 1061 as the thumb shrank from 36.89% to 18.72%. Native text
  playback showed 1068 before and after advancing to the final output.
  The two players used different text viewport heights.
- **Adjacent regions.** The [PTY fixture](../tests/adjacent_regions.py)
  uses left and right terminal margins. The installed player showed
  L30 and R30, then L27 and R30, then L27 and R27. The browser
  [wheel check](../tests/check_html_scrollback.cjs) also returned only
  the left region to L30. No terminal scrollbar appeared in this mode.

## Checks and limits

- All 110 libth tests passed. The [region tests](../crates/libth/tests/rec6_regions.rs)
  and [JavaScript check](../crates/libth/web/check_regions.js) select
  separate moves in one beat and cover direction changes, atomic
  scrolls, overlapping rectangles, resize, removal and discard.
  The Rust test also crosses a chunk boundary with repeated wide
  characters, color and soft wrapping.
- All 50 selected Backmux tests passed, including native playback,
  linked recordings, HTML export, session ownership and purge. The
  linked test now selects End before checking final output. The spinner
  check verifies that pausing preserves the selected step. I inspected
  the playback wheel hint at 80 and 100 columns. Backmux lint passed.
- The WebAssembly library built with one existing dead-code warning.
  Strict Clippy still reported the same 23 diagnostics as the baseline.
  I did not run every Backmux test or test macOS.
- Terminal output can omit region identities, stacking order and
  explicit removal. An unlabeled region is identified by its bounds.
  The smallest rectangle wins a hit, with the newest winning ties.
  Stable identity through an arbitrary relocation requires a host
  marker. The marker cases were tested with generated recordings.
  A repaint alone does not establish a discard. CSI 3 J explicitly
  discards saved screen history. Older files and clips provide only
  the references and content they contain.

## Follow-up verification of the full viewport

Backmux `81e22432e603585dba39873aa1d2426a9f17465f` pins libth
`3e9b553cfbe48d418de1286ae96c3d67719dcc80`. This build supersedes the
installation above. The installed executable and the build had SHA-256
`5e4ebbd6ee8403b29393b24d328dc53607de632035c842743c364d51e062552a`.
The installed Record Manager player at PID 424144 matched device 2096
and inode 209025.

The earlier checks tracked the first visible row. A comparison farther
down the terminal found that UP097 changed to UP110 while DOWN084 stayed
first. The lower rows still came from the advancing frame. The revised
players retain the exact operation and cell position of the wheel event.
They read the lower rows from that position while the history grows.
See libth amendment A28 for the behavior on reversal and resize.

I reopened the same recording in the installed player and exported it
again for Chromium. The native text in both regions matched across the
output burst while READY changed to SECOND outside them. With mouse
reporting off, all 30 rows in the 100 recorded columns matched before
and after the burst and after seeking back. I ignored trailing spaces.
Scrolling down to the edge restored the selected frame. Forward and
reverse indicators remained active during wheel input.

The browser test compared canvas pixel checksums. The first 27 rows
including both regions matched at 12 and 16 seconds. The whole terminal
matched at 30.42 and 265 seconds. The separate scrollbar thumb shrank
from 16.67% to 13.76%. The comparison excluded the CRT overlay and
cursor. The Rust and JavaScript regressions also checked a wheel event
partway through a repeated write.

All 110 libth tests and the 50 selected Backmux tests passed. The
WebAssembly build and Backmux lint passed. Strict Clippy reported the
same 23 diagnostics as the earlier build.
