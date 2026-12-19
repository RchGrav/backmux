# ACP agents and the Backmux interface
See [Internal bmux API](bmux.md) for agent queries and provider tests.

[Docs index](index.md) | [Glossary](glossary.md) | [Secrets](secrets.md) |
[Remote machines](remote.md) | [Linked terminals](linked-workspaces.md)

**Historical design draft, 2026-12-10.** This page combines proposals and observations from that date.
The labels **(decided)**, **(agreed)** and **(filled in)** describe the draft’s review history.
They do not establish user approval or impose requirements on contributors.
For current API behavior, see the [consolidation record](internal-api.md).

Build-order status (section 10) on `dev`:

| Step | Scope | Status | Details on `dev` |
| --- | --- | --- | --- |
| 1 | Durable ACP broker (`--serve`, `--attach`, event log, replay, control handover, turns, client names, pending permissions, vault, MCP injection) | built | Broker server, segmented masked log, replay, controller/observer handover, turn events, client names, pending permission queue, vault masking, and absolute-path `type: "stdio"` MCP injection are built. Not yet added: showing who holds control on the pane name bar and Record Manager State column (section 4.8). |
| 2 | Standard sign-in through `authMethods` and browser relay | partly built | Built: `remote agent-auth` browser relay through the shim loopback tunnel, the Bus v5 non-focus-stealing sign-in approval popup across open terminals, and local ACP `auth/status` probing plus `terminal` `authMethods` sign-in (with WSL/local browser relay) in first-run setup. The local broker and interface support ACP `agent` methods. Remote sign-in still needs routing into interface panes (sections 8.1–8.2, 9.7 item 7). |
| 3 | Official ACP registry install | partly built | Built: local `registry.json` loader with 24-hour cache and offline fallback, on-demand binary archive and pinned `npx`/`uvx` install with SHA-256 and confirmation checks, `default-agent`, and local broker resolution. Missing: replacing the five pinned harnesses in `remote agent-install` (`harnesses.rs`, `deploy.rs`) for `--host` installs. |
| 4 | Backmux interface, slash commands, wizard, no-agent setup | partly built | Built: `backmux interface` (with `-c`/`--continue`, `-r`/`--resume`, `-n`/`--name`, `--model`, `--permission-mode`, `--add-dir`, `-p`/`--print`, `--output-format text\|json`, `--dangerously-skip-permissions`, and positional query), fresh session on launch, `/resume` (`/continue`) picker with live preview and ended-session restart, `/rename`, `/exit` (`/quit`) broker ownership cleanup, three-state `Ctrl-C` and two-state `Ctrl-D`, full readline input editing (`Ctrl-K`, `Ctrl-U`, `Ctrl-W`, `Ctrl-Y`/`Alt-Y`, `Alt-B`/`Alt-F`/`Alt-D`, `Ctrl-_`, `Ctrl-P`/`Ctrl-N`), persistent per-folder prompt history (`0600`, `O_NOFOLLOW`) with `Ctrl-R` reverse search, `\`+Enter newline, `Ctrl-S` stash/restore, `Ctrl-L` redraw, `?` shortcuts panel, `Ctrl-Z` suspend/`fg` resume, queued-prompt `Up` pull-back and `Ctrl-Enter` immediate send, `Ctrl-Space /`, `start shell\|interface`, prefix-only `/` and `.` menus with CLI parity, `@` completion, `/agent [--policy] [--no-sandbox]`, `/model`, `/mode`, `/options`, `/permissions`, plain-name agent commands (`/<command>`), `/clear` (`/new`, `/reset`), streaming Markdown replies, detailed transcript (`Ctrl-O`), tool calls with live tail and grouping, plan checklist, permission box, diff panel (`Ctrl-G` / `/diff`), `Ctrl-T`, `Shift-Tab`, `/wizard` (writing `policies/default.txt`), and `agent-features off`. Missing: ACP v2 whole-message upserts, `state_update`, `tool_call_content_chunk`, `terminal_update`/`terminal_output_chunk`, `plan_update`/`plan_removed`, `subagent_update` tree, `session_message`, `usage_update`, `compaction_update`, the brokered MCP call timeline view (section 6.7), and the agent that runs the system (section 6.8). |
| 5 | `msg` to ACP brokers, board, orchestration MCP tools, workflows, watchdog | partly built | Built: `backmux msg` to ACP brokers with durable queue, steering, and `backmux_msg` MCP tool. Missing: board, orchestration tools, JSON/script workflow runner, CI runner, and watchdog. |
| 6 | Sandbox and permission policies (section 9.5) | partly built | Built: `backmux network ls\|create\|inspect\|rm\|connect\|disconnect`, compiled default allow list and `allow.d` with `exclude_section` filtering, native C Linux (`pivot_root`, namespaces, private `HOME`, harness state & lock-file projection, Landlock, seccomp) and macOS (`sandbox-exec`) sandbox, host-side Rust HTTP/HTTPS/SNI allow-list proxy, live network switching, `-p` port forwarding, named permission policies (`--policy`), sandboxed ACP broker launches (default for `/agent` and `default-agent`) with host-side MCP Unix socket bridge (`backmux mcp --bridge`) and safe fallback to `ask` on kernel sandbox refusal, broker automatic permission answering (`allow_once` only; named-policy `allow` downgrades to `ask` outside a sandbox the policy did not turn off; no-controller `ask` denies immediately), live `_backmux/set_policy` switching with `allow_all` revert on controller detach and event logging, `backmux interface --dangerously-skip-permissions` and `/permissions`, sandboxed terminal harness skip-permission flag injection (exact CLI basenames, conflict-aware, original `argv` preserved for relaunch), and wizard default policy creation. Missing: sandbox options in MCP launch tools and `--sandbox` with `--host` in the shim. |

## Protocol negotiation

Backmux requests ACP v2 first. An adapter can select v1 in its first reply.
Older peers that reject v2 with `-32022` can receive one v1 request if their error allows v1.
A successful connection uses the selected version for subsequent requests.
The [migration guide](https://agentclientprotocol.com/protocol/v2/migration) distinguishes the v2 baseline from experimental features.
The broker checks for `capabilities.session.mcp.stdio` before attaching a stdio MCP server to a v2 adapter.
The [MCP-over-ACP proposal](https://agentclientprotocol.com/rfds/mcp-over-acp) remains a draft.

This page describes two connected parts. The first is a durable process
that runs an agent over the Agent Client Protocol (ACP). The second is the
Backmux interface: a program in a pane that shows that agent, runs Backmux's
own slash commands, and runs first-run setup.

## 1. Purpose

1. A person or an agent can start an ACP agent, leave it running, and
   attach to it later in a pane, on this machine or another one, without
   losing anything that happened in between. **(decided)**
2. The Backmux interface offers every client feature ACP offers: messages,
   tool calls, diffs, plans, permission requests, terminal output, subagent
   sessions, modes and models, and the harness's own slash commands.
   **(decided)**
3. Attaching an ACP agent, or an MCP server that Backmux brokers, to a pane
   shows its actions live: prompts, tool calls, MCP calls, and approvals. A
   person can also talk to the agent from that pane. **(decided)**
4. Sign-in is written once for every agent: ACP's standard sign-in methods,
   with the browser relay under them. Nothing in Backmux is specific to one
   agent. **(decided, 2026-12-08)**
5. The Backmux interface, its slash commands, and first-run setup work
   with no agent and no model. A person who cannot use agents at work can
   set Backmux up as a terminal multiplexer only, and no agent feature is
   shown. **(decided)**
6. Agents can work together through structured handoffs, a shared board,
   and workflows, built on the same commands that a person uses.
   **(decided as a goal; the design in section 9 is agreed, not decided)**

### 1.1 Principles

The draft outlined these goals on 2026-12-09.

1. Low friction and easy to use. A person does not need to read a manual
   to start.
2. The CLI stays powerful and easy to understand.
3. Anything the CLI can do is easier to do in the Backmux interface.
   **(decided)** How this is kept **(filled in)**: every command has a
   slash command or a wizard page in the interface, and a test fails when
   a command has none. The test covers commands a person uses; internal
   commands (`remote _link`, `remote _reverse`, `remote _run`, `remote
   serve`, and the shim relay) are excluded. **(agreed, from agy's
   review)**
4. Easier than zellij and tmux. **(decided)** Where the difference comes
   from **(filled in)**: the interface shows what can be done instead of
   asking the person to remember prefix keys; first-run setup sets
   Backmux up; and a person can ask the agent that runs the system.
5. Backmux has its own CI system, like GitHub's (section 9.6).
   **(decided)**
6. Backmux works across several machines that people use, not only one
   (section 9.7). **(decided)**
7. The design uses this analogy for execution protection.

   > Your agent security shouldn't be a firewall that locks agents in a
   > cage—it should be a Diamond-Like Carbon (DLC) coating on the
   > execution runtime.
   > Traditional guardrails act like mechanical brakes, adding friction,
   > latency, and constant permission stalls that grind workflows to a
   > halt. A DLC security layer is atomically thin, near-diamond hard,
   > and frictionless: agents move at full velocity without drag or
   > interruption, while prompt injections, credential leaks, and rogue
   > side effects simply cannot bond to the surface. It doesn't block the
   > work—it makes malicious state impossible to stick.

   What the image requires, in plain terms: the protection layer is thin
   and stays out of the way. It asks no questions while an agent works,
   and it adds little time to a launch. On 2026-12-10, `--sandbox` added
   2 ms to starting a program with `--network none`, and 19 ms with the
   allow-list proxy. Unwanted changes do not outlast the launch. After a
   sandboxed program ends, only its changes in these places remain: the
   working folder, writable `-v` folders, and the harness folders that the
   sandbox shares with the person's own harness. Everything else that the
   program wrote is discarded, including its private home and its `/tmp`.

   How Backmux works toward it **(filled in)**:
   - Secret values stay out of what an agent reads and what Backmux
     stores. A program receives vault values in its environment, and the
     broker masks secret values in everything it forwards and logs. The
     MCP bridge (section 9.5) holds the vault outside the
     sandbox.
   - A sandbox shows a program only the folders that its work needs, and
     the program reaches only the hosts on its network's allow list.
   - The event log and the recordings record what happened.
   - Each protection must work as designed, and tests show it from inside
     the sandbox. The sandbox is what lets a person run agents without
     permission prompts (section 9.5), so a protection that fails
     silently puts that person's work at risk.

## 2. What exists today

Each row names the code and tests that implement the part on `dev` `801889c`.

| Part | What it does | Code and tests |
| --- | --- | --- |
| Durable ACP broker (`backmux acp`) | `backmux acp --serve` runs one ACP agent as a server record, locally or with `--host`, holding `console/<id>.acp.lock` and serving `console/<id>.acp.sock`. Writes a `0600` masked segmented event log (`logs/<id>.acp.<N>`), replays to joining clients with `replay_complete`, enforces one controller and read-only observers (`_backmux/take_control`), tracks client names, turn state (`turn_started`, `turn_ended`), and pending permissions across handovers, recovers sessions via `session/resume` or `session/load`, injects vault secrets and masks output, and adds `backmux mcp --session <id>` with an absolute path and `type: "stdio"`. With `--role operator` (used by `backmux interface`), sets `BACKMUX_ROLE=operator` for the agent and its `backmux mcp` server and prepends a compact operator context block to the first prompt of a new session without recording it in the user transcript or replay. `backmux acp --attach <id>` connects an editor; direct stdio `backmux acp` remains available (and serves as the no-socket fallback). | `crates/backmux/src/acp/server.rs`, `server_spawn.rs`, `server_handshake.rs`, `server_join.rs`, `server_replay.rs`, `server_turns.rs`, `server_perms.rs`, `server_state.rs`, `server_client.rs`, `operator.rs`, `event_log.rs`, `sock.rs`, `broker.rs`, `src/runtime/remote_acp.c`, `src/runtime/remote_acp_serve.c`; `crates/backmux/src/acp/server_tests.rs`, `server_edge_tests.rs`, `server_fix_tests.rs`, `server_turn_tests.rs`, `tests/test_operator_context.sh` |
| Backmux interface (`backmux interface`) | Primary-screen interface (`ratatui` + `crossterm`) with fresh sessions on launch, `-c`/`-r`/`/resume` (`/continue`) session picker and restart, `-n`/`/rename` + terminal title, `--model`, `--permission-mode`, `--add-dir` (read-write on Linux and macOS, refusing `/`, home/ancestors, and store/ancestors/subpaths), non-interactive `-p`/`--print` (`text`\|`json` with fields `session_id`, `broker_id`, `result`, `stop_reason`; exits `0` on normal completion and nonzero on error, refused permission without `--dangerously-skip-permissions`, unknown model/mode, or running target), `/exit` (`/quit`) and starter-disconnect sole-client broker shutdown, three-state `Ctrl-C`, two-state `Ctrl-D`, full readline editing (`Ctrl-K`/`Ctrl-U`/`Ctrl-W`/`Ctrl-Y`/`Alt-Y`/`Alt-B`/`Alt-F`/`Alt-D`/`Ctrl-_`/`Ctrl-P`/`Ctrl-N`), persistent per-folder history (`0600`, `O_NOFOLLOW`) and `Ctrl-R` reverse search, `\`+Enter newline, `Ctrl-S` stash/restore, `Ctrl-L` redraw, `?` shortcuts panel, `Ctrl-Z` suspend/`fg` resume, queued-prompt `Up` pull-back and `Ctrl-Enter` send-now, an inline viewport that shrinks back after panels close, banner, input between rules, status line, `/help`, `/clear` (`/new`, `/reset`), `!<command>`, prefix-only `/` and `.` command menus with CLI parity and terminal handoff, `@` file completion, `/agent` attach/picker/install/default, plain-name agent commands from `available_commands_update`, streaming Markdown replies, alternate-screen detailed transcript (`Ctrl-O`), tool calls with live tail and grouping, inline diffs, plan checklist, permission box and watcher status (`Ctrl-T` take control), diff panel (`Ctrl-G` / `/diff`), `Shift-Tab` mode cycling, first-run setup (`/wizard`, `wizard done\|skipped`), and no-agent setup (`agent-features off`). `Ctrl-Space /` opens a new interface pane; `start interface` opens it from bare `backmux`. | `src/cli/interface.c`, `src/cli/launch_dispatch.c`, `src/console/mux_procs.c`, `src/console/mux_keys.c`, `src/runtime/config_cmd.c`, `crates/backmux/src/ui/`; `tests/test_interface.sh`, `tests/test_interface_session.sh`, `tests/test_interface_sessions.sh`, `tests/test_interface_tools.sh`, `tests/test_interface_diff.sh`, `tests/test_interface_polish.sh`, `tests/test_interface_usability.sh`, `tests/test_interface_render.sh`, `tests/fake_acp_agent.py` |
| ACP agent registry and install | Fetches the official ACP `registry.json` with a 24-hour `0600` cache at `~/.cache/backmux/acp-registry.json` and offline fallback, lists installed and available agents, installs binary archives (`.tar.gz`, `.tgz`, `.zip`) into `~/.cache/backmux/agents/<id>/<version>/` with SHA-256 verification and pinned `npx`/`uvx` packages after one confirmation, writes `.approved` markers, resolves installed agents locally, and starts the default agent. When no default policy is set, Ctrl-Space / waits for the first prompt before asking for access. | `crates/backmux/src/acp/registry.rs`, `registry_detect.rs`, `registry_net.rs`, `install.rs`, `archive_safe.rs`, `crates/backmux/src/ui/agent_picker.rs`, `agent_cmd.rs`; `tests/test_agent_registry.sh`, `crates/backmux/src/acp/registry_tests.rs`, `registry_security_tests.rs`, `archive_safe_tests.rs` |
| ACP client library | `initialize`, `authenticate`, and session new, prompt, cancel, resume, close, and steering, with a `PermissionPolicy`. The broker uses the client for local sign-in and sessions. | `crates/backmux/src/acp/client.rs`, `protocol.rs`, `mod.rs` |
| Built-in harness list and `remote agent-install` | Five built-in harnesses (claude, codex, opencode, agy, gemini) with commands, ACP arguments, and vault secret mappings, plus remote pinned installation under `~/.cache/backmux/agents/` with SHA-256 verification. | `crates/backmux/src/acp/harnesses.rs`, `deploy.rs`, `src/runtime/remote_agent.c` |
| `remote agent-auth` and Bus v5 sign-in approval popup | Runs a harness login command on a remote machine through `backmux-shim`, relays loopback OAuth callbacks over the shim tunnel, and broadcasts sign-in approvals over Bus v5 (`approval_open` / `approval_done`) to a non-focus-stealing popup above the bar across open terminals (`Ctrl-Space a` or click `[Authorize]` / `[Deny]`). | `src/runtime/remote_agent.c`, `src/runtime/remote_auth_approval.c`, `src/runtime/shim_oauth.c`, `src/store/approvals.c`, `src/console/mux_approval.c`, `src/console/bus.h`, `crates/backmux/src/oauth/`; `tests/test_agent_auth_approval.sh`, `tests/shim_oauth_test.c` |
| Managed sandbox networks (`backmux network`) | `backmux network ls\|create\|inspect\|rm\|connect\|disconnect` managing host allow lists in `~/.config/backmux/networks/<name>.txt`, built-in `none`, `host`, and compiled `default` (`data/sandbox/default-allow.txt`) extended by `~/.config/backmux/policies/allow.d/*.txt`. | `src/store/networks.c`, `src/runtime/network_cmd.c`, `data/sandbox/default-allow.txt`; `tests/test_network.sh`, `tests/network_test.c` |
| Native process sandbox (`--sandbox`) | Native C sandbox (no `bwrap`) supporting `-v HOST:PATH[:ro]`, `--read-only`, `--tmpfs PATH`, `--network none\|host\|default\|NAME`, and `-p HOSTPORT:PORT` (refusing `--privileged`) with recipe persistence. On Linux: user, mount, PID, and network namespaces, default-deny `pivot_root`, private per-launch `HOME`, git worktree support, harness config read-only with allow-listed writable state, hidden store/config/vault and host socket directories (`/run`, `/var/run`, `~/.docker/run`, `/mnt/wslg`, `/mnt/wsl`), Landlock, and seccomp. On macOS: generated `sandbox-exec` profile. | `src/sandbox/`, `src/cli/run_options.c`, `src/cli/docker_run.c`, `src/runtime/sandbox_prep.c`; `tests/test_sandbox.sh`, `tests/test_sandbox_isolation.sh`, `tests/test_sandbox_harnesses.sh`, `tests/test_sandbox_root.sh` |
| Sandbox allow-list proxy and port forwarding | Host-side Rust HTTP/HTTPS/SNI allow-list proxy bridged into the sandbox network namespace over a read-only bridge socket, enforcing exact host and SNI checks, refusing plain HTTP to ports other than 80 and CONNECT to ports other than 443, live `network connect`/`disconnect` with open-tunnel cut, and `-p` port forwarding. | `crates/backmux/src/sandbox/`, `src/runtime/sandbox_proxy.c`; `tests/test_sandbox_proxy.sh`, `crates/backmux/src/sandbox/body_tests.rs`, `http_tests.rs`, `server_tests.rs` |
| Vault and secret masking | Encrypted per-user vault (`<store>/vault`, mode `0600`, `BMV1`, XChaCha20-Poly1305 with HKDF-SHA256 machine/user key) injecting `--secret` values into process environments and masking them as `[secret:NAME]` in output, logs, and ACP/MCP traffic. | `crates/backmux/src/vault/`, `src/runtime/secret_cmd.c`, `src/runtime/secret_mask.c`; `tests/test_secret.sh` |
| `backmux mcp` | Bare `backmux mcp` (C) serves non-interactive CLI commands as MCP tools while refusing `secret` and `--secret`; Rust discovery mode (`--session`) brokers registered MCP servers from `~/.config/backmux/mcp.json` with `backmux_catalog`, `backmux_describe`, `backmux_call`, `backmux_delegate`, and secret masking. | `src/cli/mcp.c`, `crates/backmux/src/mcp/`; `tests/test_mcp.sh` |
| Messages | `msg`, `inbox`, and `monitor`. Delivers messages to terminal processes (typed behind a sender header), file-backed inboxes, and held queues across linked machines. Does not yet deliver to ACP brokers. | `src/runtime/inbox.c`, `src/console/chat_send.c`, `src/runtime/linked_msgs.c`; `tests/test_msg_sender.sh`, `tests/test_link_chat.sh` |
| Prior-boot `lost` reconciliation | Reconciles local process records left unstamped from a prior boot as `lost` (with no exit code) and unlinks their dead console sockets. | `src/store/reconcile.c`, `src/runtime/state.c`, `src/runtime/list.c`, `src/console/mux_procs.c`; `tests/test_boot_reconcile.sh` |

## 3. Terms

- **ACP agent**: a program that serves ACP, such as `claude-agent-acp` or
  `gemini --acp`. A **harness** is the agent program that a person knows by
  name (claude, codex, gemini).
- **ACP broker**: the Backmux process that starts one ACP agent, holds its
  session, and keeps the session's event log (section 4). It is a managed
  process with its own Backmux ID and name. **(agreed)**
- **Event log**: the ordered record of everything in one ACP session:
  every message in both directions, every session update, and every
  permission request and its answer. **(agreed)**
- **Controller**: the one client that may prompt, cancel, change settings,
  and answer permission requests. **(agreed)**
- **Observer**: a client that receives the session's history and its live
  updates, and cannot change the session. **(agreed)**
- **Backmux interface**: the program, written in Rust, that a pane runs to
  show an ACP session, Backmux's slash commands, and first-run setup.

## 4. The ACP broker

1. An ACP broker is a managed process with no terminal: a server record.
   `list`, `info`, `logs`, `end`, `kill`, `save`, `recall` and the Record
   Manager treat it as they treat any server. **(agreed)**
2. A broker starts one harness, locally or on a remote machine with
   `--host`, and holds one ACP session with it. **(agreed)**
3. The broker writes the event log itself. It does not depend on the
   harness to replay a session. **(agreed)** Reason, checked on
   agentclientprotocol.com on 2026-12-09: ACP v2, which adds replay
   (`session/resume` with `replayFrom`), is in Preview, not Completed. The
   ACP site says the Claude and Codex adapters implement v2, but a v1 agent
   cannot replay at all, and the broker must serve both.
4. The event log is a file in the store beside the process's other files,
   such as `logs/<id>.acp`, written as one JSON line per message
   **(filled in)**. It is owner-only (0600), and secret values are masked
   before they are written. Each harness session has its own segment,
   `logs/<id>.acp.<N>`: N starts at 1 and increases by one when the broker
   starts a new harness session (item 10). Sequence numbers continue from
   one segment to the next. **(filled in, 2026-12-09)**
5. Clients connect to the broker through a socket in the store, as clients
   connect to a terminal's broker (`console/<id>.sock`). The socket speaks
   ACP. Backmux's additions are carried only in ACP's `_meta` fields, so an
   editor through `backmux acp` and the Backmux interface use the same
   protocol. **(agreed)** The socket is bound and connected by a relative
   path from its directory, as `src/console/socket.c` does, so a long store
   path stays within the 104-byte (macOS) or 108-byte (Linux) socket path
   limit. If the system denies Unix sockets or you set `BACKMUX_CONSOLE_TRANSPORT=fifo`,
   `backmux acp` runs the agent without sharing or replay.
   In that case, `--serve` and `--attach` return an error.
   A running broker
   holds an exclusive lock on `console/<id>.acp.lock`, so a second broker
   for the same ID refuses to start. **(filled in, 2026-12-09)**
6. A client that connects receives the event log from the start, then the
   live updates. The replay covers the current segment only, which is the
   live harness session. A marker in `_meta` tells the client where the replay ends
   and live updates begin. **(agreed; marker filled in)** To a v2 client
   the broker also sends v2's `replay_complete` update (in Preview). The
   broker passes v2's optional `idempotencyKey` on `session/prompt`, so a
   retried handoff or a reconnect does not insert the same prompt twice
   while the agent still remembers the key. **(filled in; checked against
   the v2 migration guide)**
7. One client is the controller; any number are observers. A new
   controlling attach replaces the previous controller, which becomes an
   observer. Taking control is an explicit act. **(agreed)**
8. The name bar of a pane that shows a broker, and the State column of the
   Record Manager, show who holds control: a pane label, `editor`, or an
   agent's name. **(agreed)**
9. The broker adds Backmux's MCP server (`backmux mcp --session <id>`) to
   each new or loaded session, puts vault secrets in the harness's
   environment, and masks secret values in everything it forwards. This is
   today's `backmux acp` broker code, moved into the broker process.
   **(agreed)**
10. A broker that was restarted rebuilds the harness's state where the
    agent supports it: in ACP v1 with `session/load` (gated by
    `loadSession`) or `session/resume`; in v2 with `session/resume`, which
    replaced `session/load`. Otherwise the broker starts a new harness
    session and says so in the event log. **(filled in; checked against
    the v2 migration guide)** After a successful `session/load` or
    `session/resume`, the broker keeps writing the same segment and does not
    log the history that the harness replays in answer, because the
    segment already holds it. A new harness session starts a new segment.
    **(filled in, 2026-12-09)**
11. With no client connected, the broker keeps running. A permission
    request then waits for a controller; it is not answered by a default.
    **(filled in)**

## 5. Messages to an ACP agent

1. People and agents can send a message with `backmux msg`. A local ACP
   broker suggests `backmux_msg` only while a session MCP server that listed
   the tool remains connected. The tool supplies the broker ID from
   `--session` to `backmux msg --as <id>`. See [MCP connection status](mcp.md#check-the-session-mcp-connection).
2. When the target record is an ACP broker (`acp_broker` or `acp _serve`),
   `backmux msg` routes over `<store>/console/<id>.acp.sock` via
   `_backmux/msg` (never stealing controller role or emitting
   `controller_changed`). The broker delivers the message as a
   `session/prompt` with `_meta.backmux.msg` metadata and never types it into
   a terminal (`--no-enter` is refused). When the target is a terminal
   process, delivery is unchanged. **(built)**
3. When a prompt is already running, the broker is starting up, or the broker
   is not running:
   - A v2 agent accepts a new `session/prompt` during active work when the
     durable queue is empty: the broker forwards the message immediately with
     a random 128-bit `"idempotencyKey"`.
   - A v1 agent's prompt request lasts the whole turn, and many v1 agents
     reject a second one. When `_session/steering` is advertised in
     `agentCapabilities._meta` and the queue is empty, the broker forwards
     `_session/steering`; otherwise the broker persists the message in a
     durable on-disk queue (`<store>/<id>.acp.queue`, mode `0600`, under
     `flock`, `fsync`ed on temp file and parent directory) and drains entries
     in the order sent after `initialize` or each `turn_ended`.
   - The broker binds `<store>/console/<id>.acp.sock` before running the agent
     `initialize` handshake so `_backmux/ping` and `_backmux/msg` answer
     immediately during startup (queueing messages and draining them as soon
     as `initialize` completes).
   - When the broker is not running (socket missing, connection refused,
     connection reset, or RPC timeout), `backmux msg` appends directly to the
     durable queue using the same CLI-generated 128-bit idempotency key and
     reports the position on stderr. Deduplication matches strictly on the
     128-bit `idempotencyKey` (both against `.acp.queue` and against
     already-delivered keys recorded in `.msgs`), never on the 6-hex display
     ID; a colliding 6-hex ID with a different key is reassigned a fresh ID
     and returned to the caller so distinct messages are never dropped.
   - Queued entries are marked `sending` (`fsync`ed) before writing to agent
     stdin and removed only when the agent answers that entry's matching
     `session/prompt` request `id` (`result` or `error`; error answers are
     recorded as `refused by agent: <error>` in `.msgs` and not resent). If a
     queued entry's real serialized prompt exceeds 4 MiB for the active
     session ID, it is removed from `.acp.queue` (freeing the 4 MiB queue cap)
     and recorded in `.msgs` as `not delivered: too large for this agent's
     session` (masked, deduplicated by key, and logged as `msg_failed`) so the
     queue holds only deliverable entries and moves on without spinning.
     Pending/sending entries survive agent exits, broker restarts, and
     `backmux purge` (`backmux rm` removes them with the record). Non-UTF-8 or
     malformed lines are preserved verbatim as raw bytes with a single warning
     on stderr (without quoting their contents).
   - Each ACP broker enforces the 20-messages-per-minute rate limit (`-32003`,
     monotonic clock online and checked on offline queue too) and validates
     sender names against ID, alias, or `name@machine` rules (`-32602`). The
     queue holds up to 64 messages (and 4 MiB total), and serialized prompts
     exceeding 4 MiB are refused at acceptance time; when full, both the
     broker (`-32002`) and offline `backmux msg` refuse with a non-zero exit
     and leave existing queued messages untouched. `backmux msg <target>
     --received` lists `.msgs` history entries and pending queue entries with
     secret values masked. **(built)**
4. Handoffs between agents can carry structured data: an optional JSON object
   `payload` in `_meta.backmux.msg` is accepted and forwarded by `_backmux/msg`
   **(built)**; schema checking against a workflow schema belongs to
   section 9 **(agreed, not yet built)**.
5. Messages between machines go over the link between linked machines.
   There is no second protocol between machines. **(built)**
6. The broker shows each prompt to the other clients. When the controller
   sends `session/prompt`, the broker logs it and sends it to every other
   joined client as `session/update` notifications with `sessionUpdate`
   `user_message_chunk`, one per content block. When a prompt comes from
   `_backmux/msg` or the durable queue, every joined client (both controller
   and observers) receives `user_message_chunk`. A text block keeps its
   text. Another block becomes a placeholder such as `[image]` or
   `[resource: <uri>]`. A client that joins later receives the prompt in the
   replay, before the agent's reply. Secret values are masked in the event
   log, `user_message_chunk`, and `.msgs`. **(built)**
7. The broker reports turn state as `_backmux/event` notifications. A turn
   is the time while at least one forwarded prompt has no response from
   the agent. The broker sends `{"type": "turn_started"}` when it forwards
   the first prompt, `{"type": "turn_ended", "stopReason": ...}` when the
   last response arrives, and `{"type": "msg_queued", "id": ..., "from": ...,
   "position": ...}` when a message is queued. After an error response,
   `stopReason` is null and `error` holds the message; when the agent exits
   during a turn, `error` is `"agent exited"`. The log keeps turn events,
   and a client that joins during a turn receives `turn_started` at the end
   of the replay, before `replay_complete`. The interface shows "running" on
   the left of its status line during a turn, in both controlling and
   watching panes, and prints a notice on `msg_queued`. **(built)**
8. A client can name itself in `initialize` with
   `_meta.backmux.client.name`. The broker removes control characters and
   keeps at most 64 characters. The interface sends "<chat name>'s
   interface", from the `chat-name` setting, or "interface" when the
   setting is unset. A client that sends no name, such as an editor through
   `backmux acp --attach`, is named `editor <client ID>`. The events
   `controller_changed` (`controllerName`, `previousName`),
   `client_overflow` and `client_closed` (`clientName`),
   `permission_requested` (`controllerName`) and `permission_answered`
   (`answeredByName`) carry the names, so the interface says "Control
   moved to rich's interface" rather than a client number. **(built)**
9. The broker sends an agent's `session/request_permission` to the
   controller only. It also sends every joined client a `_backmux/event`
   of type `permission_requested` (`toolCall`, `controller`,
   `controllerName`), and one of type `permission_answered` (`toolCall`,
   `outcome`, `answeredBy`, `answeredByName`) when the controller answers
   or `session/cancel` answers it cancelled. The log keeps both, and the
   replay sends both, so a watching pane counts the open requests and
   shows "waiting for <controller name>". **(built)**

## 6. The Backmux interface

1. The Backmux interface is a program in an ordinary managed terminal.
   Recording, `screenshot`, `send`, layouts, and remote panes work with it
   unchanged, and an agent can test it with `screenshot` and `send`. The C pane
   compositor knows nothing about ACP. **(agreed)**
2. The screen has an output area, and below it an input area between two
   horizontal lines, as an agent harness has. **(decided)** A recording of
   it plays in libth's Agent split-screen mode like a recording of any
   other harness. **(agreed)**
3. Today, `backmux` starts the person's shell in the first pane. Once the
   Backmux interface works, it may become what `backmux` starts.
   **(decided)**
4. The output area summarizes recognized Backmux actions by agents. The
   detailed transcript uses the same summaries. Both omit routine help
   lookups and reads of terminal images. Permission requests still show
   the operation for review. Broker events retain the masked tool data.
   This display rule applies to tool calls the adapter identifies. It
   leaves messages and commands typed by the user unchanged.
   The output area includes the following items.
   - message text from the person and the agent, and the agent's
     reasoning text, folded by default **(filled in)**;
   - tool calls and their updates: kind, title, status, and output;
   - diffs, file by file, with added and removed lines;
   - the agent's plan, with each entry's status;
   - terminal output that a tool call produced;
   - subagent sessions, as a tree under the session that started them;
   - token usage, and compaction progress;
   - in v2, the session's state (`running`, `requires_action`, `idle`,
     `unknown`), work still running in the background, and notices.

   The update names differ between versions; the interface handles both.
   v1 sends message chunks, `tool_call` and `tool_call_update`, `plan`,
   `current_mode_update`, `config_option_update`, and
   `available_commands_update`. v2 sends whole-message upserts
   (`user_message`, `agent_message`, `agent_thought`), `state_update`,
   `tool_call_content_chunk`, an agent-owned terminal stream
   (`terminal_update`, `terminal_output_chunk`), `plan_update` and
   `plan_removed`, and `replay_complete`. Both define `subagent_update`,
   `session_message`, `usage_update` and `compaction_update` (checked on
   the v2 migration guide and the RFD updates page, 2026-12-09). The exact
   list follows the schema version Backmux pins.
   **(decided: every feature; the list is filled in)**
5. A permission request shows its options. The controller chooses one with
   a key or a click. An observer sees the request and who answered it.
6. Slash commands:
   - The harness sends its commands with `available_commands_update` (and
     in v2 also in the `session/new` and `session/resume` responses). The
     interface lists them, and choosing one sends it to the harness.
     **(decided)** ACP sends a command as ordinary prompt text that starts
     with `/` (for example `/web agent client protocol`), and the agent
     recognizes it. So the interface must run its own commands itself and
     never send them to the agent (checked on the Slash Commands page).
   - Modes, models, and other session settings arrive as Session Config
     Options. The interface shows and changes them. **(decided)** Session
     Modes still exist in v1 but the ACP site says to use config options
     instead, and v2 turns modes into config options.
   - Backmux's own commands run in the interface and work with no agent:
     for example, start a shell or a program, attach a process, connect a
     machine, add a secret, add an MCP server, install or sign in to an
     agent, and run the wizard. **(decided)**
   - A Backmux command and a harness command must never share a name. The
     interface lists them in separate groups. Backmux's commands are plain
     (`/shell`); a harness's commands carry its name (`/claude:review`),
     and the interface sends the harness its own form (`/review`).
     **(agreed; the naming proposed in section 12)**
7. Brokered MCP servers: a pane can show the MCP calls that pass through
   `backmux mcp` for a session, with the tool, its arguments, its result,
   and the time, masked. **(decided)** Today `backmux mcp` runs as a child
   of the harness, which starts it from the `mcpServers` entry the broker
   adds, and it records nothing. It will send each masked call to the
   broker named by `--session`, and the broker writes it into the event
   log, so ACP and MCP events form one timeline. **(filled in)**
8. An agent that runs the system: a person can ask, in plain words, for a
   launch, a setting, or an arrangement, and an agent carries it out with
   Backmux's MCP tools. It can create layouts, set up zones, connect remote
   machines, and run workflows. **(decided)** The agent is a harness that
   the person already has installed and signed in, with Anthropic, OpenAI,
   Google, or another AI company; Backmux finds it (section 7). It is off
   in a setup with no agents. **(decided)**
9. An agent can also use the multiplexer features alone, as a person does
   today, without the agent that runs the system. **(decided)**

## 7. First-run setup and the no-agent setup

1. Bare `backmux` on a terminal opens a shell prompt by default. While
   `wizard` and `default-agent` are unset (and `agent-features` is not
   `off`), chat stays hidden and the active pane's name bar shows
   `Ctrl-Space /: agents and setup` (using the configured prefix key).
   Press `Ctrl-Space c` to open chat.
   Pressing `Ctrl-Space /` opens `backmux interface`, where first-run setup
   chooses the default agent and finishes by asking whether bare `backmux`
   should open the interface (`start interface`) or keep opening the shell
   (`start shell`). `/wizard` runs the full setup questions again at any
   time. **(decided)**
2. Before it asks anything, the wizard looks for harnesses that are already
   installed and signed in. When it finds one, it offers that harness as
   the agent that runs the system, and the person can set Backmux up by
   asking it. When it finds none, the wizard asks its questions itself.
   **(decided)** How it checks **(filled in)**: a harness's program on
   `PATH` or under `~/.cache/backmux/agents/`, then the ACP `initialize`
   response and its sign-in state where the agent reports one. The check
   never reads the harness's credential files. ACP's sign-in state query
   is Completed: `auth/status` and `auth/status_update`, offered by an agent
   that advertises the `auth.status` capability, are in the v1 and v2
   schemas (RFD updates page, checked 2026-12-09). An agent without it
   reports only its `authMethods`, or fails `session/new` with an
   `auth_required` error. Then the wizard tries a session and reports the
   result; it never assumes.
3. The wizard asks how the person will use Backmux, and writes the answers
   to `~/.config/backmux/config` with the same checks as `backmux config
   set`. **(decided)**
4. One answer is "no agents". With it, Backmux shows no agent feature:
   chat, Assist, agent marks, ACP agents, MCP, and the agent that runs the
   system. The terminal multiplexer, the Record Manager, layouts,
   recordings and remote machines work as they do today. **(decided)**
5. The setting is one config value, `agent-features on|off`
   **(filled in, 2026-12-09: `agents` already holds the list of extra
   harness program names)**. `backmux config` can change it later.
   First-run setup also saves `wizard done|skipped` (recording that setup was
   finished or skipped).
6. Other wizard questions **(filled in)**: the chat name; whether to use
   remote machines (then `backmux connect`); which agents to install and
   sign in to; and whether `backmux` starts with the shell or the
   interface.

## 8. Sign-in and agent install

**Agent via Codex** identifies the harness providing the agent. The agent has
its own name for chat and session selection. Backmux keeps the registry ID
(`codex-acp`) for launch requests and saved settings.

**Connected** means the adapter opened a session. An account report can
be stale. The first prompt can still fail if a login expired. When an agent
started here rejects a prompt for authentication, the controlling interface
opens sign-in for the local direct connection. Remote agents and proxy routes
keep their own authentication paths. A replayed failure does not open sign-in.

Select a method and press Enter. For [terminal authentication](https://agentclientprotocol.com/rfds/auth-methods),
review the command and press **y** to run it or **Esc** to cancel. On success
Backmux starts a new session. Send the prompt again yourself. If Claude offers
no terminal method, run `claude auth login` in a shell, then choose Claude in
`/agent` again. This does not renew a login silently.

On 2026-12-18, an isolated initialization of [claude-agent-acp](https://github.com/agentclientprotocol/claude-agent-acp)
0.115.1 returned Claude Subscription and Anthropic Console terminal methods
with both v1 and v2 greetings. The [adapter](https://github.com/agentclientprotocol/claude-agent-acp/blob/main/src/auth-methods.ts)
can vary the choices by environment. Backmux uses the methods returned at runtime.
[The terminal test](../tests/test_agent_reauth.py) uses a local adapter and
a simulated authorization prompt. It covers a v1 prompt error and the
[v2 idle update](https://github.com/agentclientprotocol/claude-agent-acp/blob/main/src/v2/outcome.ts)
that carries a failed login after the agent acknowledged the prompt.
It does not contact Anthropic.


1. Open Providers with **p** in `/agent` to check the selected adapter.
   The check uses [ACP account status](https://agentclientprotocol.com/rfds/get-auth-state) when advertised.
   It creates no session. The wizard can try a session when status is inconclusive.
   A v1 adapter can accept a v2 greeting without seeing the terminal sign-in capability.
   If sign-in is required and no terminal method was returned, Backmux reconnects with a v1 greeting to discover login methods.
   The second connection does not create a session.
   The Rust ACP client supports `authenticate` for v1 and `auth/login` for v2.
   The picker forwards the selected agent method to the broker for login before opening a session.
   It also offers compatible provider keys and terminal sign-in methods. It does not log out an account.
   See [provider discovery](provider-sources.md).
2. Terminal sign-in rules from the ACP Authentication page that Backmux
   follows:
   - The client builds the command from its own agent configuration; the
     method gives only `args` and `env`.
   - The client passes `args` as separate arguments, and does not offer
     terminal sign-in through a launch target that parses arguments again,
     such as a remote shell. So a `--host` sign-in passes the arguments
     through the shim as a list, never through `sh -c` or an ssh command
     line.
   - The client does not apply `env` entries that change program lookup,
     loading, shells, or proxy and TLS trust (`PATH`, `LD_*`, `DYLD_*`,
     `NODE_OPTIONS`, `PYTHONPATH`, `BASH_ENV`, `HTTPS_PROXY`,
     `SSL_CERT_FILE`) without the person's approval, and shows `args` and
     `env` before the launch.
3. Under both methods, a sign-in that opens a browser on a remote machine
   opens it on this machine, and the browser's callback returns through the
   shim's loopback tunnel. On WSL, the address opens through Windows
   interop. **(decided, 2026-12-08)**
4. The person's own long-lived token (for example `CLAUDE_CODE_OAUTH_TOKEN`)
   comes from the vault, never from a record, layout, recording, or log.
   **(decided, 2026-12-08)**
5. Agents are installed from the official ACP registry
   (`registry.json`): a binary archive for the platform, or a package run
   through `npx` or `uvx`. The registry replaces the five pinned
   harnesses. A broker starts the copy that the install put in place.
   **(decided, 2026-12-08; starting the installed copy agreed)**
6. The registry's specification (the ACP Agent Registry RFD, Completed)
   gives a binary entry `archive`, `cmd`, `args` and `env`, and no digest
   field. The live file adds `sha256` to some entries: on 2026-12-09 it
   listed 47 agents, 25 with binaries, and 37 of their 149 platform
   entries had no `sha256`. The local binary installer requests confirmation
   before downloading an archive, even when the registry supplies a digest.
   It reports a missing digest and rejects a mismatch after download.
   See [the installer](../crates/backmux/src/acp/install.rs) and
   [the registry tests](../crates/backmux/src/acp/registry_tests.rs).
7. The registry defines binaries only for macOS, Linux and Windows on
   `aarch64` and `x86_64`. On other processors (`armhf`, `mipsel`,
   `riscv64`) only `npx` and `uvx` agents can be installed.

## 9. Working together

The draft proposes JSON and scripts as workflow formats.

1. Primitives. Every piece is a CLI command and an MCP tool, so a person,
   a script, and an agent use the same calls **(agreed)**:
   - broker: start, prompt, steer, take control, observe;
   - board: post, subscribe, read;
   - worktree: create and remove a git worktree for a role;
   - layout: arrange a run's agents in a zone.
2. The board is an append-only event log for one workflow run, in the
   store. Roles post claims, results, and verdicts. A subscriber is woken
   when a post arrives, so no agent polls. **(agreed)**
3. A workflow file can be JSON or a script. **(decided)** A JSON workflow
   names roles (harness, `--host`, secrets, MCP scope, worktree), the
   handoffs between them (pipeline, generate and verify, parallel shards,
   council), permission gates, verifier steps, and a layout. Backmux turns
   it into the primitive calls. A script calls the primitives directly.
   **(agreed)**
4. A verifier step gives the verifier the work, not the producer's
   reasoning. **(agreed)**
5. A permission request from any agent in a run shows in that agent's pane
   and in one notice on the bar. **(agreed)**
6. A watchdog shows one notice, naming the agent, when **(agreed)**:
   - a permission request has waited N minutes;
   - a prompt is running and no session update has arrived for N minutes;
   - a broker ended before its workflow did.

   Enter on the notice attaches that agent's pane. N is a setting.

### 9.1 Collaboration patterns

Each pattern below is built from the primitives in item 1. The last column
names what each pattern needs that item 1 does not yet have. These are
proposals for review.

| Pattern | How it runs | Needs |
| --- | --- | --- |
| 1. Competitive sandboxing (best of N) | N roles get the same task, each in its own worktree, on the same or different harnesses. Each posts its result to the board. A judge role, or the person at a gate, picks one; Backmux keeps that worktree and removes the others. A layout shows the N panes side by side. | A **select** step (keep one worktree, remove the rest); a view that compares the N diffs. |
| 2. Councils and roundtables | M roles debate in rounds. In each round every role posts once; the next round starts when all have posted, and each role then reads every post. It ends at agreement or at a round limit. A moderator role can sum up. | A **barrier** (wait until every role, or a quorum, has posted); **blind posts** that stay hidden until the round closes, so the first poster does not anchor the rest; a round limit. |
| 3. Generator and verifier | A generator posts work; a verifier gets the work (files, diff, test output), never the generator's reasoning, and posts a verdict with findings. A failed verdict goes back to the generator. The loop ends at a pass or at an iteration limit. | A **verdict schema** (pass or fail, findings); an iteration limit; the board must keep reasoning out of what the verifier receives. |
| 4. Role pipelines | Stages in order (for example spec, implement, test, document), each a role. Each stage passes a structured handoff to the next. A gate between stages can wait for the person. | **Gates** that the person answers from the bar notice or the pane; a handoff schema per stage. |
| 5. Domain sharding | A list of work items is split across a fleet of roles, each in its own worktree. Each role claims an item before it starts, so no two roles take the same one. A merge role, or the person, combines the results. | **Claims with a lease**: a claim expires if its role stops, and the item returns to the list; a **merge** step. |
| 6. Agents as tools across harnesses | An agent calls another harness as a tool through MCP and gets a structured result back. ACP subagent sessions show as a tree under the session that started them (section 6.4). | The existing `backmux_delegate` MCP tool sends a message and can start a harness (`crates/backmux/src/mcp/discovery.rs`), but it does not return the delegate's result. It needs a **wait for result** form with a timeout. |
| 7. Hybrid patterns and recovery | Patterns combine: shards, each with a verifier; a council that judges a best-of-N. Recovery uses the durable parts: the board survives any agent, so a replacement agent resumes from the run's board; an expired lease returns work; the watchdog reports stalls; a person can take control of any pane; idempotency keys stop a retried step from running twice; a git commit after each step gives a point to return to. | **Budgets** per run and per role (time, turns, and token usage where the agent reports it); **replace a role**: start a new agent from the board's state; per-step commits. |

Three more needs apply to every pattern above **(agreed, from agy's
review)**:

- **Wake on topic or mention.** A role subscribes to topics, and is woken
  only by a post on one of its topics or a post that names it
  (`@role`). Waking every role on every post would spend each agent's
  context in a large council or fleet.
- **Failover on quota or stall.** A stalled role, or one whose provider
  reports a rate or quota limit, can switch model through the session's
  settings, or hand its worktree and its place on the board to a role on
  another harness. ACP's Quotas and Limits RFD (Draft) adds `quota/status`
  and a `Quota exceeded` error that says which limit was reached and when
  it resets; the watchdog uses it from agents that advertise `quota`.
- **Evidence on posts.** A post can attach artifacts that do not change
  after posting: a git diff, a test log, or a `screenshot --image` PNG. A
  verifier or judge reads the artifacts, not the producer's summary of
  them.

New primitives that the patterns add to item 1: select, barrier, blind
posts, verdicts, gates, claims with a lease, merge, wait for a delegate's
result, budgets, replace a role, topic and mention subscriptions, failover,
and attachments. Each is a CLI command and an MCP tool,
like the others.

### 9.2 Scripting

The draft proposed scripting in Node, Python (through `uv`), and Lua, with
functions for the ACP parts. **(decided as a direction; the shape below is
filled in)**

1. Every primitive is already a CLI command and an MCP tool (item 1). The
   broker socket and the board also speak JSON. So any language can drive
   Backmux with no special support; the libraries below only make it
   shorter.
2. Small client libraries for Node and Python wrap the primitives: start a
   broker, prompt, observe its events, post to the board, wait on a
   barrier, and so on. A Python script runs with `uv run`, which fetches
   Python and the library when they are missing.
3. Lua 5.4 is built into Backmux (the `mlua` crate with Lua compiled in),
   so scripts run with nothing installed. It is Lua 5.4, never LuaJIT:
   LuaJIT does not support `riscv64` or soft-float `mipsel`, and Lua 5.4 is
   plain C. **(agreed, from agy's review)** That also serves
   a setup with no agents: a Lua script can arrange layouts, start
   programs, and react to their output. Whether Lua builds for every
   release target, including `mipsel` and `riscv64`, is checked before the
   choice is final.
4. A workflow file in JSON (item 3) is run by Backmux itself. A script is a
   workflow too: it is started as a managed process, so it has a record, a
   log, and a pane, and `end` stops it.

### 9.3 MCP servers for every agent

The draft proposed an MCP registry that Backmux supplies to every agent
through progressive discovery that depends on the agent's context.
**(decided as a direction; the shape below is filled in)**

1. What exists: `backmux mcp` registers MCP servers in
   `~/.config/backmux/mcp.json`, starts each one on first use, and gives
   it secrets from the vault. Discovery mode offers `backmux_catalog`,
   `backmux_describe`, `backmux_call`, `backmux_msg` and `backmux_delegate`.
   Operator sessions also offer `backmux_view` for terminal sharing
   (`crates/backmux/src/mcp/discovery.rs`). The broker adds it to
   every ACP session (section 4.9).
2. Context: the catalog lists first the servers that fit the agent's
   context: its role and MCP scope in a workflow, its project folder, and
   tags. The agent asks for more only when it needs them, so the full list
   never fills its context.
3. Install: servers can be added from the official MCP registry. Unlike
   the ACP registry, it is a paged web API
   (`https://registry.modelcontextprotocol.io/v0.1/servers`, checked
   2026-12-09), not one file. An entry lists `packages` (npm, PyPI, OCI,
   or an MCPB bundle, run over standard input and output) and `remotes`
   (servers reached over streamable HTTP or SSE).
4. A package's environment variables that the entry marks as secret are
   asked for at install, stored in the vault, and given to the server
   with `--secret ENV=NAME`. **(agreed, from agy's review; the `isSecret`
   field is agy's reading, not yet checked)**
5. Today `crates/backmux/src/mcp/upstream.rs` starts servers as local
   programs only. Installing `remotes` needs a streamable HTTP client.
   Proposal: packages first, remotes after. **(filled in)**
6. npm and PyPI packages carry no digest in the registry; they rely on
   their package registries' own checks. Only MCPB bundles carry a
   `fileSha256`, which Backmux checks. **(agreed, from agy's review)**
7. Every call is masked and appears in the agent's event log (section 6.7).

### 9.4 Backmux as a server to editors and other systems

The draft proposed that Backmux, as an ACP server and an MCP server, offer
its features to editors such as VS Code and to other systems that speak MCP
or ACP, for example debugging full-screen terminal programs.
**(decided as a direction; the shape below is filled in)**

0. ACP carries MCP; MCP does not carry ACP. **(decided)** An ACP session
   lists the MCP servers it uses, and the broker adds Backmux's own to each
   session (section 4.9). The ACP site confirms it: "The Client passes the
   user's configured MCP servers to the Agent in `session/new`", and a
   client that wants to provide its own tools exposes them as an MCP server
   in that list (ACP and other protocols page). MCP-over-ACP, which would
   carry MCP requests inside the ACP connection, is a Draft RFD. MCP has no way to carry an ACP session. So ACP is
   the full outside face: a client that speaks ACP gets the session, its
   updates, and its approval questions. A client that speaks only MCP gets
   tools, and nothing else.
1. What exists: `backmux mcp` with no arguments offers every command as an
   MCP tool, except `attach`, `shell`, `manager`, `top`, `mcp` and `acp`
   (`src/cli/mcp.c`). Each tool takes the command's arguments as a list.
   An editor's agent can therefore start a full-screen program with
   `detach`, type into it with `send`, wait with `wait`, and read it with
   `screenshot`. `backmux acp` offers a harness to an editor (section 2).
2. Screens as images: a tool result is text only today. `screenshot` with an
   image will return the PNG as MCP image content, so the editor's agent
   sees the screen, with its rulers and cursor mark. Secret values on the
   screen are masked in the screen's cells before the PNG is drawn; text
   masking alone would not reach an image. **(agreed, from agy's review)**
3. Typed tools for the debugging loop: `screenshot`, `send`, `wait`, `detach`,
   `resize` and `logs` get their own input schemas (target, keys, match,
   timeout), in addition to the argument-list form, so an editor's agent
   calls them correctly without reading help pages.
4. The agent that runs the system (section 6.8) is offered to editors as
   an ACP agent, so a person in an editor can ask it to arrange panes,
   start programs, or run workflows.
5. An editor can attach to a brokered session as its controller or an
   observer, through `backmux acp` (section 4.5).
6. The CLI tools exposed through MCP exclude `vault` and reject
   `--secret` arguments. The API lists credential names without their values.
7. One MCP server: bare `backmux mcp` is C (`src/cli/mcp.c`), and the
   broker's MCP server is Rust (`crates/backmux/src/mcp/`). Both move
   into the Rust crate, so typed tools, images, masking, and the list of
   refused commands are written once. **(agreed, from agy's review)**
8. Terminals for an agent depend on the ACP version (checked on the v2
   migration guide, 2026-12-09):
   - In v1, a client can offer terminals (`clientCapabilities.terminal`,
     `terminal/create`). When Backmux is the client, such a terminal runs
     as a managed process, so it is recorded, read with `screenshot`, and
     attached in a pane like any other.
   - v2 removes client terminals and the client file system. A client that
     wants to offer command execution provides an MCP server in
     `mcpServers`. Backmux's own MCP server is that server: its `detach`,
     `send`, `wait` and `screenshot` tools give a v2 agent managed terminals.
9. v2 rules for the MCP servers that the broker adds: each entry has
   `"type": "stdio"` (or `"http"`), each name is unique, and a stdio
   `command` must be an absolute path. Today the broker's default
   `backmux_bin` is `backmux` (`crates/backmux/src/acp/broker.rs`), a
   bare name, which a v2 agent rejects.

### 9.5 Sandboxes and permissions

**Proposed launch and isolation behavior, 2026-12-09**

- Agents work in workflows without a stream of questions to the person.
  Backmux keeps its own security standard with its own sandbox, not
  bubblewrap. Backmux never runs `bwrap`, not even as a fallback.
- Every agent is launched with its own permission checks off ("yolo").
  The sandbox is the boundary.
- Permissions are set upfront, in one way that is the same for every
  agent.
- Isolation is set with options like Docker's, on the command line, and
  the same options are reachable through MCP, ACP, and the Backmux
  interface.
- Agents can be launched directly, as well as from workflows.
- A sandbox does not block the work (section 1.1, principle 7). For
  example, the sandbox gives a sandboxed Claude Code the person's own
  sign-in file and Claude Code's
  lock files, so the sandboxed agent and the person's own Claude Code do
  not sign each other out. Implemented:
  the sandbox shares `~/.claude` (or `CLAUDE_CONFIG_DIR`), `~/.codex` (or
  `CODEX_HOME`), and `~/.gemini/antigravity-cli` read-write so locks and
  atomic credential updates coordinate with host runs. Every existing entry
  outside each harness's write allow-list—plus read-only placeholders for
  absent auto-loaded configs—stays read-only, while script, daemon, control,
  and cache directories use private `tmpfs`. Remaining limit: Claude's
  `projects/*/memory`, Codex's memories database, and the working directory's
  own `.claude/` and `AGENTS.md` remain writable.

The rest of this section is **(filled in)** unless marked.

1. Without `--sandbox` (or a policy enabling it), Docker's isolation
   options are refused at launch with "Backmux is not containerized":
   `-p`/`--publish`, `-v`/`--volume`, `--cap-add`/`--cap-drop`, and
   `--privileged` (`src/cli/run_options.c`,
   `docs/docker-familiarity-contract.md`).
2. Ordinary Backmux commands stay open. `backmux`, `shell`, `run`, `detach`, `call`, `server`,
   `create`, panes, and the Record Manager never sandbox a program or limit
   its network unless the person asks, so a person who uses Backmux as a
   multiplexer is never sandboxed or firewalled. No setting turns the
   sandbox on for every launch.
2a. `--sandbox` on any launch (`run`, `detach`, `call`, `server`,
   `create`) starts the program in a sandbox. A broker starts its agent in
   one by default. A saved record keeps its sandbox options, as it keeps
   its other launch settings, and so does a workflow role.
3. With `--sandbox`, Docker's options take effect instead of being
   refused, with Docker's meaning where Backmux can give it:

   | Option | Effect |
   | --- | --- |
   | `-v HOST:PATH[:ro]` | Make `HOST` visible at `PATH`, read-only with `:ro`. |
   | `--read-only` | Make everything read-only except `-v` paths and `--tmpfs`. |
   | `--tmpfs PATH` | An empty, private, writable folder at `PATH`. |
   | `--network none` | No network. |
   | `--network host` | The machine's network, unrestricted. |
   | `--network NAME` | Only the hosts that network `NAME` allows, through Backmux's proxy (item 3a). |
   | `--network default` | The default allow list (item 5): harnesses and development. The default in a sandbox. |
   | `-p HOSTPORT:PORT` | Forward a port on this machine into the sandbox. |
   | `-w`, `-e`, `--env-file`, `--secret` | As today. |
   | `--privileged` | Still refused. |

3a. The draft proposes Docker-style commands for network allow lists.
   - `backmux network ls` lists the networks: `none`, `host`, `default`,
     and the person's own.
   - `backmux network create NAME --allow HOST... [--from NETWORK]`
     makes a network that allows those hosts, optionally starting from
     another network's list. `--allow` is Backmux's own option; Docker
     networks have no host list.
   - `backmux network inspect NAME` shows its hosts, section by section,
     with where each came from.
   - `backmux network rm NAME` removes one of the person's networks.
   - `backmux network connect NAME TARGET` and `disconnect` change the
     network of a running sandboxed process, as in Docker.
   - A network is a file of the allow-list form in
     `~/.config/backmux/networks/NAME.txt`, so a person can also edit it
     by hand. `default` is compiled in, and files in
     `~/.config/backmux/policies/allow.d/` extend it.

   Without `--sandbox`, these options keep today's errors, and each error
   says that `--sandbox` makes the option work. The Docker familiarity
   contract and the `run` help page change with this.
4. A sandbox always: hides the store, `~/.config/backmux`, and the vault;
   gives the program only the secrets mapped to it; keeps the working
   folder writable (for a role, its worktree); gives a private temporary
   folder and a private process list. The MCP bridge runs outside the
   sandbox, because it needs the store and the vault; the broker passes in
   one socket. **(MCP bridge: agreed, from agy's review)**
5. Permissions upfront. A **permission policy** is a named set of
   sandbox options plus the answers to agents' permission requests. It
   applies to any agent, from any harness:
   - Sandbox options, as in item 3.
   - Answers to ACP `session/request_permission` by the kind of tool call
     (ACP's kinds: read, edit, delete, move, search, execute, think,
     fetch, other): `allow`, `ask`, or `deny`. The default policy for a
     sandboxed agent answers `allow` to every kind, so the agent runs
     without questions; the sandbox sets the limits.
   - The broker answers each request from the policy and writes the
     answer to the event log. A harness's own permission checks are
     therefore handled the same way for every agent, through ACP, with
     nothing per harness.
   - An agent run as a terminal program (not over ACP) is started with its
     harness's own option for skipping permission checks, listed in the
     harness's registry entry in Backmux (for example Claude Code's
     `--dangerously-skip-permissions`).
   - Policies are files in `~/.config/backmux/policies/<name>.txt` (`0600`
     in a `0700` directory; symlinks and group/world-writable directories or
     files are refused). Plain-text `key value` lines with `#` comments;
     unknown keys, duplicate scalar or permission keys, and unknown
     `exclude_section` names fail closed. Keys: `sandbox on|off`,
     `network <name>`, `read_only on|off`, `volume HOST:PATH[:ro]`,
     `tmpfs PATH`, `port [HOSTIP:]HOSTPORT:PORT`, `exclude_section <section>`,
     `skip_permissions on|off`, and `permission <kind|default> allow|ask|deny`
     (kinds: `read`, `edit`, `delete`, `move`, `search`, `execute`, `think`,
     `fetch`, `other`). A launch names one with `--policy NAME`; the first-run
     wizard writes `default.txt` if absent. Three policies are built in and
     offered as roles on the interface's access screen: `default`,
     `open-network` (`network host`), and `system` (`sandbox off`); a file of
     the same name replaces one. When an agent runs outside a sandbox that its
     policy did not turn off (`--no-sandbox`, or a sandbox that failed to
     start), a named policy's `allow` rules downgrade to `ask`. A policy with
     `sandbox off`, such as `system`, keeps its `allow` rules. Explicit
     `allow-all` or `--dangerously-skip-permissions` also auto-allows (and
     `allow_all` reverts to the launch policy when that controller detaches).
     When `allow` is selected, the broker picks `allow_once` only (never
     `allow_always`); with `ask` and no controller attached, the broker denies
     the request immediately (`decidedBy: "no_controller"`).
   - The default policy's network allows, by default, the hosts each
     supported harness needs (its API, sign-in, and updates) and the
     standard sites of development: source hosting, package registries,
     toolchain downloads, and common documentation. The list is a plain
     text file in Backmux's source, one
     host per line in named sections (`[harness:claude]`, `[dev:npm]`),
     each with the vendor page it came from, compiled into Backmux like
     the help pages. A person extends it with files of the same form in
     `~/.config/backmux/policies/allow.d/`, and a policy can leave out a
     section by name. **(format filled in)**
