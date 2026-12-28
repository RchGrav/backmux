# Changelog

## 0.7.2

- Fix a Linux startup crash during hostname lookups on machines with mDNS or other NSS plug-ins. GNU static builds use built-in files and DNS resolution. Choose GNU dynamic for host NSS integration.
- Set up LAN HTTPS, the web password, IP and port directly in the Server panel. LAN certificates avoid the additional ACME listener on port 80. Startup errors remain visible in the panel.
- Fix browser password login over HTTP/2 and keyboard focus in live browser terminals.
- Return to the calling shell when the last shell exits. Preserve raw terminal input with effects enabled and keep animations moving without mouse input.
- Add per-zone custom layouts, update Help and improve snow, lightning and water effects.

## 0.7.0

### Pinot v8 recording, transport and HTML player

- Upgrade unified terminal recordings to Pinot v8 with 256 Hz sub-beat capture, two-keyframe fixed-slot glyph tables, Zstd level-12 4-minute `PNCH008` chunks with spare keyframes, and strict rejection of older archive formats.
- Add free mouse-wheel zoom with centered framing, flat-to-CRT/LCD transitions, an orthogonal AI View overlay, frame-targeted search playback looping, and mouse text selection with clipboard copy in the HTML player.
- Keep live non-PTY pipe recordings normalized line-by-line per stream in Pinot archives.

### Peer mesh, Todo clustering and agent registry

- Add an authenticated Ed25519 peer mesh over outbound `wss://` and SSH multiplex links with loopback URL protection.
- Add selectable `backmux todo` cluster masters with quorum/witness fencing and offline leases.
- Ship built-in discovery metadata and offline SVG pane watermarks for 47 agent harnesses.

### Web security, modular builds and workspace ergonomics

- Add 4-tier web authentication (`SPAKE2+`, LAN Root CA, OIDC, and WebAuthn) with decoupled checkable Local, Proxy, and Remote listeners plus contextual `?` help cards.
- Streamline non-modal floating windows with draggable Help, left-side shelf pills, instant zone switching, a minimal default bottom bar with `Button Manager`, and faster startup and Todo browsing.
- Support modular feature builds (`full`, `mux`/`no-ai` without `todo` or SQLite, and `slim`) via `scripts/build_matrix.sh` and `scripts/release_build.sh`, and fix 32-bit `linux-mipsel-musl-static` `AtomicU64` portability.

### Installation

Install the prebuilt release on Linux, macOS or inside WSL.

```sh
curl -fsSL https://github.com/RchGrav/backmux/releases/download/v0.7.0/install.sh | sh
```

To build from source, use the guided installer. It checks for Rust 1.98 or newer and asks before adding a compiler through rustup.

```sh
curl -fsSL https://github.com/RchGrav/backmux/releases/download/v0.7.0/install-source.sh | sh
```

## 0.6.8

### Agents and credentials

- Choose a compatible provider in `/agent`. Add or replace a masked key in the picker and reuse it across compatible clients.
- Inspect advertised client settings and eligible Models.dev routes. Check the provider and model before connecting.
- Review the adapter source and version before downloading. Backmux reports an adapter connection separately from sign-in.
- Use the offered sign-in method after a login expires. Adapters that support terminal authentication can reconnect after authorization.

### Terminals, recordings and automation

- Open playback paused with Ctrl-Space then comma. Check the direction and speed in the playback bar. Press Esc to return to live input.
- Select text across scrollback and copy Unicode text from WSL to Windows.
- Record the compositor on request and choose whether to include effects. Check the Effects menu for the weather display requirements.
- Track project tasks and activity. Run Monty scripts with `backmux bmux script.run` and inspect available operations with `backmux bmux script.catalog`.

### Installation

Install the prebuilt release on Linux, macOS or inside WSL.

```sh
curl -fsSL https://github.com/RchGrav/backmux/releases/download/v0.6.8/install.sh | sh
```

To build from source, use the guided installer. It checks for Rust 1.98 or newer and asks before adding a compiler through rustup.

```sh
curl -fsSL https://github.com/RchGrav/backmux/releases/download/v0.6.8/install-source.sh | sh
```

## 0.6.7

The 0.6.6 build stopped before publication because bare `backmux mcp` accepted
`--secret` on raw launch invocations. This release restores that refusal and
includes all 0.6.6 changes.

### MCP and agent access

