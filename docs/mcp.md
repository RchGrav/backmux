# Operate Backmux through MCP

Backmux offers a session broker with five tools. A client can call a known action directly or ask for its schema and example. An operator also gets `backmux_view` for a display the user shares.

## Choose access

**Only give trusted clients the direct server or `--control`.** Both can execute programs as your account. A program can exercise your operating system permissions, including access to files and credentials.

| Start command | Access |
| --- | --- |
| `backmux mcp --broker` | Discover tasks, inspect processes, wait, resize, exchange messages, delegate and use registered upstream servers. |
| `backmux mcp --session ID` | Use the broker with a specified sender ID. |
| `backmux mcp --control` | Also launch and stop programs, send input, change panes and layouts, control ACP sessions and use registered machines. |
| `backmux mcp --control --policy system` | Also administer policies, sandbox settings and networks with the built-in system policy. |
| `backmux mcp --expose NAME` | Expose selected upstream servers directly. Separate multiple names with commas. |
| `backmux mcp` | Use individual command tools with `argv`, optional `stdin` and `timeout_ms`. |

The host bridge for a sandboxed harness retains its existing record, inbox, file and machine restrictions. It does not receive `--control`. The operator role alone grants neither program control nor administration.

A local, unsandboxed ACP broker launched under the built-in system policy offers its harness the administrative MCP command. The injected server checks the live broker policy again for administration. Temporary `allow_all` answers do not qualify. A user policy file named `system.txt` overrides the built-in policy and disables administration.

Use `access.self` to check the current connection. The permissions apply to Backmux operations. Use operating system isolation to constrain programs launched by a client.

## Set agent instructions

The direct server and the MCP broker begin their startup instructions with this preference.

> You are an agent operating within Backmux. Prefer Backmux MCP tools for tasks they support, falling back to your harness's native tools when necessary.

Launch arguments can expose custom instructions. Omit secrets.
Set `system_prompt` on `agent.start` or in the agent launch arguments for `sandbox.launch`.
For example, use `{"harness":"codex","system_prompt":"Review changes."}`.
The command line equivalent is `backmux acp --serve --agent codex --system-prompt "Review changes."`.

When the harness advertises ACP system prompt support, the broker uses append mode to preserve the harness defaults.
If Backmux supplies its MCP server, the preference comes first, followed by a blank line and any custom text.
The broker sends these instructions when it creates, loads, resumes or clears a session.
If the harness lacks support, the broker warns on standard error and omits custom instructions. User messages stay unchanged.

## Discover and call actions

Send one JSON-RPC message per line over standard input. Start with `initialize`, then send `notifications/initialized`. Use `tools/list` for the tool definitions.

1. Call `backmux_catalog` with `{}` to list available groups, tasks and servers.
2. Call `backmux_catalog` with `{"group":"tui"}` to list screen actions.
3. Call `backmux_describe` with `{"target":"backmux","action":"step"}` for the event schema.
4. Call `backmux_call` with the action and its arguments.

The following example requires `--control` and a running terminal process named `editor`. It sends one key, waits for quiet after new output and requests a PNG.

```json
{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"backmux_call","arguments":{"target":"backmux","action":"step","arguments":{"target":"editor","events":[{"key":"Down"}],"when":{"idle_ms":150,"timeout_ms":2000},"observe":{"format":"png"}}}}}
```

With protocol version `2024-11-05`, read the first text block as JSON. With `2025-06-18`, read `structuredContent`. A requested PNG follows the text as an image block. Keep the coordinate ruler when selecting a pointer position.

Check `status`, `data.delivery` and any `error.phase` before sending more input. A timeout can follow successful delivery. If delivery is uncertain, inspect the screen before repeating input. A wait for process exit reports the program's status in `data.exit_code`.

For native commands, request `cli.VERB` from `backmux_describe`. Pass each argument separately, for example `{"target":"backmux","args":["logs","editor","--tail","20"]}`. Native help includes interactive and privileged forms. A command may require a terminal or additional access.

For upstream tools, use `{"target":"server/tool","arguments":{}}`. An upstream tool named `peek` keeps its server prefix.

## Choose a task

