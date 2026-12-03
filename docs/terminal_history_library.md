# Terminal recordings

Backmux records terminal screen changes into its terminal history archive.
A recording retains timestamps even when the screen is idle. Playback uses
the recorded cursor position and visibility.

## Find and play a recording

1. Run `backmux manager runs NAME` to list the available runs.
2. Run `backmux manager play NAME RUN` to open playback at the selected run.
3. Use the playback keys listed by `backmux help keys`. `[` and `]` change
   runs, and Enter or Esc closes playback.

In the workspace, press **Ctrl-Space**, then **,** to open paused playback for
the active pane. Drag on the progress bar to seek to a point in the recording.

## Export

| Format | Command | Result |
| --- | --- | --- |
| Archive | `backmux manager export NAME archive recording.thst` | A copy of the recording archive with all runs. |
| HTML | `backmux manager export NAME html recording.html RUN` | A standalone page with a player for one run. |
| MP4 | `backmux manager export NAME video recording.mp4 RUN` | A video of one run. Requires FFmpeg with the `libx264` encoder. |

The HTML export embeds the selected range as a compressed terminal history
archive. The browser applies recorded changes as you play or seek.

A standalone HTML player fills the browser window and keeps the seek slider
at the bottom. The screen scales to fit when the recording changes terminal
size. HTML and MP4 render indexed colors with Backmux's terminal palette.

For an HTML or video clip, give the start and end in elapsed seconds after
the run number. See `backmux help manager` for the full command reference.

A recording starts protected from `purge`. Run
`backmux manager unprotect NAME recording` to let `purge` remove it when
the process has ended and the recording is eligible.

## Implementation

The history library specification describes the archive format, keyframes,
and playback timing. [libth specification](../crates/libth/SPEC.md)
