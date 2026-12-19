# Backmux

**Run, inspect, and control named terminal programs, for people and agents alike.**

[![CI](https://github.com/RchGrav/backmux/actions/workflows/ci.yml/badge.svg)](https://github.com/RchGrav/backmux/actions/workflows/ci.yml)
[![Latest release](https://img.shields.io/github/v/release/RchGrav/backmux?label=release)](https://github.com/RchGrav/backmux/releases/latest)
[![License: Apache-2.0](https://img.shields.io/badge/license-Apache--2.0-blue)](LICENSE)

Backmux runs terminal apps, agent harnesses, and background services as managed processes with durable records on disk. A terminal keeps running after you detach, records its screen from launch, and lets people, scripts, and agents read, drive, and replay it.

## At a glance

- **Process first:** The terminal arranges panes without owning processes. Close the terminal, and every process keeps running.
- **Always-on recording** uses a THST version 5 timeline for reflowable text and THK6 chunks for screen activity. Backmux supports regional scrollback, forward and reverse playback, and HTML or MP4 export.
- **Playwright for the terminal:** People, scripts, and agents drive full-screen programs with `send`, `wait`, and `screenshot` (text, JSON, or PNG snapshots with coordinate rulers).
- **Remote processes without remote install:** `backmux connect` and `--host` run programs on Linux or macOS machines through an embedded shim that survives disconnects.
- **Secrets vault and agent brokers:** Store keys in a per-user encrypted vault, let Backmux agents use them by name, mask values in output, and bridge agents with built-in Model Context Protocol (MCP) and Agent Client Protocol (ACP) servers.
- **Docker-style commands:** `ps`, `logs`, `wait`, `stop`, `rm`, `inspect`, `start`, and `restart` follow familiar conventions.

## Install

```sh
curl -fsSL https://github.com/RchGrav/backmux/releases/latest/download/install.sh | sh
```

The installer selects the archive for your platform and verifies its SHA-256 checksum. Prebuilt archives cover Linux (`amd64`, `arm64`, and `armhf` in `gnu-static`, `gnu-dynamic`, and `musl-static`, plus `mipsel` and `riscv64` in `musl-static`) and macOS (`arm64` and `x86_64`). On Windows, run the installer in Windows Subsystem for Linux (WSL). On Linux with GNU `tar`, install `xz` if it is missing.

Follow the printed `PATH` instructions if your shell cannot find `backmux`, then verify the install:

```sh
backmux --version
backmux help
```

[Install options and checksums](docs/install.md) ·
[Build and install from source](docs/install.md#guided-source-install) ·
[Download release archives](https://github.com/RchGrav/backmux/releases)

To build from a checkout, run `sh install-source.sh --local` in its root directory.
The installer checks for **Rust 1.98 or newer** and offers to add a compatible compiler through rustup.
Cargo downloads dependencies on the first build.

## Try two shells and replay a command

Start in a terminal outside Backmux. Each shortcut below starts with **Ctrl-Space**. Release both keys before pressing the next key.

1. Run `backmux shell`. Press **Ctrl-Space Enter** for a second shell. Press **Ctrl-Space n**, type `practice`, then press **Enter**.
2. Run `echo hello`. Press **Ctrl-Space z** to zoom the active shell. Press it again to see both shells.
3. Press **Ctrl-Space ]** to detach `practice`. It keeps running. In the first shell, press **Ctrl-Space r** for Record Manager. On **Running**, select `practice` and press **Enter**. Look for `hello` in the reattached shell.
4. Press **Ctrl-Space ,**. The recording opens **PAUSED**. Press **Home** to seek to the start, then **Space** to play. Press **Esc** to return to live input. Press **Ctrl-Space ?** for shortcuts or **h** for playback controls. During playback, **?** rewinds at 8×.
5. Type `exit` in each practice shell when finished.

```text
Terminal zone         Pane 1
  1  2  3              A  B
  4  5  6              C  D
  7  8  9
```

A **terminal zone** holds nine numbered **panes**. Each pane has four quarters called **subquads**. In an empty zone the two shells normally start at 1A and 1D and share the space. The **window** is the part of the zone you can see. **Ctrl-Space w** shows its outline. See `backmux help panes` for the map and controls.

## Inspect a terminal

1. Start a detached terminal and send it a command.

   ```sh
   backmux detach --name demo -- sh
   backmux send demo 'echo hello | tr a-z A-Z' --enter
   ```

2. Wait for the result and read the screen. The output includes `HELLO`.

   ```sh
   backmux wait demo --match HELLO
   backmux screenshot demo
   ```

3. Attach with `backmux attach demo`. Press **Ctrl-Space**, then **]** to detach while the shell keeps running.

4. Close the shell and remove the process record when you finish.

   ```sh
   backmux send demo exit --enter
   backmux wait demo
   backmux delete demo
   ```

Use `backmux screenshot demo --image demo.png` to capture a color PNG snapshot with zero-based rulers, cursor marks, and last mouse coordinates. Use `--json` to read screen text and cursor state from a script.

## Use the terminal

Run `backmux` in a terminal to open the pane compositor (`backmux shell` opens one from inside a managed process). Press **Ctrl-Space**, then **Enter** to open another shell pane. Press **Ctrl-Space**, then **?** to see available controls.

- **Window Panel** — Press **Ctrl-Space w** to move or resize the window within a zone. Press **Ctrl-Space t** to open Terminal zones.
- **Playback and export:** Press **Ctrl-Space**, then **,** to open playback paused for the active pane. Drag the progress bar to seek or press **,** again to rewind. **Esc** returns to the live pane. In Record Manager, press **x** to select a clip and export standalone HTML or MP4 video (requires FFmpeg with `libx264`).
- **Record Manager and logs:** Press **Ctrl-Space**, then **r**, or run `backmux manager`, to browse Running, Ended, Saved, Layouts, and Remotes tabs, edit records on live-validated editor pages, and play or export runs. Run `backmux logs --view TARGET` to filter logs interactively.
- **Links:** Hold **Ctrl** and click a web address or OSC 8 link in a pane to open it in your browser (including Windows interop on WSL).

## Capabilities

### Process management

| Feature | Details |
| --- | --- |
| Managed process records | `detach`, `call`, `server`, `run`, `create`, `start`, `restart`, and `recall` track terminals (pseudoterminals), pipe-input processes (`-i`), and services with durable IDs and launch recipes. |
| Docker-style CLI | `ps -a`, `logs -n`, `wait`, `stop`, `rm`, `inspect`, and `ports` follow shell exit rules (127 missing command, 126 not executable). `backmux -w` runs in the foreground and returns the program's exit code. |
| Restart policies | `--restart on-failure[:N]` and other policies back off from 1 s up to 30 s and reset after 10 s of uptime. |
| Signal safety and atomicity | Before signaling, Backmux verifies boot ID, start time, executable path, and process group so a recycled PID is never signaled. Records write atomically under a store lock. |
| User and system stores | Each user has a store; root-managed processes live in a system store with redacted public visibility. |
| Keep Running and purge | `purge` removes unsaved ended records and unkept history; `purge all` stops running processes without Keep Running. Saved records remain. |
| Shell execution without hooks | `backmux exec` runs commands in an idle managed shell using a single-use token over the console, without prompt hooks or injected shell environment variables. |

### Terminal, panes, and panels

| Feature | Details |
| --- | --- |
| Map of 9 zones | Each zone has 9 panes. Each pane has 4 subquads (A–D). A process or shell has one home subquad and can use additional space. |
| Window and dividers | Resize the window from `1x1` to `6x6` subquads with `Ctrl-Space Z`, zoom the active process with `Ctrl-Space z`, apply tmux presets with `Ctrl-Space Alt-1` to `Alt-5`, or toggle the pure grid with `Ctrl-Space =`. |
| Map panels | Select a subquad, cut (`]`) and paste (`[`) a process or shell across zones, or drag a pane from the Window Panel (`Ctrl-Space w`) into Terminal zones (`Ctrl-Space t`). |
| Record Manager | `Ctrl-Space r` or `backmux manager` toggles Saved, Logs, Recordings, and Keep Running on single or tagged rows, edits process records, layouts, and remotes on validated editor pages, and launches or plays runs. |
| Layouts and autoload | Save and load named layouts with each pane's launch recipe. Choose a startup default for each zone on the Layouts tab. Saving or loading a layout leaves startup unchanged. |

### Recording and playback

| Feature | Details |
| --- | --- |
| Screen recording (`.th5`) | libth stores screen activity in THK6 chunks with 62.5 ms beats, 15 s slices and up to four minutes per chunk. The companion `.thst` file selects the active representation and stores ordered line edits. |
| Instant forward and reverse playback | Scrub forward or backward in the terminal (`Ctrl-Space ,`) from `0.001x` to `1000x` with optional big-clock overlay (`/`). |
| Self-contained HTML export | Exports a single offline HTML file with a player, font-size reflow, trimmed range export, and Agent split-screen scrollback mode for AI coding harnesses. |
| MP4 export | Encodes video at 16 frames per second through FFmpeg with `libx264`. |

### Agent control, MCP, and ACP

| Feature | Details |
| --- | --- |
| Drive terminal user interfaces (TUIs) | `send` delivers text, keys, and zero-based mouse events; `wait` blocks on screen match, quiet interval, or exit; `screenshot` outputs text, JSON, or annotated PNG snapshots. |
| Messaging and chat | `backmux msg`, `inbox`, and `monitor` exchange messages across harnesses and linked machines with verified sender headers (`--as` when processes share an app server). The floating chat window supports `Ctrl-S` screen attach. |
| Adaptive help | `backmux help` detects whether a person or agent asks and whether it runs inside or outside Backmux, showing the matching workflow first. |
| MCP server and broker | `backmux mcp` exposes non-terminal commands as MCP tools (`claude mcp add backmux -- backmux mcp`). `backmux mcp add\|ls\|rm` and `--broker` aggregate upstream MCP servers with context-efficient discovery and secret masking. |
| ACP broker | `backmux acp` bridges an editor's ACP client to local or remote harnesses (`claude`, `codex`, `opencode`, `agy`, `gemini`) with optional MCP injection (`--session`) and vault masking (`--vault`). |
| [Project issues and ACP runs](docs/todo.md) | `backmux todo` shows recent decisions, blockers, approved work and agent reports. Use a separate harness for review. |

### Remote machines and linking

| Feature | Details |
| --- | --- |
| `backmux connect` and `--host` | Sign in over SSH, save the machine (`-k` installs your public key), and launch remote terminals with `--host NAME` or `backmux NAME`. |
| Embedded shim | On Linux and macOS (`x86_64`, `aarch64`), Backmux copies an embedded static shim (`backmux-shim`) to `~/.cache/backmux/remote/`. No remote Backmux install is required. |
| Survives disconnects | The remote holder owns the terminal, screen model, recorder, and spool log. The local relay reconnects automatically, acknowledges records to disk, and loses no output or input. |
| Bidirectional linking | `backmux remote link NAME` merges process lists (`name@machine`), layouts, recordings, chat, and queued messages across machines running Backmux. |
| Remote agent install and sign-in | `backmux remote agent-install` installs ACP harnesses in user space; `backmux remote agent-auth` relays loopback OAuth sign-in callbacks over the shim tunnel to your local browser. |

### Secrets vault

| Feature | Details |
| --- | --- |
| Encrypted per-user vault | `backmux vault create\|update\|list\|delete` stores named secrets in `<store>/vault` (mode `0600`, format `BMV1`, XChaCha20-Poly1305 with HKDF-SHA256 key derivation). Values are never accepted on the command line. |
| Launch injection | Backmux agents can pass `--secret ENV=NAME` to `run`, `call`, `detach`, `server`, or `create`. Process records store only the reference, never the secret value. |
| Output masking | Active secret values are replaced with `[secret:NAME]` in `screenshot`, `logs`, and ACP/MCP broker streams. |

## Find a workflow

| Task | Terminal help | Guide |
| --- | --- | --- |
| Install or update Backmux | `backmux help install` | [Installation](docs/install.md) |
| Arrange panes, windows, and layouts | `backmux help panes` | [Interactive controls](docs/backmux.md) |
| Debug a terminal app | `backmux help tui` | [Inspect and control a terminal app](src/cli/help/guides/tui.txt) |
| Launch and monitor agents | `backmux help agents` | [Agent workflows](src/cli/help/tasks/index.txt) |
| Exchange messages across harnesses | `backmux help messaging` | [Messaging](src/cli/help/guides/messaging.txt) |
| Run a background service or job | `backmux help service` | [Background processes](src/cli/help/guides/service.txt) |
| Search project history from a script | `backmux help api` | [Scripting and agent orchestration](docs/scripting.md) |
| Play or export a recording | `backmux help manager` | [Record Manager](src/cli/help/commands/manager.txt) |
| Run and link remote machines | `backmux help remote` | [Remote machines](docs/remote.md) |
| Manage encrypted secrets | `backmux help vault` | [Secrets](docs/secrets.md) |
| Bridge agents with MCP or ACP | `backmux help mcp` / `backmux help acp` | [MCP actions and access](docs/mcp.md) · [ACP](src/cli/help/commands/acp.txt) |

Run `backmux help all` for the full command and topic index, or `backmux COMMAND --help` for one command's usage and options.

[Documentation](docs/index.md) · [Contributing](CONTRIBUTING.md) · [Changelog](CHANGELOG.md) · [License](LICENSE)
