# Rex and Backmux in daily use

Checked 2026-12-18. This compares [Rex’s published product](https://www.superlogical.com/rex)
and linked specifications with [Backmux dev](https://github.com/RchGrav/backmux/tree/dev)
at `9dcb60f1` plus the walkthrough fixes through `a69a1bfe`. I inspected local
Backmux source and ran the checks below on Linux under WSL. I did not run
Rex, test macOS or measure either product’s performance. Rex release channels
matter. An API in a snapshot build may be missing in a stable installation.

**The largest opportunity is to help people find work that needs them and
return to it safely.** Backmux already has process identities, agent events,
recordings and launch records. A user should be able to go from a blocked
task to its owner, see the relevant output and tell whether reconnecting
would start another process.

## What happens when a user leaves and comes back?

| Task | Rex evidence | Backmux evidence and limits |
| --- | --- | --- |
| Connect from a device | [What’s Rex](https://www.superlogical.com/rex/docs/what-is-rex) describes native clients built around libghostty, a CLI and persistent servers. Mac runs a local server. The guide labels Windows client support alpha. The [product page](https://www.superlogical.com/rex) lists iPhone and iPad, with Linux and Android apps planned. Linux and FreeBSD can host servers. [Windows server installation](https://www.superlogical.com/rex/docs/windows/installation) is separate. | [Installation](install.md) covers Linux and macOS builds and WSL on Windows. The [compositor](../crates/backmux-app/src/compositor.rs) runs in a terminal. A [web interface proposal](web-interface-spec.md) is insufficient evidence of a shipping native or mobile client. |
| Close the terminal | A server keeps its blocks and history when an app disconnects. Another client can attach. See [client and server roles](https://www.superlogical.com/rex/docs/what-is-rex#the-server-and-the-apps). | A [console broker](../src/console/broker.c) manages a terminal process independently of the view. Detach leaves it running. Record Manager can attach it again. Pipe processes and services have records too. Closing an idle shell with the close control can end it. |
| Restore after reboot | [Session Restore](https://www.superlogical.com/rex/docs/features/session-restore) restores the session structure. Rex can restart a trusted reporting program or use a detection rule. Its fallback starts a shell in the saved directory. Claude needs a hook, a trust rule and a compatible shell. The table lists conditions for Pi and says existing Codex, OpenCode and Gemini rules alone do not resume those agents. A fresh environment can lose exported variables. | [Restart supervision](../src/runtime/restart_supervisor.c) handles worker exits while the supervisor lives. A reboot can leave [lost records](../src/cli/help/commands/purge.txt). Backmux can recall them. [mux_layout_autoload](../src/console/mux_layouts.c) loads explicit zone defaults when the first terminal opens. [Layout load](../src/cli/help/commands/layout.txt) finds running processes and can recreate ended ones from launch records. I found no guarantee of automatic restoration of every unsaved view, foreground program or conversation after reboot. |
| Resume a conversation | [OSC 7577](https://www.superlogical.com/rex/docs/build/program-resume) lets a program describe how to start it again. [Resume rules](https://www.superlogical.com/rex/docs/customize/resume-rules) control which commands and arguments Rex trusts. | The [ACP handshake](../crates/backmux/src/acp/server_handshake.rs) and [session picker](../crates/backmux/src/ui/resume_picker.rs) distinguish a running broker from an earlier harness session. Loading or resuming depends on the adapter. Replaying the screen alone cannot restore a conversation. Neither product establishes arbitrary process-memory restoration. |

## Remote work and panes

- **Run on a host.** Rex supports [SSH connections and its own Tailscale
  identity](https://www.superlogical.com/rex/docs/linux/remote-access).
  [`rex run`](https://www.superlogical.com/rex/docs/reference/cli) can place a block
  above, below or beside an anchor with a chosen ratio. Its `--host` option
  carries a **Snapshot** label. Connecting to several servers and creating a
  cross-host split in one session are distinct capabilities.
- **Backmux has two remote workflows.** [`--host`](../src/cli/help/commands/remote.txt)
  uses the [embedded shim](remote.md#the-shim) for supported Linux and macOS
  x86-64 and arm64 targets. It needs no preinstalled Backmux there. The shim
  retains output during disconnects. Plain SSH fallback lacks that guarantee.
  [Links](remote.md#linked-machines) between Backmux installations also expose
  [records](../src/runtime/linked_list.c), [layouts](../src/runtime/linked_layouts.c),
  [recordings](../src/runtime/linked_files.c), [chat](../src/runtime/linked_chat.c)
  and [messages](../src/runtime/linked_msgs.c). Attaching a linked process moves
  its view. During reconnect a linked pane drops input and can return to the
  original machine after 60 seconds. Test that separately from shim buffering.
- **Forward a port.** [Rex forwarding](https://www.superlogical.com/rex/docs/reference/cli)
  covers local and reverse TCP and Unix sockets, listing and closing forwards,
  and session-scoped SSH-agent forwarding. In Backmux [ports](../src/cli/help/commands/ports.txt)
  reports sockets. The [shim tunnel](../src/shim/tunnel.c) carries loopback
  [OAuth callbacks](remote.md#signing-in). I could not establish a comparable
  general forwarding manager or native tailnet enrollment. SSH to a tailnet
  address depends on the external network setup.
- **Arrange work.** In Rex a window is a tab and a block occupies a split.
  [Mac actions](https://www.superlogical.com/rex/docs/reference/mac-actions)
  and the [API](https://www.superlogical.com/rex/docs/reference/api) cover
  directional splits, focus, resize, balance, zoom and close. In Backmux a
  window is the visible part of one numbered zone. [Pane placement](../src/console/mux_shape.c)
  chooses free subquads in A, D, B, C order. Two shells can share one pane.
  [The pane guide](../src/cli/help/guides/panes.txt) covers divider dragging,
  selection, zoom, window movement and detach. Layouts preserve positions
  and recipes. Loading a linked layout attaches running terminals without
  starting its missing ones.

## Knowing which job needs a person

[Rex program status](https://www.superlogical.com/rex/docs/build/program-status)
uses OSC 7501. A program can identify several records and report `idle`,
`working`, `blocked`, `done`, `error` or `clear`. A block can identify an
authentication, permission or question request. [Mac activity
actions](https://www.superlogical.com/rex/docs/reference/mac-actions) group work
by session or priority and expose background notifications and sounds.
The protocol page describes mobile push as future work. Tab indicators alone
do not verify delivery on a phone.

Backmux has several narrower signals. [Process state](../src/cli/help/commands/list.txt)
and [screen waits](../src/cli/help/commands/wait.txt) tell a caller what
happened to a process or display. Silence cannot tell the caller whether a
program needs permission. The [ACP status line](../crates/backmux/src/ui/status.rs)
distinguishes waiting for you, another controller or an action.
[Agent activity](../crates/backmux/src/acp/activity.rs), the [changes inbox](../crates/backmux-app/src/changes.rs),
[approval prompts](../src/console/mux_approval.c) and [task handoffs](../crates/backmux/src/api/tasks/activity.rs)
already carry useful context. I found no common OSC 7501 consumer or evidence
of a single notification policy covering these sources and ordinary shells.

## Automation and agents

| Operation | Rex | Backmux |
| --- | --- | --- |
| Address and control | [CLI](https://www.superlogical.com/rex/docs/automate/cli) resolves IDs, labels and current context. [Commands](https://www.superlogical.com/rex/docs/reference/cli) include run, send, send-key, capture and wait. Waiting on a terminal returns child exit status. A window or session wait tracks closure. | [Targets](../src/cli/help/reference/targets.txt) include process IDs, names and positions. [send](../src/cli/help/commands/send.txt), [wait](../src/cli/help/commands/wait.txt) and [screenshot](../src/cli/help/commands/screenshot.txt) support mouse events, keys, matching, quiet periods, exit and screenshots. [step](../crates/backmux/src/api/actions.json) combines ordered input with an optional wait and screen read. |
| Discover methods | [Server API](https://www.superlogical.com/rex/docs/automate/server-api) exposes method lists, machine-readable descriptions, calls and block-specific interfaces. Lua can call the same methods. | [Application dispatch](../crates/backmux/src/api/dispatch.rs), [action schemas](../crates/backmux/src/api/actions.json) and [local services](../crates/backmux/src/api/services.rs) back the CLI, local API and MCP. Exposure depends on the caller. Some [operations](internal-api.md) still use command adapters. |
| Follow changes | [`rex events --json`](https://www.superlogical.com/rex/docs/reference/events) streams newline-delimited events. Default scope covers sessions. A session selector adds block events and `--all` adds server activity. [Lua handlers](https://www.superlogical.com/rex/docs/automate/lua-events) can react to changes. | [Operation reads](../crates/backmux/src/api/operations.rs), [task activity](../crates/backmux/src/api/tasks/activity.rs) with sequence and bounded wait, and [ACP event history](../crates/backmux/src/acp/event_log.rs) have distinct scopes. `bmux.sessions.changes` lists file edits. It is not a global event subscription. A single public stream with Rex’s coverage remains unverified. |
| Script a workflow | [Lua scripts](https://www.superlogical.com/rex/docs/automate/lua-scripts) can run commands, wait for events, operate on layouts and return results. [Configuration](https://www.superlogical.com/rex/docs/customize/config) defines actions and bindings separately. | [Monty Python](scripting.md#run-a-monty-script) runs through an [isolated worker](../crates/backmux-app/src/script/mod.rs) with resource limits and a [restricted catalog](../crates/backmux/src/api/script/catalog.rs). Reads are enabled by default. Mutations require supported, authorized operations. [Checkpoints](../crates/backmux/src/api/script/checkpoint.rs) concern script execution. They do not restore process memory. |
| Delegate and intervene | The [product page](https://www.superlogical.com/rex) advertises agent launch, watching and messaging. The [agent skill](https://www.superlogical.com/rex/docs/automate/agent-skill) teaches terminal control and adds harness hooks. [Community MCP](https://www.superlogical.com/rex/docs/community/community-mcp) searches documentation and community material. These sources do not establish ACP controller handoff, durable inter-agent queues or an equivalent terminal-control MCP broker. | [MCP](mcp.md) exposes control and discovery. [ACP](../src/cli/help/commands/acp.txt) has a [broker](../crates/backmux/src/acp/server.rs), [joins](../crates/backmux/src/acp/server_join.rs), [permission handling](../crates/backmux/src/acp/server_perms.rs) and [queued messages](../crates/backmux/src/acp/server_msg.rs). [Task receipts](scripting.md#follow-a-delegation) help distinguish delivery from completion. A terminal keystroke alone supplies neither receipt. |

## Recordings, files and configuration

- **History.** [Rex capture](https://www.superlogical.com/rex/docs/reference/cli)
  supports text, HTML and VT snapshots of screen and scrollback. The reference
  describes about 64 MiB of scrollback. Its [Lua export example](https://www.superlogical.com/rex/docs/automate/lua-scripts#example-export-the-session)
  writes layout JSON. Timed rewind, seeking and video export remain unverified.
  Backmux [records screens](../src/console/record.c), plays a [pane](../src/console/mux_play.c)
  or [saved run](../src/console/recording_player.c) in both directions, and
  [exports clips](terminal_history_library.md) as interactive HTML or MP4.
  [Recording search bookmarks](../crates/backmux/src/api/recording/bookmark.rs)
  carry a run identity and search settings. Retention and purge affect availability.
- **Files and clipboard.** Rex [advertises](https://www.superlogical.com/rex)
  shared clipboard, Finder uploads with path insertion and remote agent image
  input. Client coverage and conflict behavior need device tests. Backmux
  [copies locally](../src/console/mux_copy.c) via OSC 52 and platform clipboard
  tools. [Local Codex paste handling](backmux.md#copy-and-paste) can pass
  Ctrl-V to the application. Linked recording reads are restricted to recording
  files. I could not verify arbitrary remote uploads or a synchronized clipboard.
- **Customization.** Rex [key sequences](https://www.superlogical.com/rex/docs/customize/key-sequences),
  [custom UI](https://www.superlogical.com/rex/docs/customize/custom-ui) and
  advertised themes go beyond saving a layout. Backmux [configuration](../src/cli/help/commands/config.txt)
  includes per-zone effects, movement and colors. The [key handler](../src/console/mux_keys.c)
  and Monty catalog do not establish a general user-defined keymap or UI extension API.
- **Secrets.** [Backmux vault storage](../crates/backmux/src/vault/crypto.rs),
  [launch injection](../src/cli/help/commands/secret.txt) and [masking limits](secrets.md#7-masking)
  matter for recorded workflows. Short, transformed or split values can escape
  matching. Rex documents [plain-text retained restart arguments](https://www.superlogical.com/rex/docs/features/session-restore#where-state-is-kept).
  SSH-agent forwarding addresses a different need. A Rex vault with comparable
  environment injection and recording protection remains an open question.

## Proposals in priority order

| Priority | Change and reason | Acceptance check |
| --- | --- | --- |
| 1 | Bring blocked work into one view. Start with existing ACP permissions, sign-in and task handoffs. Add opt-in OSC 7501 ingestion for ordinary programs. Keep untrusted text separate from approval actions. | Run two agents and a build. Identify which needs input, jump to it, see who can act and clear its indicator exactly once. Replaying a recording cannot trigger an approval or a notification. |
| 2 | Add a recovery preview using existing process records, startup layouts and broker session references. Show reconnect, resume, relaunch and unavailable separately. Require confirmation for commands that can repeat side effects. | Interrupt a host with one linked pane, a local service and an agent. Reconnect survivors without duplication, review lost jobs and open the last recorded frame before relaunch. |
| 3 | Connect task, process and agent events through a documented subscription with source, stable identity, cursor and a link to the relevant recording. Preserve scoped authorization. | Disconnect and resume a subscriber. Return missed events or an explicit gap. A watcher cannot approve actions or read another user’s private payloads. |
| 4 | Make remote workflows explicit. Show the remote host, connection type and reconnect behavior. Add a loopback-only forward manager and a separately confirmed file upload with destination preview. | Open a remote development server locally, revoke the forward, then send a test file to a named host. Confirm path quoting, cancellation and cleanup. Never mirror clipboards by default. |
| 5 | Evaluate customizable shortcuts and an additional client after measuring concrete navigation and device needs. Build on the process and recording APIs. | A new user can discover split, zoom, detach and playback on a compact terminal. A second view can inspect a recording and request control without taking it unexpectedly. |

## Checks and open questions

I exercised a fresh two-shell workflow at 80×24, [layout defaults](../tests/test_layouts.sh),
[clipboard and playback](../tests/test_record.sh), [linked playback](../tests/test_link_manager.sh),
[first-run approval](../tests/test_first_run.sh) and [expired login recovery](../tests/test_agent_reauth.py).
The latter uses a simulated login. The linked tests use isolated stores.
No physical reboot, remote Internet host, real OAuth grant or Rex client was
part of these checks.

For a hands-on Rex follow-up, record client and server versions and release
channels, then test a stable cross-host split, a disconnect during input,
server restart with a trusted and an untrusted command, and background
notification delivery on two devices. Use dummy credentials to check what
survives capture, restart and export. Verify whether agent messages have an
acknowledgment or a recoverable queue before relying on delivery.
