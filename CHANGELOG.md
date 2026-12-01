# Changelog

## 1.0.1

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