6. Inside a workflow, an action outside the policy is denied, not asked:
   the denial goes to the agent as the result of its action, into the
   event log, and onto the run's board, where the person can widen the
   policy. A question reaches the person only where a policy says `ask`,
   which suits a person's own interactive session. Such a question
   follows section 9.7, item 8 (the popup), and a question nobody answers
   is a denial. **(denial on no answer: agreed, from agy's review)**
7. Mechanism: Backmux's own, in C, in a layer the shim also links, so a
   process on a remote machine (`--host`) gets the same sandbox. **(decided:
   no bubblewrap)**
   - Linux: user, mount, PID and network namespaces; Landlock rules for
     files where the kernel has Landlock; seccomp. The network allow list
     works through a proxy reached by one socket passed into the network
     namespace.
   - Ubuntu 24.04 and later restrict user namespaces to programs with an
     AppArmor profile (`kernel.apparmor_restrict_unprivileged_userns=1`).
     There, Backmux's installer adds a profile for `backmux` when it runs
     with root rights; without one, `--sandbox` is refused with a message
     that names the profile and the command that installs it.
     **(changed, 2026-12-09)** Landlock and seccomp alone are not offered
     as a weaker sandbox: Landlock rules only add access, so hiding the
     store under the home folder means listing every other path, and
     neither limits `connect()` to a Unix socket by its path, so a
     process could reach the store's bus and console sockets and drive
     other panes. The store, config and vault are hidden by mounts in a
     mount namespace; Landlock and seccomp are added layers.
     **(Ubuntu behavior: from agy's review, not yet checked on an Ubuntu
     24.04 machine)**
   - Inside the sandbox: inherited file descriptors are closed except the
     standard three and the bridge sockets; Backmux's control variables
     are removed from the environment; each harness gets its own sign-in
     folders mounted (from the harness table); a browser sign-in opens
     through the broker. On Linux, `.git`, each `.git/modules/<sub>`, and
     each `<common>/worktrees/<n>` are bind-mounted onto themselves so
     renaming them fails with `EBUSY`. Inside every git dir (including
     submodules and worktrees), existing `.git/config`, `.git/config.worktree`,
     `.git/commondir`, `.git/hooks`, `.git/info`, and linked worktree `.git`
     and `gitdir` files receive private writable copies discarded on exit
     (Backmux creates empty `hooks/` and `info/` folders in the repository if
     absent and leaves them in place). Inside the session, `git commit`, in-place `.git/config` edits, session
     hooks, and `git config --global` (in private HOME) work; `git config --local`
     and `git remote add` fail with `EBUSY` on Linux because renaming over a
     file bind-mount is refused by the kernel. A host write of a protected
     file during a session (`git config`, `git push -u`, `git remote add`,
     `git branch -u`, `git submodule update`, or the same from another
     worktree sharing the common dir) replaces the file by rename, which
     detaches the sandbox's private copy so the agent can then write the real
     file. Absent `.git/commondir`, `.git/config.worktree`, and
     `.git/modules/<sub>/commondir` files are not blocked (since `.git` is
     read-write, an agent can create them and host `git` then reads config
     and hooks from the folder `commondir` names). A submodule's own `.git`
     file in the worktree, new `.git/modules/<new>` folders with a gitlink,
     and nested repositories are also not covered, and a plain `git status`
     in the parent repository runs their config (`core.fsmonitor`).
     **(filled in, 2026-12-09)**
   - macOS: `sandbox-exec` with a profile Backmux writes. Apple marks it
     deprecated. Seatbelt denies writes to `cwd/.git` and its hooks, config,
     config.worktree, commondir, info, modules, and worktrees paths (read-only
     rather than private copies); submodule `.git` files in the worktree and
     nested repositories are not covered (only `cwd/.git` and below are
     denied). For allow-list networks, the host proxy
     binds an unauthenticated loopback TCP port (`127.0.0.1:<port>`) reachable
     only via Seatbelt's `(remote tcp "localhost:<port>")` rule; any local
     host process can also connect to that loopback port and use the allow
     list or consume the 64-connection limit.
8. When a sandbox with the requested options cannot be made, terminal
   launches, explicit `--sandbox` launches, misconfigured policy launches, and
   default-sandboxed ACP brokers are refused with the reason (including the
   `sudo backmux sandbox setup` command when AppArmor blocks user namespaces).
   Pass `--no-sandbox` explicitly to run an agent unsandboxed. A program never
   runs unsandboxed, or less sandboxed than asked, without saying so.
9. Because agents run with their own checks off, a harness does not build
   its own sandbox inside Backmux's (for example Claude Code's), so nested
   namespaces are not needed.