- Remove remaining sandbox access types, gates, and environment bindings (`CallerSandboxPolicy`, `sandbox_admin`, `BACKMUX_MCP_BOUND`, `system_binding`, and `system_active`).
- Enable standard MCP control and policy access by default for `backmux mcp --broker`, `backmux mcp --session <id>`, `backmux mcp --control`, and every ACP broker injected by Backmux.
- Unblock `models`, `provider`, `bmux`, `policy.*`, `config default-policy`, `peek --mux`, `send --mux`, `acp test`, and launch flags through the MCP broker while continuing to reject `--secret` on raw CLI launch calls.
- Default `target` to `"backmux"` in `backmux_call` and `backmux_describe` when `action` or `args` is supplied.
- Remove the recurring `Agent access` startup modal in `backmux interface` so configured default agents start immediately with the `default` policy.
- Fix on-disk `default.txt` policies to allow `allow_always` auto-approval fallback when an ACP adapter omits `allow_once`.
- Preserve user `HOME` and Backmux state paths for routed models and start routed Claude Code sessions in `bypassPermissions` mode so tool calls run without Anthropic auto-mode classifier failures.

### Installation

On Linux, macOS or inside WSL, run the following command.

```sh
curl -fsSL https://github.com/RchGrav/backmux/releases/download/v0.6.7/install.sh | sh
```

## 0.6.6

### MCP and agent access

- Remove remaining sandbox access types, gates, and environment bindings (`CallerSandboxPolicy`, `sandbox_admin`, `BACKMUX_MCP_BOUND`, `system_binding`, and `system_active`).
- Enable full standard MCP control and policy access by default for `backmux mcp --broker`, `backmux mcp --session <id>`, `backmux mcp --control`, and every ACP broker injected by Backmux.
- Unblock `models`, `provider`, `bmux`, `policy.*`, `config default-policy`, `peek --mux`, `send --mux`, `acp test`, and launch flags through the MCP broker.
- Default `target` to `"backmux"` in `backmux_call` and `backmux_describe` when `action` or `args` is supplied.
- Remove the recurring `Agent access` startup modal in `backmux interface` so configured default agents start immediately with the `default` policy.
- Fix on-disk `default.txt` policies to allow `allow_always` auto-approval fallback when an ACP adapter omits `allow_once`.
- Preserve user `HOME` and Backmux state paths for routed models and start routed Claude Code sessions in `bypassPermissions` mode so tool calls run without Anthropic auto-mode classifier failures.

### Installation

On Linux, macOS or inside WSL, run the following command.

```sh
curl -fsSL https://github.com/RchGrav/backmux/releases/download/v0.6.6/install.sh | sh
```

## 0.6.5

The 0.6.3 and 0.6.4 builds stopped before publication. This release includes
their recording and playback changes. The Remotes test now checks the full
removal prompt, including the warning that processes keep running.

### Agent access

Backmux no longer provides its built-in agent sandbox or project staging.
Review the account and project access available to a harness before you
launch it. Agent permission prompts do not provide filesystem isolation.

### Recording and terminal controls

- Record terminal motion and mouse input in Format 6. Capture the compositor with or without effects.
- Export named chapters from Record Manager. Adjust the camera, display and playback speed in the HTML player.
- Set weather and animation speed separately for each terminal zone.
- Show all prefix shortcuts in an 80-column, 24-row terminal.

### Installation

On Linux, macOS or inside WSL, run the following command.

```sh
curl -fsSL https://github.com/RchGrav/backmux/releases/download/v0.6.5/install.sh | sh
```

## 0.6.4

The 0.6.3 build stopped before publication. This release includes the
recording and playback work prepared for 0.6.3.

### Agent access

Backmux no longer provides its built-in agent sandbox or project staging.
Review the account and project access available to a harness before you
launch it. Agent permission prompts do not provide filesystem isolation.

### Recording and terminal controls

- Record terminal motion and mouse input in Format 6. Capture the compositor with or without effects.
- Export named chapters from Record Manager. Adjust the camera, display and playback speed in the HTML player.
- Set weather and animation speed separately for each terminal zone.

### Installation

On Linux, macOS or inside WSL, run the following command.

```sh
curl -fsSL https://github.com/RchGrav/backmux/releases/download/v0.6.4/install.sh | sh
```

## 0.6.3

### Recording, streaming and playback

- Record multi-region terminal motion in Format 6 (`THK6`), inferring sub-pane scrolls and regional wheel scrollback across fixed headers, footers and split panes.
- Capture and stream the full compositor over `THSTRM06` with keyboard, mouse and resize backchannel control, either as clean GUI output without ANSI shader overlays (`record-compositor on`) or as a session-only full-effects capture (`--record-compositor-fx`).
- Add the compact Format 6 mouse layer (`OP_MOUSE`, 2 bytes per local step, zero idle or unused checkpoint cost), live per-source `MouseBatch` transport and monotone cubic Hermite spline trajectory playback from `-100x` to `100x` (down to `0.0001x`).
- Pack selectable 3D CRT monitor housings (`terminal`, `classic`, `studio`, `wide`), era display presets, camera tilt/zoom controls, logarithmic hold-zone jog controls and optional embedded log filtering into standalone HTML and binary exports.

