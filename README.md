# Backmux

**Run, inspect, and control named terminal programs.**

[![CI](https://github.com/RchGrav/backmux/actions/workflows/ci.yml/badge.svg)](https://github.com/RchGrav/backmux/actions/workflows/ci.yml)
[![Latest release](https://img.shields.io/github/v/release/RchGrav/backmux?label=release)](https://github.com/RchGrav/backmux/releases/latest)
[![License: Apache-2.0](https://img.shields.io/badge/license-Apache--2.0-blue)](LICENSE)

Backmux runs terminal apps, agent harnesses, and background programs on your
machine. A terminal keeps running after you detach. You can reattach, inspect
its screen and logs, or return to an earlier point in its recording.

Use the terminal workspace to arrange panes, save layouts, and message agents.
The command line exposes the same managed processes to scripts and agents.

## Install

```sh
curl -fsSL https://github.com/RchGrav/backmux/releases/latest/download/install.sh | sh
```

The installer selects a Linux or macOS release archive and verifies its SHA-256
checksum. On Linux with GNU `tar`, install `xz` if it is missing. On Windows,
run the installer in Windows Subsystem for Linux (WSL).
Follow the printed PATH instructions if your shell cannot find `backmux`.

```sh
backmux --version
backmux help
```

[Install options and checksums](docs/install.md) ·
[Build and install from source](docs/install.md#manual-build) ·
[Download release archives](https://github.com/RchGrav/backmux/releases)

## Inspect a terminal

1. Start a detached terminal and send it a command.

   ```sh
   backmux detach --name demo -- sh
   backmux send demo 'echo hello | tr a-z A-Z' --enter
   ```

2. Wait for the result and read the screen. The output includes `HELLO`.

   ```sh
   backmux wait demo --match HELLO
   backmux peek demo
   ```

3. Attach with `backmux attach demo`. Press **Ctrl-Space**, then **]** to detach.
   The shell keeps running.

4. Close the shell and remove the process record when you finish.

   ```sh
   backmux send demo exit --enter
   backmux wait demo
   backmux delete demo
   ```

Use `backmux peek demo --image demo.png` to save a color screen snapshot
while the terminal is running. Use `--json` to read screen text and cursor
information from a script.

## Use the workspace

Run `backmux` in a terminal to open the workspace. Press **Ctrl-Space**, then
**Enter** to open a second shell in a pane. Press **Ctrl-Space**, then **?** to
see the available controls.

Press **Ctrl-Space**, then **,** to open playback paused for the active pane.
Drag on the progress bar to seek. Press **Ctrl-Space**, then **r**, or run
`backmux manager`, to browse retained process records and recordings. The manager can export standalone HTML or MP4 video.
Video export requires FFmpeg with the `libx264` encoder.

## Find a workflow

| Task | Terminal help | Guide |
| --- | --- | --- |
| Install or update Backmux | `backmux help install` | [Installation](docs/install.md) |
| Arrange panes, windows, and layouts | `backmux help panes` | [Interactive controls](docs/backmux.md) |
| Debug a terminal app | `backmux help tui` | [Inspect and control a terminal app](src/cli/help/guides/tui.txt) |
| Launch and monitor agents | `backmux help agents` | [Agent workflows](src/cli/help/tasks/index.txt) |
| Exchange messages across harnesses | `backmux help messaging` | [Messaging](src/cli/help/guides/messaging.txt) |
| Run a background service or job | `backmux help service` | [Background processes](src/cli/help/guides/service.txt) |
| Play or export a recording | `backmux help manager` | [Record Manager](src/cli/help/commands/manager.txt) |

Backmux opens the agent workflow reference by default when it detects an
agent harness. Run `backmux help all` for the command and topic index.
Run `backmux COMMAND --help` for the usage and options of one command.

[Documentation](docs/index.md) · [Contributing](CONTRIBUTING.md) ·
[Changelog](CHANGELOG.md) · [License](LICENSE)