10. Through MCP and ACP: the launch tools take the same options as fields
    (`sandbox`, `volumes`, `network`, `ports`, `read_only`, `policy`), and
    the Backmux interface sets them in `/agent` and in the wizard. A
    client that speaks only MCP gets the policy's answers and no
    questions (section 9.4, item 0).
11. The sandbox prevents accidents and limits what a misled agent can
    reach. It is not a defense against a kernel exploit.

### 9.6 CI

The draft proposes a CI system for Backmux.
**(decided as a goal; the shape below is filled in)**

1. A CI run is a workflow (section 9) started by an event: a commit or a
   push to a branch in a repository that Backmux watches, a schedule, or a
   person or agent asking for it.
2. Each job is a managed process, on this machine, on a remote machine
   through the shim (`--host`), or on a linked machine. Its output is
   logged and recorded, so a failed job can be played back, read with
   `screenshot`, and attached in a pane while it runs.
3. Each job runs in a sandbox (section 9.5) and in its own worktree of the
   commit under test.
4. Results: a run and each job have a state (queued, running, passed,
   failed, cancelled) shown on the bar and in the Record Manager. A job can
   keep artifacts: files, test logs, and recordings.
5. Agents can take part: a failed job can start a generator and verifier
   loop (section 9.1) that proposes a fix in its own worktree, for a person
   to approve.
