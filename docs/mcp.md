# Operate Backmux through MCP

Backmux offers a session broker with six tools. A client can call a known action directly or ask for its schema and example. An operator also gets `backmux_view` for a display the user shares.

Call `screenshot` with `{"target":"editor"}` to get the annotated image and full text grid in one response.
Use `{"target":"editor","format":"text"}` for text alone. The standalone command server accepts `{"argv":["editor"]}`.

For scoped Todo tools, direct MCP OAuth and private ChatGPT tunnels, see
[Todo MCP and private access](todo-mcp.md).

## Choose access

The MCP server and broker run as your account with full Backmux control access by default.

| Start command | Access |
| --- | --- |
| `backmux mcp --broker` | Full Backmux MCP broker: discover tasks, launch and stop programs, send input, change panes and layouts, manage policies, control ACP sessions, use registered machines, exchange messages, delegate, and use registered upstream servers. |
| `backmux mcp --session ID` | Same full MCP broker with a specified sender ID. |
| `backmux mcp --control` | Compatibility alias for the full MCP broker. |
| `backmux mcp --expose NAME` | Expose selected upstream servers directly. Separate multiple names with commas. |
| `backmux mcp` | Use individual command tools with `argv`, optional `stdin` and `timeout_ms`. |

When you start `backmux mcp` without arguments, use `backmux msg TARGET "TEXT"` in your shell for messages.
A shared MCP server may lack the calling pane's ID, so this mode omits the `msg` tool.

For adapters that accept stdio servers, Backmux supplies `backmux mcp --session ID --control` through the Agent Client Protocol (ACP).
The session ID identifies the sender when the agent uses Backmux tools.

Cline 3.0.77 accepts the ACP server list but loads its tools from a settings file.
For local Cline sessions, the broker supplies a private copy through `CLINE_MCP_SETTINGS_PATH`.
It adds the session command and direct servers, preserves disabled entries and leaves the original file unchanged.
Edits to the copy last only for that session. Normal broker shutdown removes the copy.
A routed model uses its separate gateway settings.