### Agents, staging and shared API

- Stage local ACP project edits with OverlayFS on Linux and APFS clones on macOS for isolated review before applying workspace changes.
- Consolidate local and remote process lifecycle, retention, execution receipts, message delivery, log streaming, layout edits, user settings and machine registry operations behind one shared application API across the CLI, Record Manager, native interface and MCP.
- Negotiate ACP v2 first with v1 terminal sign-in recovery, read-only provider account discovery and direct remote deployment over saved peer transports.

### Installation

On Linux, macOS or inside WSL, run the following command.

```sh
curl -fsSL https://github.com/RchGrav/backmux/releases/download/v0.6.3/install.sh | sh
```

## 0.6.2

This release includes the changes prepared for 0.6.0 and 0.6.1. Both builds stopped before publication.

### Agents and collaboration

- Canceling an ACP connection during startup now shuts down the socket even when another descriptor remains open.
- Use the native agent interface to choose a harness, provider and model.
- Review session history, inspect file changes and follow delegated work through the agent broker.
- Sandboxed agents can list their own process and delegated processes through MCP.

### Terminal control and history

- Send input, wait for a screen condition and capture the result in one MCP step.
- Search recordings incrementally, exclude examples and return to a saved occurrence.
- Inspect saved layouts and live terminal state through the shared application API.

### Process management

- Detached launches return an execution reference. Use it to wait for the same execution after a process restarts.
- Process inspection, resource samples and port queries return structured data.
- The process table adjusts the command column to fit the terminal.

### Installation

On Linux, macOS or inside WSL, run the following command.

```sh
curl -fsSL https://github.com/RchGrav/backmux/releases/download/v0.6.2/install.sh | sh
```

## 0.5.0

Backmux moves to pre-1.0 `0.x` versioning to reflect ongoing feature work before 1.0.

### Recording and playback

