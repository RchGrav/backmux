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
3. Use the playback keys listed by `backmux help keys`. `[` and `]` change
   runs, and Enter or Esc closes playback.

In the terminal, press **Ctrl-Space**, then **,** to rewind the recording of
the active pane. Drag on the progress bar to seek to a point in the recording.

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

The HTML export embeds the selected range: the screens as recorded, and the
lines of text a program wrote outside a screen. The browser applies recorded
changes as you play or seek. Lines of text fill the player edge to edge at
the font size chosen beside Speed, starting at `14` on the CLI (and `32` in
the Record Manager Save Export dialog) with fixed choices from `8` to `128`
plus `Fit`. `Fit` scales the terminal width in effect at the current playback
time, including terminal resizes, to the player's width between 8 px and
128 px. When no terminal width is stored, `Fit` uses the
widest line in the recording. Lines reflow when the window, playback width,
or font size changes. A screen keeps its recorded terminal size and scales
to fit, so the font size is greyed out while the player shows one.

HTML exports also include a bidirectional exponential jog control (`-1000×`
to `-0.001×` reverse, `0` pause at center, `+0.001×` to `+1000×` forward),
independently hideable player controls (omitted controls take zero layout
space), configurable initial speed, autoplay, loop, and neutral terminal
behavior metadata (`data-agent-harness` and `data-mouse-reporting`).

Both HTML and MP4 exports enable the CRT (cathode-ray tube) view by default,
controlled by `backmux config set export-crt on|off`. HTML exports open with
the CRT checkbox checked so browsers with WebGL turn the curved tube on at
load; browsers without WebGL keep the plain view. MP4 exports render the
same curved tube, scanlines, phosphor glow, RGB color fringes, vignette, and
rounded dark bezel in C before encoding. Pass `--crt` or `--no-crt` to
`backmux manager export` to override the setting for one export; `--crt`
with `--no-crt` is refused with a usage error.

A standalone HTML player fills the browser window and keeps the seek slider
at the bottom. The screen scales to fit when the recording changes terminal
size. HTML and MP4 render indexed colors with Backmux's terminal palette.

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