6. A new push to a branch cancels that branch's run that is still going,
   unless the workflow says otherwise. **(agreed, from agy's review)**
7. A job can name cache folders (for example Cargo's or npm's) that are
   kept between runs outside the worktree, so a sandboxed job does not
   download its dependencies on every commit. **(agreed, from agy's
   review)**
8. Format (proposed in section 12): a JSON or Lua
   workflow file in the repository, run by the same workflow runner as
   section 9, so CI is not a second system. Reading GitHub Actions files
   (`.github/workflows/*.yml`) is a possible later addition: this
   repository has three (`ci.yml`, `release.yml`, `release-bump.yml`), and
   `scripts/ci.sh` already runs the same checks locally.

### 9.7 Several machines

The draft describes collaboration across machines.
**(decided as a goal; the shape below is filled in)**

1. What exists: linked machines (`backmux remote link`) list each other's
   processes, attach each other's terminals, share chat and the chat name,
   and hold messages while a machine cannot be reached
   (`docs/linked-workspaces.md`).
2. Brokers: an ACP broker runs on any linked machine. The Backmux interface
   on any linked machine can attach it as controller or observer, over the
   link between the machines. Control follows the one-controller rule
   (section 4.7) across machines.
3. Workflows and CI place each role or job on a named machine, and a
   layout can show agents from several machines in one zone.
4. Each machine keeps its own records, event logs and vault; a secret never
   leaves its machine. An agent on another machine gets its secrets from
   that machine's vault.
5. When a controller on another machine loses its connection, it keeps
   control for the grace period that linked machines already use for held
   processes (60 seconds, `linked_grace_ms` in
   `src/runtime/linked_held.c`), so a short drop does not take control
   away. **(agreed, from agy's review)**
6. Before a workflow starts roles on several machines, Backmux checks that
   each machine has the secrets its roles name, and stops at once naming
   the missing secret and the machine. **(agreed, from agy's review)**
7. Sign-in on a remote machine reaches the Backmux interface, not only a
   shell. When an agent deployed to another machine through the shim needs
   to sign in, the request appears in the Backmux interface that controls
   it: an `agent` sign-in opens the browser here and relays the callback;
   a `terminal` sign-in opens its terminal in a pane here. An agent, as
   well as a person, can start the sign-in. **(decided; details filled
   in)**
8. The person only needs a Backmux terminal open with the bar showing.
   A sign-in request from any agent installed on any machine, and any
   approval waiting for a person, appears as a popup in that terminal,
   addressed to the person by chat name (for example Rich). The person
   authorizes it from the popup: the browser opens here for a browser
   sign-in, and the result goes back to the remote agent. **(decided)**
   Details **(filled in)**: the popup shows the agent, its machine, and
   what it asks for; when the person has several terminals open, each
   shows it, the first answer counts, and the others show who answered;
   a request that nobody answers is a denial (section 9.5).

## 10. Build order

The order sets what is built first, not what is left out. **(agreed)**
Each step ends with tests and a release build.

1. The ACP broker as a server record, with the event log, the socket,
   replay, controller and observers, and MCP and vault handling moved from
   `backmux acp`. `backmux acp` then connects to a broker.
2. Standard sign-in through `authMethods`, with the browser relay, locally
   and with `--host`.
3. Registry install, replacing the pinned harness list in `harnesses.rs`
   and `deploy.rs`: platform binaries and archives, and `npx` or `uvx`
   packages.
4. The Backmux interface: every session update type parsed, the output and
   input areas, every client feature in section 6, the MCP view, Backmux's
   slash commands, the wizards, and the no-agent setup.
5. `msg` delivery to brokers, the board, MCP tools for orchestration,
   workflows in JSON or a script, and the watchdog.
6. The sandbox and permission policies (section 9.5): `--sandbox` with the
   Docker options, policies, the broker answering permission requests
   from the policy, and agents launched with their checks off. Workflows
   (step 5) run agents unattended only once this step is in.

The wizard and the no-agent setup in step 4 do not need an agent. They
can be built in parallel with steps 1-3. **(filled in)**

## 11. Implementation

These are proposals **(filled in)**.

1. The Backmux interface and the broker are Rust, in `crates/backmux`,
   beside the ACP client they use. Backmux stays one program: a C command
   calls one Rust entry point (for example `bm_interface_run`), as
   `backmux acp` calls `bm_acp_run_broker` today.
2. The interface needs a terminal drawing library. Proposal: `ratatui` with
   `crossterm`. Both must build for every release target, including
   `musl-static`, `mipsel` and `riscv64`; that is checked before the choice
   is final.
3. The ACP code uses threads, as it does today, not an async runtime.
   Revisit only if a measured case needs one.
4. Every file stays at or under 500 lines (AGENTS.md).
5. Tests: the broker against a fake ACP agent that sends every update type;
   replay after a restart; a controller hand-over; a permission request
   with no controller connected; and the interface driven with `send` and
   checked with `screenshot`.

## 12. Proposed defaults

These proposals date from 2026-12-09. Check current behavior before implementing or testing them.

1. An ACP session is a record: the broker is a server record (section 4.1),
   and its event log is kept and purged under the same rules as
   recordings (the Logs and Recordings cells in the Record Manager).
2. A workflow run is a record: the runner is a managed process, and the
   run's board is its log.
3. When several signed-in harnesses are found, the wizard lists them and
   selects the one the person used last under Backmux; with no history, the
   first in the list.
4. Backmux's own slash commands are plain (`/shell`, `/connect`,
   `/secret`). A harness's commands are listed with the harness name
   (`/claude:review`), and the interface sends the harness its own form
   (`/review`). Names never collide, and Backmux's commands stay short. The
   no-agent setting is `backmux config set agent-features off`.
5. The draft calls for a warning when a binary lacks a digest.
   The implementation also prompts for binaries with a digest (section 8).
6. CI files use Backmux's own workflow format (JSON or Lua) first. Reading
   GitHub Actions files comes later.
7. The draft proposes enforcing a policy inside Backmux’s sandbox (section 9.5).
8. The remote sign-in proposal covers browser redirection, callback forwarding and the interface.
   See [Remote machines](remote.md) for the current workflow.

## 13. Implementation and review

The original review assignments are obsolete. This draft grants no agent permission to act or authority to approve changes.
A regression test records expected behavior. Its presence alone does not establish who requested that behavior.

## 14. Not covered

- ACP over HTTP or WebSocket, ACP proxies, MCP over ACP, session forking,
  session cursors, and agent skills. None of these RFDs is Completed; this
  page revisits each one when it is.
- Changes to the pane compositor, other than showing who holds control.