- The broker records the screen as terminal moves, in the order the
  program makes them (libth's recording format 5), in `<id>.th5` beside
  the archive. It no longer copies and compares the whole screen on a
  clock. Backmux no longer plays or exports screens recorded by 1.0.4 or
  earlier; delete those recordings.
- An HTML export plays in the page player from libth. The page holds each
  four-minute chunk as the recording has it, so an export does not
  compress again.
- The `recording-rate` and `keyframe-seconds` settings are removed. The
  format has one rate, 16 beats a second, and a keyframe every 15 seconds.
- Exported HTML playback adds Agent split-screen scrollback mode for AI
  coding harnesses, font-size reflow, and trimmed range exports.

### Terminal, panels, and Record Manager

- View redesign: `Ctrl-Space Enter` fills the selected window in A, D, B, C
  order and moves to the next free window or zone; views resize from `1x1`
  to `6x6` quads (`Ctrl-Space Z`); per-view divider ratios and pure grid
  toggle (`Ctrl-Space =`); tmux preset layouts (`Ctrl-Space Alt-1` to
  `Alt-5`); per-window `[\|]` / `[-]` split control.
- Keyboard-driven windows panel (`Ctrl-Space w`) with quad cursor, cut (`]`)
  and paste (`[`) across zones, view corner handle, and agent colors. The
  zone panel is renamed the terminal panel (`Ctrl-Space T`).
- Terminals on the same machine share one map over a bus socket.
  Terminology updates `workspace` to `terminal`.
- Record Manager adds live-validated editor pages for process records,
  layouts, and remote machines, plus the Remotes tab.
- Hold `Ctrl` and click a URL or OSC 8 hyperlink in a pane to open it in
  the browser (including Windows interop on WSL).

### Remote machines and linking

- `backmux connect` signs in over SSH and saves the remote machine (`-k`
  installs your public key).
- `--host NAME` runs remote processes through an embedded static shim
  (`backmux-shim`, Linux and macOS on `x86_64` and `aarch64`) with a remote
  holder and spool log that survive disconnects without losing output or
  input.
- `backmux remote link NAME` links machines bidirectionally: shared process
  lists (`name@machine`), layouts, recordings, chat, and queued messages
  while offline.
- `backmux remote agent-install` installs ACP harnesses in user space;
  `backmux remote agent-auth` relays loopback OAuth sign-in callbacks over
  shim protocol 3 to your local browser.

### Secrets vault, MCP, ACP, and messaging

- Encrypted per-user secrets vault (`backmux secret set|ls|rm|get`, format
  `BMV1`, XChaCha20-Poly1305 with HKDF-SHA256). Pass `--secret ENV=NAME` to
  `run`, `call`, `detach`, `server`, or `create` without writing secret
  values to process records; active values are masked as `[secret:NAME]` in
  `peek`, `logs`, and broker streams.
- Built-in MCP server (`backmux mcp`) and upstream discovery broker
  (`backmux mcp add|ls|rm`, `--broker`, `--session`).
- Built-in ACP broker (`backmux acp`) bridging local or remote harnesses
  (`claude`, `codex`, `opencode`, `agy`, `gemini`) with optional MCP
  injection (`--session`) and vault masking (`--vault`).
- `backmux exec` runs commands in an idle managed shell via a single-use
  token over the console, removing the bash `PROMPT_COMMAND` hook.
- `backmux msg` verifies sender pane identity (with `--as` when panes share
  an app server) and includes the receiver in the sender header.

## 1.0.4

- Recordings use version 4 of libth's archive format. Backmux no longer
  plays or exports recordings made by 1.0.3 or earlier; delete them. A
  64-minute session that exported to 45.0 MB of HTML with 1.0.3 exported
  to 2.2 MB with version 3. Version 4 stores each change's fields beside
  the same fields of other changes, and made exports another 31% to 45%
  smaller.
- The recorder finds a scroll that a program draws by repainting its rows,
  as many full-screen programs do, and records it as one scroll. Exports of
  recordings that scroll were 14% to 27% smaller again.
- The recorder records the screen on its own clock, at most 32 times a
  second. `backmux config set recording-rate 16` records 16 times a second,
  which makes a recording of a screen that changes constantly about half
  the size. A synchronized update is recorded once the program ends it.
- `keyframe-seconds` defaults to 16 (it was 1). A keyframe also comes once
  the changes recorded since the last one take 32 times its size, which
  bounds how much a jump in playback replays. Exports place their own
  keyframes about 16 seconds apart.
- Playback changes one screen in place instead of copying it for each
  frame. With the exported player's decoder at 32 frames a second, a frame
  took 0.8 to 6.4 ms on the recordings measured, from 3.7 to 10.7 ms.
- A wide character with one half overwritten no longer breaks a recording.
  Later moments could not be rebuilt and showed an earlier screen.
- The exported player draws box-drawing, block, and Braille characters as
  shapes that fill their cells, so lines and blocks join. It draws text
  with the viewer's monospace and emoji fonts. Play at the start of an
  export could stop at once; it plays.
- Character widths follow Unicode 18.0.0; they followed tables of about
  2007. A cell keeps up to 30 combining characters, such as stacked
  accents, where it kept 2. `peek`, saved screens, the workspace, and
  recordings keep them all.
- Saved screens use the HSNAP3 format, 16 bytes a cell where HSNAP2 took
  23. `backmux peek` does not read a screen saved by an earlier version,
  and fails with "malformed screen snapshot" for a process whose broker
  still runs an earlier version, until that process restarts.
- The Record Manager is a grid: a row for each process record, and the
  cells Launch Recipe (saved), Logs and Recordings (kept), and Keep
  Running. Left and Right select a cell, and Space toggles it. Space on the
  name, Shift-Up and Shift-Down, and Ctrl-A tag rows, and a toggle on a
  tagged row applies to every tagged row. `/` filters the rows by name. A
  toggle deletes nothing.
- In the Record Manager, `e` edits the launch recipe in a form, `p` plays
  the latest run (`,` too), and `r` launches. A launch starts in the active
  pane's current directory, unless the record's `working` setting names
  one. `backmux manager launch` launches as the Record Manager does.
- `backmux set NAME multi=on`: each Record Manager launch starts a new
  process from the launch recipe, with a new Backmux ID and name. With
  `multi` off, the default, a launch starts the process again under its
  own Backmux ID.
- A new process's log and recordings start not kept: `purge` removes them
  once the process has ended, unless the Logs or Recordings cell keeps
  them. Logs and recordings from before this rule stay kept. `purge` never
  removes a saved process record.
- `purge all` ends every running process without Keep Running, then
  removes what `purge` removes. Keep Running starts on for a process
  without a console (`backmux server`, `-d`, `-dw`) and off for every
  other process; saving a process does not change it, and a relaunch
  starts with the default. Run inside a managed terminal, `purge all` ends
  that terminal last.
- A copy goes to the system clipboard only; Backmux keeps no copy of its
  own. Ctrl-Space p is removed: paste with the terminal's paste key.
- A locked pane (`Ctrl-Space \`) also passes Ctrl-Alt-arrows and
  Shift-PgUp to its program.
- A click while keyboard help shows closes help and goes no further. A
  click on a bar item also acts on the item.
- When an attach on the alternate screen ends, such as `backmux shell` or
  `backmux attach`, the terminal shows the screen from before the attach.
  Backmux no longer prints the process's last screen over it; `backmux
  peek` shows that screen.
- libth, the terminal history library, is its own repository
  (https://github.com/RchGrav/libth), checked out at `crates/libth` as a
  git submodule. Clone with `--recurse-submodules` to build from source,
  or run `git submodule update --init` in an existing clone.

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