| Group | Operations and effects |
| --- | --- |
| `process` | Use `process.create` to retain a launch record or `process.launch` to start a program. Modes are `pty`, `pipe`, `job` and `service`. Use `process.exec` at an idle managed shell prompt. |
| `tui` | Read with `peek`, send ordered events with `send`, wait with `wait`, combine them with `step`, or change dimensions with `resize`. |
| `workspace` | Select a handle from `terminal.list`. Inspect `zone.list` and `pane.list`. Move, swap, focus, lock, zoom or detach panes. Use `viewer.open` for interactive output. |
| `layout` | Save one zone, inspect saved members with `layout.show`, load, rename or remove the layout. Loading can start programs. |
| `records` | Inspect records and runs, protect retained data, export files, search logs or read a frame with `recording.peek`. |
| `agents` | Start an ACP broker, attach as controller, inspect options, prompt, steer, cancel, review events or changes, and release control. |
| `remote` | Register a machine command, check connectivity, manage links, install a harness or start sign-in. The user completes sign-in. |
| `messages` | Read the inbox or received messages and monitor delivery. Send a message as this session with `backmux_msg`. |
| `settings` | Read and change settings or register upstream MCP commands. Restart the broker to reload the upstream registry. |
| `access` | Inspect the connection or list vault names and masked keys. |
| `sandbox` | Manage policy overrides and networks. Use `policy.apply` as the ACP controller to change live permission answers. Filesystem changes require a new launch. |
| `operations` | Read updates and results or request cancellation. |
| `cli` | Discover permitted command names from the running CLI. |

A pane has a home such as `2Cz3` for window 2, quad C in zone 3. Detaching a pane leaves the process running. Opening an ended process with `pane.open` can start it again. Use `argv` for a new program. A terminal handle expires when that compositor exits.

With `backmux_delegate`, supply an agent and a message. Adding a harness starts a broker and requests an interface pane. If the pane fails, use `/resume ID` with the returned broker ID. Check delivery before assigning the same task again.

## Follow work

Use `"background":true` beside `action` for a long command. Prompts and remote sign-in run in the background by default. Log following and message monitoring return operations automatically.

1. Save the returned `data.id`.
2. Call `operation.read` with that ID, cursor `"1"` and a wait limit such as `"wait_ms":30000`.
3. Read `data.events` and keep the returned `cursor`. Reusing a cursor replays that page.
4. Check `data.result` when work finishes. Use `operation.cancel` to stop waiting on a command or cancel a prompt.

Operations belong to one connection. The broker keeps up to 64 operations, including up to 16 active ones. It discards the oldest completed entry when space is needed. Cancelling a command can leave a managed program running. Check its record before issuing another launch.

## Select a machine

A terminal launched here with `host` retains its record here. A screen target such as `editor@pi` names a record on `pi`. With `--control`, typed screen requests run on the owner through the registered command. For a remote display, pass `machine` to `terminal.list` and use the returned handle on that machine. Use `backmux_catalog` with `machine` to check the peer.

This route requires an installed peer supporting `mcp --control`. A reverse link alone cannot open that connection. The broker does not retry a failed step through another route. Native commands retain their own forwarding rules. A successful `remote.check` reports the machine probe and does not establish MCP readiness.

For remote sign-in, use `agent.auth` and follow the operation. Backmux suppresses the login transcript on MCP. A `waiting_user` event means a sign-in approval is pending in Backmux. The opener can report `opener_started`, `opener_failed` or `browser_suppressed`. A `relay_completed` event reports two-way traffic through the callback relay. Check the final result for the login command's exit status.

## Protect credentials

When available, `credentials.list` returns `names` and a `masked` map keyed by name.
Use the masked string to identify a credential to the user.
For example, a key could appear as `********aB9x2`.
Backmux masks the entire value if it has five or fewer characters or ends in control characters.
The preview appears in the MCP result and may remain in conversation history.

Use `credentials` on `process.launch` or `agent.start` to map environment variables to vault names, for example `{"TOKEN":"build-key"}`. The selected program receives the value. A remote harness also receives its mapped credentials. Only select programs and machines you trust.

The broker loads its text masker when the connection opens. Restart it after changing the vault. The masker matches stored values of at least eight bytes. Process snapshots use cell masking before rendering. Transformed values, short secrets and arbitrary output can still reveal sensitive data. Sharing a display with `/view on` exposes visible panes and overlays. Use `/view off` or Ctrl-Space V to revoke access.

## Limits

- Administrative actions use the local host. Remote administration requires a separately authorized broker there.
- `sandbox.inspect` reports recorded settings and leaves unverified isolation unknown. A successful launch alone cannot verify operating system isolation.
- Operations and ACP controller connections expire when the MCP transport closes. ACP broker records and event logs have their own lifetimes.
- Log search uses up to 8 MiB per captured stream. It reads stdout followed by stderr. Use returned line IDs only with the same retained output. Supply up to eight exclusions.
- Recording playback uses the user store. Logical recordings render at 80 columns by 24 rows. Spatial recordings use the recorded screen.
- The direct server limits each captured stream to 1 MiB. The broker limits each command stream and retained operation updates to 8 MiB.
- Use a terminal for interactive SSH enrollment and raw vault entry. The direct server and broker omit `connect` and raw `secret` tools.