[Codex ACP 2.13.0](https://github.com/agentclientprotocol/codex-acp/blob/71ac83e8f1cef0ebf2d9d4187c534c8005ac2dd2/src/CodexAcpClient.ts#L1330) skips duplicate server names, including disabled entries.
Backmux gives the Codex connection a separate name such as `backmux_session_0123456789ab`.
For a local Codex launch, Backmux disables named servers from the user's Codex configuration in the child process through `CODEX_CONFIG`.
The saved settings stay unchanged. Project settings, plugins and managed servers can still supply tools.
For [Claude Agent ACP 0.115.1](https://github.com/agentclientprotocol/claude-agent-acp/blob/af40e384d873fcf0d7fc19371138c6e644b79248/src/v1/acp-agent.ts#L10958), Backmux requests [strictMcpConfig](https://code.claude.com/docs/en/agent-sdk/typescript) through `_meta.claudeCode.options`.
Other adapters can combine [ACP session servers](https://agentclientprotocol.com/protocol/session-setup) with their own registrations.
Backmux does not forward local registrations to a remote harness over SSH.

Use `access.self` to check the current connection. The permissions apply to Backmux operations as your account.

## Set agent instructions

The direct server and the MCP broker begin their startup instructions with this preference.

> You are an agent operating within Backmux. Prefer Backmux MCP tools for tasks they support, falling back to your harness's native tools when necessary.

Launch arguments can expose custom instructions. Omit secrets.
Set `system_prompt` on `agent.start` to pass custom instructions.
For example, use `{"harness":"codex","system_prompt":"Review changes."}`.
The command line equivalent is `backmux acp --serve --agent codex --system-prompt "Review changes."`.

When the harness advertises ACP system prompt support, the broker uses append mode to preserve the harness defaults.
If Backmux supplies its MCP server, the preference comes first, followed by a blank line and any custom text.
The broker sends these instructions when it creates, loads, resumes or clears a session.
If the harness lacks support, the broker warns on standard error and omits custom instructions. User messages stay unchanged.

## Start and attach to a broker

`agent.start` returns `data.broker`, `data.execution`, `data.pid`, `data.system_store` and `data.records_exit`.
The receipt confirms publication of the broker process. Harness initialization can still fail.
Pass `data.broker` to `process.observe` as `target` to check the process.
Pass it to `agent.attach` as `broker` to take control and obtain the harness session ID.
Attaching can transfer control from another client.

When `agent.delegate` starts a broker, check the broker and pane results even if message delivery fails.
For a [task handoff](scripting.md#follow-a-delegation), select a project task before delegating.
Use `task.activity` with `handoff` set to the delegation’s `task.event` to follow replies.
The receiving process uses `task.inbox` and `task.respond`. A session label alone cannot identify a recipient.

## Discover and call actions

Send one JSON-RPC message per line over standard input. Start with `initialize`, then send `notifications/initialized`. Use `tools/list` for the tool definitions.

1. Call `backmux_catalog` with `{}` to list available groups, tasks and servers.
2. Call `backmux_catalog` with `{"group":"tui"}` to list screen actions.
3. Call `backmux_describe` with `{"target":"backmux","action":"step"}` for the event schema.
4. Call `backmux_call` with the action and its arguments.

Pass `{"query":"handoff wait_ms"}` to `backmux_catalog` to find `task.activity`.
The search checks every word against available action names, groups, descriptions and input field names.
Add `group` to narrow the results. Native commands require `group: "cli"` and match by name.
Use `script.catalog` for the [operations available to Monty](scripting.md#find-an-operation).

The following example requires `--control` and a running terminal process named `editor`. It sends one key, waits for quiet after new output and requests a PNG.

```json
{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"backmux_call","arguments":{"target":"backmux","action":"step","arguments":{"target":"editor","events":[{"key":"Down"}],"when":{"idle_ms":150,"timeout_ms":2000},"observe":{"format":"png"}}}}}
```

With protocol version `2024-11-05`, read the first text block as JSON. With `2025-06-18`, read `structuredContent`. A requested PNG follows the text as an image block. Keep the coordinate ruler when selecting a pointer position.

Check `status`, `data.delivery` and any `error.phase` before sending more input. A timeout can follow successful delivery. If delivery is uncertain, inspect the screen before repeating input. A wait for process exit reports the program's status in `data.exit_code`.

A local `step` uses the counter from just before input as its starting point.
Check `data.before_seq` for that counter and `data.after_seq` for the broker's screen wait result.
A later capture can have a higher `data.output_seq`.
Use `when.since` with `wait` to require output after a saved counter.
A matching line may already have been visible when the counter changed.
Check `data.execution` before comparing counters across requests.
Recall can start another execution of the same process record.

Live and saved screen searches join wrapped rows.
A capture keeps the visible rows separate.
To look for the last alternate screen, request `"last_alt":true` in the capture options.

For native commands, request `cli.VERB` from `backmux_describe`. Pass each argument separately, for example `{"target":"backmux","args":["logs","editor","--tail","20"]}`. Native help includes interactive and privileged forms. A command may require a terminal or additional access.

For upstream tools, use `{"target":"server/tool","arguments":{}}`. An upstream tool named `screenshot` keeps its server prefix.

### Reuse a result

Each `resultLinks` entry maps reply fields to arguments for a related action. For example, pass the entire `data.execution` from `process.observe` as the `target` of `wait`.
For `data.layouts[].name`, choose one array entry. Skip the link if any required field is missing or null. Copy available `optionalArguments` to preserve the owner. Skip `local` links for remote sources. Use the same machine and store. Check the action's prerequisites before calling it.

| Lifetime | When the value is usable |
| --- | --- |
| `operation` | On the same host until the host closes or evicts the completed operation. |
| `search` | On the same host until the search or host closes. Use the latest cursor after an edit. |
| `execution` | Across connections while the store retains evidence for that execution. |
| `process` | While the process record exists in the same store. A later start can replace its execution. |
| `history` | In the same project while the source remains accessible. An `acp:` session ID can reopen its adapter. |
| `project` | In the same store and verified project history scope. |
| `checkpoint` | Across compatible hosts in the same project, caller scope and store until discarded. |
| `recording` | Across connections while the referenced recording remains available. |
| `session` | While the broker's recorded session segment remains available. |
| `terminal` | Until the selected compositor exits. |
| `registry` | Read the current saved registrations. A running broker retains its startup snapshot until restart. |
| `machine` | A local registry name can be renamed, reassigned or removed. Read the current entry before connecting. |
| `setting` | The name selects the user's current saved default. A later change can replace or clear the value. |
| `layout` | A name selects the current saved layout. Renaming or replacing the layout can change the result. |

For pagination, follow the reply's `next` instructions. Check `done` and `failed` before saving a search.

## Choose a task

| Group | Operations and effects |
| --- | --- |
| `process` | Use `process.create` to retain a launch record or `process.launch` to start a program. Modes are `pty`, `pipe`, `job` and `service`. Use `process.exec` at an idle managed shell prompt. |
| `tui` | Read with `screenshot`, send ordered events with `send`, wait with `wait`, combine them with `step`, or change dimensions with `resize`. |
| `workspace` | Select a handle from `terminal.list`. Inspect `zone.list` and `pane.list`. Move, swap, focus, lock, zoom or detach panes. Use `viewer.open` for interactive output. |
| `layout` | Save one zone, inspect saved members with `layout.show`, load, rename or remove the layout. Loading can start programs. |
| `records` | Inspect records and runs, protect retained data, export files, search logs or read a frame with `recording.screenshot`. |
| `agents` | Start an ACP broker, attach as controller, inspect options, prompt, steer, cancel, review events or changes, and release control. |
| `remote` | Register a machine command, check connectivity, manage links, install a harness or start sign-in. The user completes sign-in. |
| `tasks` | [Select a project task](scripting.md#work-on-a-shared-project-task), link a session or wait for events with `task.activity`. Check `access.self` for the participant. |
| `requests` | [Recover a local request](scripting.md#recover-a-local-request). Generate an ID with `request.id` before `request.submit`. Check the receipt with `request.read`. |
| `script` | Use `script.catalog` for the allowed reads. [Run a Monty script](scripting.md#run-a-monty-script) with `script.run`, then use `script.resume` or `script.discard` for a saved checkpoint. With approved requests, set `pause_after_requests` to save a read after all submissions succeed. |
| `history` | Use `project.current` to identify the project and local history scope. [Search project history](scripting.md#search-project-history) with `history.search`. Use `history.read` for messages or `recording.reconstruct` for occurrences. |
| `messages` | Send a message, delegate a task, read a process’s message history or follow an outside sender’s inbox. |
| `settings` | Read and change settings or register upstream MCP commands. Restart the broker to reload the upstream registry. |
| `access` | Inspect the connection, manage permission policies, or list vault names and masked keys. |
| `operations` | Read updates and results or request cancellation. |
| `cli` | Discover permitted command names from the running CLI. |

A pane has a home such as `2Cz3` for window 2, quad C in zone 3. Detaching a pane leaves the process running. Opening an ended process with `pane.open` can start it again. Use `argv` for a new program. A terminal handle expires when that compositor exits.

For direct local placement, `pane.open`, `shell.open`, `viewer.open` and `interface.open` return the terminal handle and execution reference.
Use `data.process` for the requested process and `data.pane_process` for the process displayed in the pane.
If `data.opened` is true, `data.home` identifies the pane at the time of the reply.
If a new program finishes before placement, the terminal can report `ended: true` and `opened: false`.
Use `wait` with `data.execution` to retrieve the exit status.
When a task is selected, a confirmed new launch records its execution in task activity even if placement fails.
Focusing an existing process leaves task activity unchanged.
If placement fails after launch, check `pane.list` and `process.observe` before starting another program.
Older terminals can return only the process ID.

## Exchange messages and delegate work

Use the `messages` group for typed requests through `backmux_call`.
Use [agent discovery](scripting.md#find-agents-and-harnesses) before delegating.
Call `agent.list` for running peers and `agent.harnesses` for registry entries and installation status.
For a new broker, pass a name from `builtins` or an ID from `local` as `harness`.
Additional local IDs require permission to start a broker. Remote launches accept built-in harnesses only.
Omit `harness` to send work to an existing process.

The compact tools use the same arguments and the sender identity of this session.
Omit `from` and `as`.

| Action | Compact tool | Example arguments |
| --- | --- | --- |
| `message.send` | `backmux_msg` | `{"target":"reviewer","text":"Check the test results."}` |
| `agent.delegate` | `backmux_delegate` | `{"agent":"reviewer","message":"Review the changes.","harness":"agy"}` |

For a shared message, replace `target` with `targets`. Both `message.send`
and `backmux_msg` accept the same fields.

```json
{"targets":["alex","sam"],"cc":["jo"],"channel":"ui","text":"Review the picker."}
```

Each recipient sees both lists. A copy asks Jo to take no action or reply.
Copies can start agent turns. Supply all recipients on each send, even
when reusing a channel name. Use up to 64 distinct addresses and one
address per recipient. The typed action returns `data.deliveries` and
`data.failed`. The compact tool returns `deliveries` and `failed`.
If any delivery fails, check the individual results before retrying.

Omit `harness` to send the task to an existing recipient.
Specifying a harness starts a separate broker and requests an interface pane.
With control access, `host` and `cwd` select the machine and working directory for the launch.

A typed reply reports `data.broker` and `data.pane` when it can identify the new broker.
For direct local placement, `data.pane.pane_process` identifies the interface process.
If `data.pane.opened` is false, use `/resume ID` with that broker ID.
Check delivery before repeating the task.
A failed pane request can still leave a running broker with a queued task.
A background launch reports the broker ID in a `started` event, followed by a `pane` event.

Check `data.delivery` for a typed action or the delivery block from a compact tool.
A compact delegation that starts a broker puts the pane report first.

| Delivery status | Meaning |
| --- | --- |
| `sent` | The destination accepted the message. The recipient may still need to act on it. |
| `inbox` | A named inbox received the message. |
| `unknown` | The recipient did not confirm delivery. Check the error and message history before sending again. |
| `queued` | Check `position` and `reason` when present. A linked machine can hold a message for up to one hour. |

For a local process, use `data.delivery.process` and `data.delivery.id` to read the message.
The receipt also identifies the process store in `data.delivery.store`.
Named inboxes have no process or delivery ID. They reject messages longer than 65,536 bytes.
A background send reports `delivering` when it accepts the request.
Cancellation after that event can still leave a queued or sent message. Read the final result.

Use `message.received` with `target` for a process’s history.
Add the six-digit hexadecimal delivery `id` to read a single message.
For local targets, `data.process` and `data.store` identify the process record.
Each entry in `data.messages` has an `id`, `from`, `timestamp` in Unix seconds, `status`, `preview` and `truncated`.
The sender can be null. A preview contains up to 60 bytes of masked text on one line.
Follow the result link to get `data.message.text`, including line breaks.
The status is `queued` for pending messages and `sending` during forwarding.
A `recorded` entry can include an agent refusal or a delivery failure.
An empty history returns an empty list. A missing delivery ID returns `not_found`.
With `--control`, use `target@machine` or pass a separate `machine` to read the registered owner’s history.
The result includes `machine`. Legacy forwarding retains the command output format.

For a local send from outside a managed process, check `data.delivery.reply_inbox` for the sender’s reply address.
The CLI and the local API identify the sender by the calling harness.
Use `message.received` for a managed process.

Use `inbox.read` to list retained messages and mark them read for every reader of that inbox.
The result includes `inbox`, `count`, `messages` and formatted `stdout`.
Each message has `from`, `timestamp` in Unix seconds and `text`.
If Backmux cannot save the read position, `mark_failed` includes the listing in `data`.
The next monitor may repeat those messages.

Use `message.monitor` to follow unread and incoming replies.
Read the operation with `operation.read`. The `monitoring` event identifies the inbox.
Each reply event includes `inbox`, a structured `message`, `stream` and formatted `text`.
Backmux marks replies read when it accepts them into the operation stream.
After `operation.cancel`, read the remaining events on the same connection.
If the operation reaches its output limit, start another monitor to receive the first unaccepted reply.

## Review reported file moves

Use `agent.changes` to read file changes from a broker session. For a move,
`old_path` identifies the original path and `path` identifies the destination.
When the adapter supplies no text patch, the line counts and requested diff
are null. A move alone gives no evidence of changed lines.

Backmux also recognizes a successful `git mv` or `mv` followed by
`&& cat DEST` or `&& test -f DEST` in the same recorded shell command.
The destination check distinguishes a file from a directory operand.
For a batch, each result must match its input command. Backmux uses recorded
events without running commands from the log or scanning the working tree.
Shell edits without clear path and completion evidence can be missing.

## Check the session MCP connection

Read `data.mcp` in `agent.status` or in `access.self` from a managed agent.
In `agent.list`, check `mcp` on the broker entry in `data.peers`.

- `configured` records whether the broker offered its MCP server during ACP session setup. It is null while setup is pending.
- `connected` indicates whether the broker currently observes a local session MCP server that completed initialization with the harness.
- `message_tool` indicates whether a connected server returned `backmux_msg` in its tool list. The harness decides which tools the model sees.

A server reports its connection only when its explicit `--session` ID matches the managed process that launched it.
The broker removes the observation when the server disconnects.
For a remote harness, both observation fields are null.
If the broker cannot report status, the observation is unavailable.

## Check the local transport

Before starting an Agent Client Protocol (ACP) broker, call `access.self`.
Check `data.console` for the server's local transport probe.
The result applies to a new local console. Existing endpoints and remote machines can use different transports.

| `transport` | `reason` | Effect |
| --- | --- | --- |
| `unix` | `socket_available` | The socket probe succeeded. Check broker permissions and harness requirements separately. |
| `fifo` | `fifo_requested` | The server uses `BACKMUX_CONSOLE_TRANSPORT=fifo`. Start a server without that setting to use a broker. |
| `fifo` | `socket_denied` | The system denied Unix sockets. Use a host that permits them to start a broker. |
| `null` | `probe_failed` | The probe failed for another reason. Check `errno`. |

## Follow work

Use `"background":true` beside `action` for a long command. Prompts and remote sign-in run in the background by default. Log following and message monitoring return operations automatically.

When Backmux starts an operation, the reply includes a `next` call with a 30-second read deadline.
Follow `next` while it is present. It preserves an explicit page limit and read deadline.
To manage the cursor yourself, use these steps.

1. Save the returned `data.id` and `cursor`.
2. Call `operation.read` with that ID, cursor and a wait limit such as `"wait_ms":30000`.
3. Read `data.events` and keep the returned `cursor`. A previous cursor reads from the same position.
4. Keep reading while `data.has_more` is true or `data.state` is `running`.
5. Check `data.result` for the outcome.

One connection can wait on 16 reads at once.
A [cancellation notification](https://modelcontextprotocol.io/specification/2025-06-18/basic/utilities/cancellation) with the matching request ID discards a pending `operation.read` or `recording.search.read`.
A reply can already be in transit.
Use a new request ID to resume reading from the same cursor.
To stop the work, call `operation.cancel` or `recording.search.close` with its handle.
A notification cannot interrupt a synchronous command.

Operations belong to one connection. The broker keeps up to 64 operations, including up to 16 active ones. It discards the oldest completed entry when space is needed. Cancelling a command can leave a managed program running. Check its record before issuing another launch.

## Create a process before starting it

`process.create` saves a command and returns `data.store` and `data.process` after publication.
`data.target` contains the same process ID. The initial state is `created` and `data.execution` is null.
Use `process.start` with that ID to start the program. Use `process.restart` to replace a running execution.
Both local actions return `data.execution`. Pass this reference to `wait` when `data.records_exit` is true.
If the process is running, `process.start` returns `data.already_running=true` and leaves the execution unchanged.
An older running record can lack an execution reference. Check for a null value before waiting.
For background starts and restarts, cancellation after the `launching` event leaves the worker responsible for completing the request.
For a background creation, the `creating` event means the worker can finish even after cancellation.
Read the final operation result before deciding whether to repeat the request.

## Inspect a process

Use a name or Backmux ID as `target`.
With `--control`, select a registered owner with `target@machine` or a separate `machine` argument.
Use one form per request. Keep the returned machine when following a result link.

| Action | Result |
| --- | --- |
| `process.observe` | Current state and links to the other process queries |
| `process.info` | Record fields, including the store scope in `store` and native store ID in `store_id` |
| `process.inspect` | Process configuration in `record` |
| `process.stats` | Resource sample with null values for unavailable measurements |
| `process.ports` | Listening endpoints and whether the scan was partial |
| `process.top` | Live process tree, or `not_running` for an inactive process |

Native queries return the execution reference when available. A process link follows the record across restarts.
An execution link selects the launch observed by that query.

For `process.top`, check the result before using the rows.
Read `data.rows` for live group members and their visible descendants.
A row with `in_group: false` identifies a descendant outside the managed group.
If `data.partial` is true, the scan could not read every process relationship.
Use `data.process` for `process.observe`. When available, pass `data.execution` to `wait` to follow that launch.
The operating system can reuse row PIDs after exit.

## Read or follow process output

Call `logs.read` with a local `target` to read the retained log.
The result includes `process`, `store`, `execution` when available, `stdout`, `stderr` and `cli_status`.
The fields `stdout_bytes` and `stderr_bytes` count UTF-8 bytes after masking.
A name or process ID selects all retained output, which can include earlier executions.
Pass the execution object from `process.observe` or `process.launch` as `target` to read or search only that launch.
A different store returns `store_changed`. A replaced execution returns `run_changed`.
Use `wait` with `data.execution` for the observed launch’s exit status.

Set `follow` to `true` for retained and incoming output.
For local logs, the accepted operation identifies the selected process and execution.
Read `stream` and `text` events with `operation.read`.
The final counts cover published text. The final result omits repeated output by leaving `stdout` and `stderr` empty.
Use `operation.cancel` to stop following. The process continues running.
If the execution changes during a follow, `run_changed` identifies the original execution.
A new follow starts at the beginning of the selected range.

A snapshot allows up to 8 MiB of masked text per stream. Follow events share the operation output limit.
For larger logs, use `logs.search` with the same target, query and exclusions on each page.
Pass the returned `cursor` to continue. Local searches also return it as `data.cursor` for scripts. Each page reads the log as it exists when the request starts.
With `--control`, use `target@machine` or pass a separate `machine` to read or search a registered owner’s log.
The reply includes `machine`. Use the same owner for the next page. An execution from another store cannot be waited on locally.
With structured owner replies, snapshots allow 8 MiB per stream and search pages allow 8 MiB of combined line text after masking.
The owner and caller each apply these limits. JSON escaping does not count toward the text limits.
Pass the owner’s cursor unchanged even when masking changes the displayed length.
Older owners that return text replies have an additional 16 MiB limit on the encoded response.
For a live remote log, set `follow` to `true` with either form of machine selection.
Acceptance identifies the local operation and the machine. The `following` event identifies the process, store and execution when available.
Read the stream on the same connection. Counters include only the text published after masking on both hosts.
If the transport closes early, check the final error. Starting another follow reads the retained log from the beginning.
If the owner accepts a follow without identifying the log, the calling host reports `unsupported`.
Reverse links without a saved command also retain the command path.

## Stop a specific execution

With `--control`, pass the complete `data.execution` object as `target` to `process.end`, `process.stop` or `process.kill`.
A name or ID selects the current process. A saved execution reference selects one launch.
If Backmux reports `run_changed`, the request cannot stop the replacement execution.
Use `wait` with the saved reference to retrieve the earlier exit status when available.

| Action | Default local behavior |
| --- | --- |
| `process.end` | Send SIGHUP to a terminal or SIGTERM to another process. Allow five seconds before escalating. |
| `process.stop` | Send SIGTERM and allow ten seconds before escalating. |
| `process.kill` | Send SIGKILL. If the process has already ended, report `not_running`. |

For a registered owner, pass `machine` with the reference. A qualified name such as `editor@box` selects the current launch on that owner.
The host resolves a remote name before delivery. The owner must supply an execution reference.
After `termination_unknown`, check the execution on that machine before deciding whether to repeat the request.
A reverse link without a saved command retains the command path for qualified names.

The native reply includes `data.process`, `data.store`, `data.execution` and `data.already_inactive`.
The execution can be null for an older record or a process that has never started.
A successful request does not supply the program’s exit code. Use `wait` if the process records exits.
After the background operation reports `terminating`, cancellation can no longer prevent signal delivery.
Read the final operation result before repeating a request.

## Change a retained launch setting

Use `process.set` with `target` and a `setting` such as `working=/srv/project`, `program=sh` or `multi=on`.
Use `process.unset` with the key alone to clear `working`, `args`, `multi`, `source` or `shell`.
Setting `name` renames the process immediately. The other settings leave the running program in place.

The string form `args=one two` splits at spaces and tabs. To preserve individual arguments, pass
`setting` as `args` and supply an array. For example, the following arguments to `process.set` preserve
the space in the title and the empty final argument.

```json
{"target":"editor","setting":"args","args":["--title","Build results",""]}
```

The local result includes `process`, `store`, `setting`, `changed` and `index_write_failed`.
Use `data.process` with `process.observe` after a rename. A background operation reports
`setting` or `unsetting` before the update. Check its final result after requesting cancellation.

## Save or rename a local process

Use `process.save` with `target` to protect a process record from ordinary purge.
Use `process.rename` with `target` and `name` to change its name and preserve its saved state.
The local receipt includes `store`, `process`, `name`, `saved` and `changed`.
Use `data.process` as the next `process.observe` target, including after a rename.

A repeated save can refresh terminal state and retry layout cleanup even when `changed` is false.
If `index_write_failed` is true or `layout_write_failures` is positive, the record update succeeded
and a secondary write failed. After a background operation reports `saving` or `renaming`,
read its final result even if you request cancellation.

Use `record.list` to find process records and retained history. Pass a row's `id` to `record.show`
as `target`. When `has_record` is false, the remaining log or recording can still have its own retention setting.

Use `record.protect` or `record.unprotect` with `target` and `item`. Choose `session` for Keep Running
during `purge all`, `log` for the log or `recording` for the recording. Use `record.unsave` to clear
Launch Recipe. The local receipt includes `process`, `previous`, `keep` and `changed`.
If `layout_write_failures` is positive or null, retry unsave before purge to refresh layout copies.
A `missing_item` error means the selected row lacks the requested component.

In `pane.list`, a disposable agent interface can display the broker name in `name`.
In that case, `view_name` names the interface process identified by `target`.
Use the separate `broker` ID to address the agent broker.

## Manage upstream MCP servers

Use `/mcp` in the interface to see the mode and purpose of each saved server.
Use `/mcp harness` for the agent's own command when it advertises one.
Use the same server names in the interface and at the command line.

1. Register a trusted stdio server with `/mcp add docs --desc "Search the project manuals" -- docs-server`. Replace `docs-server` with its executable.
2. Choose when the agent receives its tools with `/mcp mode docs direct`, `/mcp mode docs brokered` or `/mcp mode docs disabled`.
3. Start a new agent with `/agent`. Existing connections keep their original settings.

| Mode | What the agent receives |
| --- | --- |
| Direct | A separate ACP stdio entry runs `backmux mcp --session ID --control --expose docs`. It returns the server's instructions at initialization and exposes tools such as `docs__search`. |
| Brokered | `backmux_catalog` lists the name and a short purpose. `backmux_describe` with target `docs` starts the server and returns its instructions and tool schemas. A known `docs/search` call also starts it on demand. |
| Disabled | The registration stays saved. Backmux omits it from the agent index and rejects calls, including explicit `--expose` requests. |

The default mode is brokered for new and older registrations. Updating a command preserves the mode.
Backmux resolves vault references inside the MCP process. Only the registered upstream receives the configured values.
These modes manage the tools that Backmux presents. An agent with account access can still read settings or run commands.

Call `mcp.list` to compare saved registrations with the current broker.
The action reads the registry without starting any server.

| Field | Meaning |
| --- | --- |
| `data.servers` | Saved names, modes, command arrays, tags, descriptions and environment variable names. |
| `data.loaded_names` | Names in the broker's startup snapshot. A server can be listed before its first call. |
| `data.restart_required` | The saved entries differ from the startup snapshot, including replacements under an existing name. |
| `data.stdout` | The saved JSON for compatibility. It can include plain environment values. |

Use `mcp.add` with `name`, a `command` array and optional `tags` and `description`.
A replacement clears previous bindings. To include vault references, run `backmux mcp add NAME --secret ENV=SECRET -- COMMAND` instead.
Use `mcp.rm` with `name` to remove a saved registration.
Both actions return `changed` and a link to `mcp.list`.
Restart each affected broker to load changes. Until then, a broker can still start a removed command.

Backmux stores the file at `~/.config/backmux/mcp.json`. An absolute `XDG_CONFIG_HOME` replaces `~/.config`.
If the file contains invalid JSON, inspect it with `backmux mcp ls` and correct it before editing registrations.

## Read or change user defaults

Call `config.get` with `setting`. To change a default, pass a string to `config.set` as `value`.
For example, pass `"110 32"` for `detach-size`. Use `config.unset` to remove the saved value.
Access to `default-policy` requires administrator permissions.

Local replies include `data.setting`, `data.configured`, `data.value`, `data.when_unset` and `data.changed`.
Follow the setting link from a write to read the current value.
An unset read returns error code `unset`, CLI status 1 and `configured=false`.
If Backmux cannot read the file, the code is `read_failed` and `configured` is null.
If a failed save reports `data.renamed_from`, the active chat name already changed.
Correct the write failure and repeat the same request to save the new name.

## Change a saved layout

Call `layout.rename` with `name` and `new_name`. Pass the returned `data.name` to `layout.show` to inspect the renamed layout.
Call `layout.rm` with `name` to delete the saved file. Both operations leave running panes in place.
Use `layout.default` with `name` and a numeric `zone` from 1 to 9 to choose a startup layout.
Assigning a zone replaces its previous default. Use `"off"` as the zone to clear a layout's assignment.

If `data.startup_update_failed` is true, the file change succeeded. Retry with `layout.default` and `data.name`.
After a rename, use `data.previous_startup_zone` as the zone. After removal, use `"off"`.

## Purge the personal store

Call `process.purge` without arguments to remove eligible ended records and unprotected output.
The action keeps running processes, saved records, lost records and brokers with queued messages.
Protect the log or recording separately if you need it after purge.

Check `data.removed` for process records and `data.history_removed` for output files.
After the `purging` event, read the final result even if you request cancellation.
A `purge_failed` error can include successful removals. Inspect `data` before retrying.

## Remove a local process record

Use `process.delete` with a native target or `process.remove` with an exact name, full ID or unique ID prefix.
Both remove retained data, including saved records. Both refuse a running process.
If the state is unknown, `process.remove` refuses removal. Use `process.delete` only if you intend to discard that record.
Neither action accepts a force flag.

The local receipt includes `process`, `store`, `execution`, `saved` and `removed`.
If the selected execution changes before removal, the operation reports `run_changed`.
After the `removing` event, read the final result even if you request cancellation.
Check `layout_count` for successful layout updates. If `layout_write_failures` is positive,
the record is already gone. Check the affected layouts before restoring them.

## Launch from a process record

Use `record.launch` with a `target` to start in the caller's directory unless the recipe pins a working
directory. With `multi=on`, this starts an unsaved copy even when the original is running.
Use `record.relaunch` to start an ended process under its own ID in the directory used by recall.
Both actions accept an optional `source` pane or process for recipes that inherit a home directory.

For local launches, `data.recipe` identifies the selected record and `data.copied` indicates whether
Backmux started a new process. Use `data.process` for observation and `data.execution` for a wait.
Check `records_exit` before relying on an exit code. Background operations report `launching`
at admission and `published` with the execution reference. After a cancellation request, read the
final result before starting another copy.

## Recall a saved command

Use `process.recall` with a stopped process to restore its saved launch mode.
Backmux refuses recall while the process is running.
A detached recall returns the process ID in `data.stdout`.
A foreground recall captures output and reports the command status in `data.cli_status`.
A nonzero foreground exit returns `execution_failed` with the execution reference and captured output.

For a long foreground command, use `background=true` and read the operation events.
The local `published` event includes `execution` and `foreground`.
Cancelling the foreground reader after publication leaves the managed program running.
Use the execution reference with `wait` to recover its exit status when exit tracking is available.

## Resume an exit wait

Save an execution reference to wait for the same launch after reconnecting.
An operation ID expires with the MCP connection.
A process name can change, and `recall` can reuse the process ID.

1. Start a program with `process.launch`. For an existing process, call `process.observe` with a target such as `{"target":"build"}`.
2. Save the entire `data.execution` object when present. A background launch returns it in the operation's final result.
3. On the same machine, pass the object as the `target` of `wait`.
4. Check `status` before reading `data.exit_code`.

The launch receipt identifies the execution at publication.
Use `data.execution` for a later exit wait, even when `data.process` and `data.run_id` match.
Check `data.records_exit` before expecting an exit status.
Set `track_exit` to `true` for a service that needs one.
A plain service can return `exit_unavailable` after it ends.
Check `data.console` and `data.broker_pid` to see whether Backmux allocated a console broker.

Once the operation reports `phase` as `launching`, the launcher completes publication or rolls back.
Check the final result after a cancellation request.
If the result reports `launch_unknown`, inspect `process.list` before repeating the launch.

The following example shows the arguments to `backmux_call`.
Replace the example reference with the saved object.

```json
{"target":"backmux","action":"wait","arguments":{"target":{"store":"0123456789abcdef","process":"123456abcdef","id":"00001111222233334444555566667777"},"when":{"timeout_ms":5000}}}
```

A local background exit wait also returns `data.execution` when Backmux can identify the launch before accepting the wait.
With `--control`, use `process.observe` with `target@machine` or a separate `machine` field.
Save `data.machine` with `data.execution`. On a new connection pass both to `wait` as `machine` and `target`.
A background wait echoes the supplied execution and machine at acceptance. A `waiting` event reports the execution selected by the owner when available. Read the final result on the connection that accepted the operation.
If the selected owner uses another store, the wait returns `store_changed`.
The calling host returns `invalid_output` if a successful reply fails to identify the requested execution.

The host checks the current caller's access again on a new connection.
The reference carries no access rights.
An unstarted or older record can have no execution ID.
Use a process name or ID for a screen condition.

The process record retains the last 32 previous execution results.
Backmux sets `data.historical` when it reads an earlier result or a matching removal receipt.
Removing the record discards its history.
For up to a minute, an automatically removed process can still have a receipt for its final exit.
A missing record, changed store, unavailable status or expired execution returns an error.
Backmux never substitutes a newer execution's result for the requested one.

## Select a machine

Call `remote.list` to read `data.machines` without connecting.
Each local row includes `machine`, the quoted `command`, `color`, `link_enabled`, `link_status` and `cached_probe`.
The link preference can be enabled while its last recorded status is unknown.
A missing status or probe is null. A cached probe reports `system`, `arch`, `protocol` and `installed`.
Use `remote.check` to refresh that probe. A successful result includes `system`, `arch`, `protocol`, `installed`, `transport` and `sign_in`.
A successful SSH check reports `passwordless`. Other commands report `unknown`.
Both `linked` and `link_enabled` describe the saved preference. The check leaves `connected` null.

Use `remote.link` to check compatibility and enable a persistent link.
Read `link_enabled` to see whether the preference is enabled and `link_status` for the worker's reported state.
The result sets `connected` to true for `linked`, false for another observed state and null when no state was observed.
A worker can keep trying after the operation returns. Use `remote.unlink` to disable the link.

Pass `machine` to `remote.color` to read its color. Include `color` to save one.
The color action also accepts an incoming link name without a local command.
Use `remote.add` with a command array to add or replace a connection command.
Use `remote.rename` with `machine` and `new_name` to rename a saved machine or an incoming link.
The result reports the current `machine` and whether the link is `incoming`.
A committed rename sets `changed` and includes `previous_name`.
A request for the current name returns `changed` as false.
Use `records_updated` and `records_failed` to check local process record updates.
If `incomplete` is true, read `stderr` before taking further action. The new name is already saved.
An incoming link with `reconnect_pending` takes the new name on its next connection.

Use `remote.unlink` to disable the link and retain the command.
Use `remote.rm` to remove the entry and discard cached recording copies. Processes on the remote machine continue.


A terminal launched here with `host` retains its record here. A screen target such as `editor@pi` names a record on `pi`. With `--control`, typed screen requests run on the owner through the registered command. For a remote display, pass `machine` to `terminal.list` and use the returned handle on that machine. Use `backmux_catalog` with `machine` to check the peer.

This route requires an installed peer supporting `mcp --control`. A reverse link alone cannot open that connection. The broker does not retry a failed step through another route. Native commands retain their own forwarding rules. A successful `remote.check` reports the machine probe and does not establish MCP readiness.

Use `agent.install` with `machine` and a built-in `harness` to check the pinned adapter on that machine.
Backmux runs the saved command to probe the machine and installs the adapter if needed.
Both installation and default sign-in accept the registry ID or alias of a built-in harness.
The adapter can require a separate CLI for sign-in.
The result includes `machine`, the canonical `harness`, `version`, `system`, `arch` and `acp_path`.
The `state` is `installed` or `already_installed` on success. The latter includes a matching adapter restored after an interrupted update.
A failure before the install stage reports `not_started`. An interruption during installation can leave the state `unknown`.
Check the saved machine before repeating the action. A new call probes the adapter again and may install it.
Set `background` to true to follow the `probing` and `installing` events.

For remote sign-in, use `agent.auth` and follow the operation. Backmux suppresses the login transcript on MCP. A `waiting_user` event means a sign-in approval is pending in Backmux. The opener can report `opener_started`, `opener_failed` or `browser_suppressed`. A `relay_completed` event reports two-way traffic through the callback relay. Read `data.exit_code` for the observed login exit or null when the helper could not establish it.
The helper's own exit is `data.cli_status`. A zero login exit does not verify an account or subscription.
Cancelling a running sign-in requests termination through the shim. The result can include the remote exit even when the operation status is `cancelled`.

## Protect credentials

When available, `credentials.list` returns `names` and a `masked` map keyed by name.
Use the masked string to identify a credential to the user.
For example, a key could appear as `********aB9x2`.
Backmux masks the entire value if it has five or fewer characters or ends in control characters.
The preview appears in the MCP result and may remain in conversation history.

A Backmux agent can use `credentials` on `process.launch` or `agent.start` to map environment variables to vault names, for example `{"TOKEN":"build-key"}`. The selected program receives the value. A remote harness also receives its mapped credentials. Only select programs and machines you trust.

Credential injection requires a running local Backmux agent in the calling
process's ancestry. A session ID alone does not grant access. This applies
to upstream servers with vault references as well.

The MCP broker checks the current vault before returning output.
This includes credentials first saved after the connection opened.
A change to the vault does not change a running program's environment.

If a vault change invalidates an operation's output, the read returns `vault_changed` with the operation ID and state.
The operation can still run or complete.
Check the state before repeating any action.
Use `operation.cancel` to request cancellation of work still running.
Check `data.cancel_requested` and `data.state` separately.
A completed operation can finish before the request reaches it.
When the vault changes, the cancellation reply reports `data.output_error` and omits retained output.
Reopen an affected recording search or restore its bookmark to apply the new mask.

Backmux masks matching values of at least eight bytes.
It masks matching cells before rendering screen images.
Transformed, short or partly visible values can still reveal sensitive information.
Sharing a display with `/view on` exposes visible panes and overlays.
Use `/view off` or Ctrl-Space V to revoke access.
See [credential masking](secrets.md) for the differences between live output and saved data.

## Limits

- Policy actions operate on the local host.
- Operations and ACP controller connections expire when the MCP transport closes. ACP broker records and event logs have their own lifetimes.
- Local log search reads stdout followed by stderr. Each line and the combined text of a page can use up to 8 MiB.
  Keep the same retained output when reusing line IDs or cursors. They count masked UTF-8 bytes, including line endings.
  Supply up to eight exclusions. Removing an exclusion restores matching lines when you search again.
  The command fallback still has the broker's capture limit per stream.
- Recording playback uses the user store. Logical recordings render at 80 columns by 24 rows. Spatial recordings use the recorded screen.
- The direct server limits each captured stream to 1 MiB. The broker limits each command stream and retained operation updates to 8 MiB.
- Use a terminal for interactive SSH enrollment and raw vault entry. The direct server and broker omit `connect` and the `vault` command.
