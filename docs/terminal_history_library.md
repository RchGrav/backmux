# Terminal recordings

Backmux records terminal screen changes into its terminal history archive.
A recording retains timestamps even when the screen is idle. Playback uses
the recorded cursor position and visibility. While it plays, the changes
recorded in each 62.5 ms beat are shown one after another across the beat,
in the order the program made them. Pausing keeps the selected step. A
screen redrawn after a clear, or drawn in a synchronized update, is
recorded as one change and shown at once.

## Find and play a recording

1. Run `backmux manager runs NAME` to list the available runs.
2. Run `backmux manager play NAME RUN` to open playback at the selected run.
3. Use the playback keys listed by `backmux help playback`. `[` and `]` change
   runs, and Enter or Esc closes playback.

In the terminal, press **Ctrl-Space**, then **,** to open the active pane’s recording
paused at the end. Press **,** again to rewind or **Esc** to return to live output. Drag on the progress bar to seek to a point in the recording.

## Scroll during playback

Use the wheel over the terminal to read earlier output. Playback continues
at the selected speed and direction. Scroll down to the current frame to
follow the output again.

- When the program has mouse reporting enabled, the wheel scrolls the
  recorded region under the pointer. Each region keeps its own position.
- Otherwise the whole terminal scrolls, including any input bar. The
  scrollbar at the right shows the available history and reading position.

The same controls work in HTML playback. A seek can move before the
output you were reading. Playback then shows the selected frame until
that output is available again.

## Export

| Format | Command | Result |
| --- | --- | --- |
| Archive | `backmux manager export NAME archive recording.thst` | A copy of the recording archive with all runs. |
| HTML | `backmux manager export NAME html recording.html RUN` | A standalone page with a player for one run. |
| MP4 | `backmux manager export NAME video recording.mp4 RUN` | A video of one run. Requires FFmpeg with the `libx264` encoder. |

The [offline demo](../player-demo/) shows all four displays and a scripted
opening. In Record Manager, type the filename before the extension. In the
full Save Export dialog, select the monitors to include and choose whether
to include search. The dialog always includes Terminal.

On the CLI, `--views` selects exactly what ships. Use `--views terminal
--no-filter` for a small page without search. Use `--views all` for every
display, or pass a list such as `--views terminal,wide --aspect 16:9`.
The default includes Terminal and Classic. Classic and Studio have 4:3
tubes. Wide has a 16:9 tube. Drag the monitor to turn it. The zoom button
switches between the whole monitor and a close-up of the glass. Settings
offers finer adjustments. With WebGL disabled, the monitor keeps its
shape and uses simpler screen effects.

Recorded screens keep their grid. In primary terminal history, a full-width
scroll from the first row with mouse reporting off fits the columns to the
display width. Click the grid and scroll up to read earlier rows. Alternate
screens and programs with mouse reporting keep the entire grid visible.

Logical lines
reflow as the window or font size changes. In Settings choose 8 to 128 px
or Fit, which uses the recorded terminal width or the widest line when no
width is recorded. The CLI and Save Export default to Fit. Save Export remembers your choice.
The jog slider pauses at center. Move just off center for 0.0001×.
Halfway to either end gives 1×. The ends give 100× in reverse or forward. HTML exports also support separate control visibility, speed,
autoplay, loop and terminal behavior metadata (`data-agent-harness` and
`data-mouse-reporting`).

`backmux config set export-crt on|off` sets the initial CRT preference.
Use `--crt` or `--no-crt` for a single export. HTML can start in Terminal
when that view is included. MP4 renders the curved tube, scanlines,
phosphor glow and bezel before encoding. Both use the Backmux palette.

The HTML player embeds no font. It draws text with fonts installed on the
viewing system, monospaced text fonts first, then symbol fonts, then the
color emoji fonts (Noto Color Emoji, Apple Color Emoji, Segoe UI Emoji). A
character that no installed font has shows as an empty box. Each character
is centered in its cells and narrowed to fit them. The player draws box
drawing (U+2500-257F), block elements (U+2580-259F), and Braille
(U+2800-28FF) as shapes that fill the cell, so that lines and blocks in
neighboring cells join, as the MP4 renderer does.

For an HTML or video clip, give the start and end in elapsed seconds after
the run number. See `backmux help manager` for the full command reference.

A new recording is not kept: `purge` removes it once the process has
ended. Run `backmux manager protect NAME recording` to keep it.

## Implementation

The history library specification describes the archive format, keyframes,
and playback timing. [libth specification](https://github.com/RchGrav/libth/blob/main/SPEC.md)

libth is its own repository, [RchGrav/libth](https://github.com/RchGrav/libth).
Backmux checks it out at `crates/libth` as a git submodule, so a Backmux
checkout has the specification at `crates/libth/SPEC.md`.
