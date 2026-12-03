# Changelog

## 1.0.3

- Zoom stays on until Ctrl-Space z or Zoom on the bar turns it off.
  Selecting another pane zooms that pane, in every view.
- Ctrl-Space r opens the Record Manager, which now also attaches a running
  terminal as a pane, opens a running process without a terminal in a
  viewer pane, and attaches a relaunched terminal. Enter on an ended
  process relaunches it. The bar's counters open it. Ctrl-Space [ opens it at the running terminals; the separate
  launcher is removed.
- Ctrl-Space x exits the workspace: every pane detaches and every process
  keeps running.
- Remove Ctrl-Space o and O (next and previous pane).
- Ctrl-Space m moves the active pane with the arrows. Ctrl-Space then an
  arrow selects the adjacent pane. Ctrl-Space 1-9 shows a window. Enter,
  Esc, or another key ends selecting or moving.
- Remove Resize mode, Window mode, the split keys (Ctrl-Space | and -),
  the Shift-arrow zone steps, and the layouts-list key (Ctrl-Space l).
  Saved divider positions are ignored.
- The Record Manager lists named layouts after the records: Enter loads
  one, s saves the screen over it, d makes it the default, and n saves the
  screen as a new layout. Layout on the bar and Ctrl-Space S open it. The
  separate layouts list is removed.
- Playback uses one row: transport buttons, speed, a timecode that switches
  between elapsed and remaining time, and a progress bar that fills in
  eighths of a column. Pane playback and the Record Manager use the same
  bar. In pane playback, Play at the end starts from the beginning.
  Enter leaves playback, as Esc does.
- The view travels over the map on every move, including diagonal and far
  jumps, for about 250 ms, and the windows on the way pass by. No program
  is resized until the view lands, and a pane whose size ends as it began
  is not resized. Zoom moves the pane's edges between its place and the
  whole screen. Slide on the bar or `config set slide off` turns both off.
- Drag a divider with the mouse to resize the panes beside it. The
  adjustment is not saved and ends when the screen shows other panes.
- Copy text to the system clipboard with OSC 52 or a local clipboard
  program, and forward OSC 52 writes from programs in panes.
- Reduce the work of the scrollback: a scrolled-back pane no longer lays
  out its text again each time its program prints, and a scroll step does
  not find the end of the scrollback again when nothing was recorded since.
- Keep palette colors when a saved screen is repainted, such as the last
  screen shown when a terminal ends. They were sent as fixed RGB values,
  so the same text had a different shade than the terminal's own color.
- Report synchronized output (CSI ? 2026) as supported to programs that
  ask, and draw a synchronized update as one frame in the workspace. A
  program was told the mode was unknown, and each part of a frame was drawn
  as it arrived, so a full-screen program appeared to redraw from the top
  down.
- Record a blank cell as it is unless the whole screen was cleared. The
  rule that leaves out a blank drawn over at once applied to every blank,
  so a recording of scrolling or rewritten text showed letters of one
  frame between the words of another.
- Ctrl-Space , opens playback in reverse at 1x from the end of the
  recording. It opened paused.
- In playback, Space pauses, or plays forward at 1x. The , and . keys and
  the Rewind and Forward buttons step through 1/8x, 1/4x, 1/2x, 1x, 2x
  and so on to 256x, starting at 1x from a stop. Left and Right keep the
  fine speed steps.

## 1.0.2

- Export standalone HTML with a compressed terminal recording and an offline
  player. The player reconstructs the screen from recorded changes as you play
  or seek.
- Keep the seek slider at the bottom of the browser window. Scale the terminal
  text to fit as the recorded terminal changes size.
- Preserve indexed terminal colors in HTML and MP4 exports. HTML playback
  respects recorded cursor visibility and simulates blinking at playback speed.
- Show export progress in the Record Manager. Press Esc to close the progress
  dialog while the export continues.

## 1.0.0

The first Backmux release includes installable packages for Linux and macOS.
See the [installation guide](https://github.com/RchGrav/backmux/blob/v1.0.0/docs/install.md)
for supported targets and source builds.

### Terminal workspace

- Attach to named terminal processes, leave them running, and reattach later.
- Arrange terminals in panes and save layouts. A layout can refer to a saved
  process or keep a launch recipe for a new process.
- Record terminal screens. Open playback from a pane, drag the playhead to
  seek, and play the recording forward or backward.
- Drag across visible text in a pane to copy it. Supported terminals can
  share the copy through the system clipboard.

### Recordings and process history

- Use the Record Manager to browse retained launch details and recordings,
  select a run, or relaunch a process.
- Choose an export type and filename in the Record Manager. Export an archive,
  standalone HTML playback, or an MP4 clip. MP4 requires FFmpeg with the
  `libx264` encoder.
- Protect process records, logs, and recordings individually from `purge`.
  Logs, recordings, and brokerless processes start protected.

### Automation

- Read the screen as text, JSON, or PNG. Send keys, text, or mouse input.
  Wait for matching screen text, quiet output, or process exit.
- Launch agents in managed terminals and exchange messages. Outside agents
  can monitor an inbox. `backmux help agents` lists the available workflows.
- Launch background programs, collect logs, and use `server -w` to record
  the exit code. `backmux help aliases` lists Docker-style commands.
