# Backmux application interface

Use the Rust application interface for new local consumers.
Keep command syntax, MCP framing and interactive drawing in their adapters.
A call through the shared interface can still start a command.
The sections below identify those cases and the evidence needed to replace them.

## Project history and scripting

The [scripting design](scripting.md) defines history operations and the [Monty client](scripting.md#run-a-monty-script).
The local client and MCP broker share the schemas in `api/actions.json` and result links in `api/catalog/links.rs`.
The paths below start under `crates/backmux/src/`.

- `api/actions.json` uses `bmux` and `monty` to opt actions into the local command and script catalogs. Local services and session aliases live in `api/services.rs`. The script host adds `request.submit` only for caller-supplied requests.
- `api/catalog/query.rs` searches the visible schemas. `Config::json_action` excludes PNG attachments and live log subscriptions from single JSON replies.
- `api/caller.rs` derives participation from the managed process, local account or connection. The native adapter checks ancestry and matches the observed execution.
- `api/tasks/` owns task selection, receipts, linked sources and event reads. `events/directory.rs` supplies the directory watcher for task activity and the file changes inbox.
- `api/tasks/receipts.rs` binds the participant and selection before a launch. Native launch methods record their own receipts. The typed dispatcher records the outer action once, including a launch followed by failed pane placement.
- `api/tasks/store/handoffs.rs` matches delegation receipts to the observed process and store. [Responses](scripting.md#follow-a-delegation) use the previous event number to detect a concurrent change.
- `api/requests.rs` reserves IDs and saves selected outcome fields. [Recovery](scripting.md#recover-a-local-request) works across hosts in the same scope.
- `api/script/catalog.rs` narrows the caller's schemas and result links. The parent routes each call through the same Rust handlers used by MCP.
- `api/script/checkpoint.rs` authenticates suspended reads before the [isolated Monty worker](../crates/backmux-app/src/script/mod.rs) restores interpreter state.
- `project.rs` resolves the host directory for `project.current` and the history catalog. It verifies Git worktree links without starting Git.
- `history/bindings.rs` uses the recorded launch scope and remembers local harness associations. The scope is independent of portable project metadata.
- `history/mod.rs` resolves sources in the caller's project. Opening history reads local data by default.
- `api/history.rs` dispatches searches. `api/recording/history.rs` runs the recording player's worker for each indexed run.
- `history/pages.rs` reads logical lines by offset. `recording.reconstruct` resolves historical versions and screen rows.
- `api/agents/peers.rs` uses the same matcher as history. `api/agents/harnesses.rs` reads local adapter availability and checks additional registry IDs for delegation. See [agent discovery](scripting.md#find-agents-and-harnesses).
- `acp/identity.rs` shares cached harness recognition between recording discovery and the live console adapter.
- `ui/project_history.rs` selects sources. `ui/local_actions/history.rs` presents pages and retains the current query.

## Agent and conversation identity

Use the broker process record to identify the managed agent. Use a `RunRef` when the caller needs a specific execution.
Use the `SessionRef` returned by `agent.status` to select historical events or changes.
It includes the broker record, log segment and harness session ID.
A harness can reuse its session ID after a clear.
A controller ID identifies one attached client. Control can move to another client.

The [ACP v2 session protocol](https://agentclientprotocol.com/protocol/v2/session-setup) still identifies a conversation with `sessionId`.
The [MCP-over-ACP draft](https://agentclientprotocol.com/rfds/mcp-over-acp) allows tool requests before the agent returns that ID.
A future adapter must resolve the caller independently and check any supplied session against that caller’s scope.
The [account status response](https://agentclientprotocol.com/protocol/v1/authentication) supplies display information.
Do not use account labels, email addresses or plan names to authorize operations.
An operation handle currently belongs to its host. Reconnecting through a different host requires a durable reference where the action supports one.

## Consolidation record

The [API design](architecture/D-API-design.md),
[gap analysis](architecture/G-Gaps.md)
and [roadmap](architecture/H-Roadmap.md)
describe the research baseline at `a9ad0ec`.
Its inventory counted 107 of 120 MCP actions using a native command on their ordinary local path.
That ratio describes the earlier tree.
The catalog at `5286c44f` lists 124 actions after removing `sandbox.*` and `network.*` actions in v0.6.4–v0.6.6.
A method count alone cannot measure process launches.

| Roadmap stage | Implemented and exercised | Work still open |
| --- | --- | --- |
| 0. Adapter contracts | Shell tests cover native and Docker syntax. MCP tests compare process details, acceptance, cancellation and restored waits across direct and broker connections. | Compare foreground and remote launches, including tool errors, stdout, stderr and stored effects. |
| 1. Caller and identity | The host supplies the process store. A copied observation distinguishes a process record from an execution. A restored wait checks current access. | Check remote reconnects, public rows and old records. Exercise different state directories for the process and provider stores. |
| 2. Discovery | The action catalog supplies schemas, examples and descriptions. Selected actions describe result lifetimes and [related calls](mcp.md#reuse-a-result). Session aliases inherit those links. Accepted operations include the next read request. | Describe additional result variants and permissions. Measure discovery traffic for common tasks. |
| 3. Console transaction | Local step, input, screen waits, capture and resize use the broker directly. The CLI and the service share saved screen matching and rendering. | Move the remaining CLI request encoding into the same service. Check older brokers, public records and reconnects. |
| 4. Launch and wait | Creation returns a record identity. Local launch, start, restart, recall and broker creation return execution references. Exit waits use record and process events. | Verify remote recovery and mixed store selection for brokers. |
| 5. Sessions and inference | The Rust host calls shared session actions without starting a private MCP server. The durable agent broker owns the session. | Compare requested and observed routes across session replacement. Verify installation, authentication and routing with each harness. |
| 6. Completion and recovery | An operation belongs to one host. A saved execution reference can resume a wait in a different host. Recording searches have separate handles and bookmarks. | Check interruptions before publication, between delivery and acknowledgement, and during event replay. Keep separate retention rules for each source. |
| 7. Monty | The installed executable hosts Python calls through a separate Monty worker. The action catalog supplies scoped input schemas, examples and result links. Caller-approved requests support local effects. | The worker has no PNG channel or interactive session controller. |
| 8. Restore | Authenticated checkpoints retain pending reads, including those after all approved requests succeed. Resuming restores no permission to submit. The request journal reserves an ID before delivery and records known outcomes. | A missing receipt after reservation can leave delivery uncertain. Reconnecting to a different machine requires a new access decision. |

[The catalog test](../tests/project_catalog.py) checks the descriptions and result links of the running clients.
On December 17 the unrestricted broker described all 143 registered actions. The local client exposed 59 of those actions including session aliases, plus 20 local services.
An unmanaged caller saw 20 Monty reads including log reads and searches. A managed process can also read its task inbox and received messages.
These counts measure discovery. The sections below identify which operations still use command adapters.

## Process inspection

Local `process.list` reads typed rows from the native list collector. It preserves CLI ordering and public record redaction.
Without a name, the default view shows live processes. Set `all` to include ended records.
A name selects exact matches across states, including the literal name `all`.

`process.inspect` returns one process record in `data.record`.
The local adapter refreshes live terminal state before reading the record and uses the same record renderer and prior-boot reconciliation as `backmux inspect`.
Agent broker lookup shares the local `process.info` reader.
When `BACKMUX_MASK_ENV=1` or environment masking is requested, callers receive masked environment values in both the initial launch and the current configuration.
The adapter selects masking per call.

For existing clients, `data.stdout` contains a JSON array with that record.
Whitespace and field order can differ from the CLI.
The reply also retains `stderr` and `cli_status`.
The native resolver checks eligible stores before returning a missing record. A miss ends the lookup.
Targets outside the native adapter can still use the command adapter.

The registered owner handles `process.info`, `process.inspect`, `process.stats`, `process.ports` and `process.top` for both machine selector forms.
The adapter copies each process and execution identity from the same snapshot as the query.
The `store` field in `process.info` retains its scope label. Its `store_id` identifies the store.
The other native queries use `store` for the ID.
The caller regenerates inspection and statistics JSON from the masked fields before returning compatibility output.
Process links can resolve a newer launch. Use the execution link to wait for the original launch.

## Local process logs

[`Host::read_logs`](../crates/backmux/src/api/logs/read.rs) returns a masked snapshot of retained output.
`logs.read` and `logs.search` share process resolution and the native decoder.
The host checks the selected store and execution against the opened log before accepting a background read.
The snapshot owns the file descriptors and fixes both byte ranges for repeat visits.
`Host::read_execution_logs` uses the same `ProcessTarget` and store resolution as termination. The existing `TerminationTarget` name remains available.
The native log adapter uses `log_start` from the pinned record for execution targets. This applies to each search pass and live follow.
A process target still reads all retained output. A selection cannot reconstruct a replaced execution's log range.
Search cursors refer to masked output within a page request. A new request opens a new snapshot.

For `logs.read` with `follow`, the reader watches the output index, process and record directory.
A legacy plain log without an index uses a file watch on the log.
The CLI and host share the index decoder and process exit checks.
The host borrows a cancellation descriptor and leaves terminal signal handling to the CLI.
It maintains separate credential masks and UTF-8 decoders for stdout and stderr.

An execution reference identifies the launch observed when the log opened.
The process record can retain output from earlier launches.
A follow that detects replacement returns `run_changed` before emitting the new batch.
The operation handle belongs to its host. A new follow reads from the beginning.
Reverse links without a saved command and hosts without native bindings retain the command adapter.

## Registered machine actions

The [peer service](../crates/backmux/src/api/peer.rs) and discovery links share the same rule for the `machine` field.
In the remote group it identifies a registration managed by the local host. Elsewhere it selects the owner that runs the action.
Remote dispatch requires an unrestricted control caller. The host resolves the saved command before accepting a background operation.
The owner resolves the process when the request arrives. The caller retains the operation handle and owns the transport process group.
The application adapter shares the remote startup script with the compatibility command `mcp _peer`.
The host runs the saved command directly and sends MCP requests on standard input.
It masks decoded result fields and counts the bytes of the resulting log text.
Log snapshots and search pages negotiate structured replies over a dedicated stdio connection.
The frame limit allows six encoded bytes per text byte and 64 KiB for metadata when both peers select MCP 2025-06-18.
Older peers retain the standard 16 MiB frame limit.
The caller checks the snapshot identity and counts, then passes both channels through the local log decoder.
A search cursor stays in the owner’s byte coordinates after the caller masks the page.
An explicit remote machine selection requires a saved command.
Qualified log and message reads can use the reverse link when there is no saved command.
The host closes a single-request connection after the reply.

A background wait or log follow keeps one [owner connection](../crates/backmux/src/api/peer/stream.rs) until completion, cancellation or transport loss.
The local host returns its own operation ID. Only the connection to the owner uses the owner's ID and cursor.
Each event read blocks for up to 570 seconds. The transport allows 600 seconds for the reply.
The [stdio client](../crates/backmux/src/mcp/stdio.rs) checks the cancellation descriptor while reading or writing.
The host stops its transport process group when the operation ends. The managed job runs independently.

The owner opens the log and reports its identity before the calling host publishes log text.
Both hosts mask stdout and stderr separately. Each decoder retains partial secret matches between events.
The calling host verifies the owner's final identity and byte counts against the received stream.
It reports the byte counts it published after local masking. A broken connection ends the operation without an automatic retry.

Persist the machine name alongside the execution reference for a restored remote wait.
A name can point to a different owner later. The owner checks the store ID before looking up the execution.
The calling host rejects a successful reply that omits the requested execution or reports a different one.
An accepted wait echoes the supplied reference. The owner confirms its identity in the final result.

## Upstream MCP registrations

Call `Host::upstream_registry` with `UpstreamAction::List`, `Add` or `Remove`.
The action adapter and native CLI use the registry implementation in `api/upstreams/registry.rs`.
The existing Rust import path `mcp::registry` reexports that module.
The CLI can inspect malformed files as raw bytes. Typed operations report `invalid_registry` and leave those files untouched.

A broker passes the registry path and the upstream pool's immutable startup snapshot to the host.
The host compares the saved entries with that snapshot, including commands, arguments, tags and environment bindings.
A standalone host without a snapshot uses the default path and returns null for `loaded_names` and `restart_required`.
The host never starts an upstream to read or edit its registration.

Writers lock the registry directory before loading the file and hold the lock through atomic replacement.
The application admits each mutation before acquiring the lock. Cancellation after admission preserves the final receipt.
The writer skips identical entries. Newly written files have owner-only permissions.
Plain arguments and environment values remain in the saved JSON. Use the CLI to bind vault references.

## Machine registry

Call `Host::machine_registry` with `MachineAction::List`, `Add`, `Color`, `Rename`, `Remove`, `Check`, `Link` or `Unlink`.
Local catalog actions and the CLI share the registry handlers.
The Record Manager uses them to save commands and colors, rename machines and remove entries.
The manager runs link operations and checks separately so the terminal can process input.
The API command and native interface share the machine method list and read descriptions from the action catalog.
The interface uses an operation handle for checks and links. Closing the client requests cancellation of an outstanding handle.
The local parser excludes raw commands, remote agent installation and remote agent authentication.

One settings snapshot supplies the command, color and link preference for each configured machine.
The first command for a duplicate name remains the launch target.
Cached system information and link status come from separate local files and can change independently.
A matching protocol sets `cached_probe.installed`. Use `remote.check` for a fresh probe.

A fresh check runs the configured transport directly. The host can cancel the probe while it reads the reply or waits for the transport to exit.
A link requires a matching protocol. The settings writer rechecks the command, color and link preference under its lock.
A concurrent edit can yield `machine_changed`. After admission, cancellation can shorten the wait for worker status.
The receipt still reports the saved preference. If the worker cannot start, `worker_failed` includes the saved setting.

The remote installer uses the registered transport resolver to copy the saved command once.
The native CLI and `agent.install` share the deployment scripts, version checks and result decoder.
The host owns the transport child and limits captured output. A partial probe cannot authorize installation.
Archive and npm installations share the lock, recovery and publication code. A matching adapter found under the lock returns `already_installed`.
A cancelled deployment can leave the remote state unknown because the transport can exit after the adapter is published.

The sign-in helper remains isolated because it changes signal handlers, manages a terminal and relays OAuth callbacks.
It reports a remote exit separately from connection errors. The API keeps the login transcript out of operation events.
On cancellation the helper forwards SIGTERM. If the login is still active after 1.5 seconds it requests SIGKILL.
The helper waits up to 1.5 more seconds for the exit. The host limits the helper shutdown wait to five seconds.

The settings writer checks capacity under its lock, including replacements at the limit.
A saved machine rename checks the selected command, color, link preference and destination under the same lock.
It replaces the keys in place so other rows keep their default colors.
An incoming rename saves the host name mapping and color settings together.
Process records, cached files and redirects change separately after the settings write.
The receipt reports `incomplete` when a detected failure leaves part of that work unfinished.
Removal clears command, color and link settings in one update.
Link shutdown and cache cleanup follow the write. A successful write does not confirm a remote process exit.
After admission, cancellation leaves the operation result visible.

## User defaults

Call `Host::user_setting(name, action)` with `SettingAction::Get`, `Set(value)` or `Unset`.
The host checks session permissions and masks credentials in the receipt.
The local application, setup wizard, chat name editor and CLI share the native validators and settings writer.
Standalone hosts without the native service retain the command adapter for catalog actions.
The typed method returns `unavailable` without a local service.

A successful read returns the saved value with the same normalization as `backmux config get`.
An absent setting returns a receipt with `configured=false` and no value.
The `when_unset` field describes the default. Runtime flags and the environment can affect the effective value.
The action adapter preserves the CLI failure status for an unset read.
Read errors and invalid saved export controls have separate error codes.

The host admits a mutation before changing an active inbox or writing the file.
After admission, callers receive the outcome even if they request cancellation.
The settings writer locks the resolved parent directory across the read and replacement.
The `changed` field describes the file only. A chat rename can succeed before a write fails.
Check `renamed_from` on failure before retrying.

## Saved layout inspection

`layout.show` reads the invoking user's saved layout without loading it into a terminal.
The local adapter shares file ownership, size and format checks with the private `layout _show` command.
The reader excludes embedded process records.
The API combines a linked pane and its source machine into one entry in `data.panes`.
If the layout is missing, the action returns `not_found` and suggests `layout.list`.

The local `layout.list` adapter returns `data.layouts` and the CLI table from one directory scan.
Each row reports the name, occupied pane count, process count, UTC modification time and optional startup zone.
`format_supported` checks the file header. It does not guarantee that all saved processes can start.
An absent directory returns an empty list. Other directory errors fail the request.
The scan skips unreadable files, symbolic links and files above the layout size limit.
Hosts without the native list adapter still return only the command result.

## Saved layout changes

[`Host::edit_layout`](../crates/backmux/src/api/layout.rs) accepts a name and a `LayoutEdit`.
The [application editor](../crates/backmux-app/src/layout.rs) also handles native CLI and Record Manager changes.
`Rename` refuses an existing destination. `Remove` deletes the saved file and leaves running panes in place.
`Default(Some(zone))` assigns a startup zone from 1 to 9. `Default(None)` clears the assignment even after file removal.
The operation announces its action name before applying the edit. Read the final result after requesting cancellation.

The receipt includes `previous_name`, `name`, `removed`, `changed`, `previous_startup_zone` and `startup_zone`.
Removal retains the deleted name in the receipt. An unchanged name or zone returns `changed=false`.
The file and configuration have separate commit points. If the file changed and the setting failed, `startup_update_failed` is true.
In that case, `startup_zone` is null and the CLI status remains zero. Retry only the setting.
A standalone default write failure returns `write_failed`. Linked requests run on the selected machine.

## Resource samples

`process.stats` returns the Docker-compatible row in `data.stats`.
The local adapter holds one process snapshot across the 250 ms sampling interval.
Cancellation wakes the sampling operation.
The adapter skips the interval for a process already observed as stopped.

`cpu_percent` reports CPU use across the process group.
`rss_bytes` reports the sum of resident memory across its members.
Unavailable measurements are null. Zero CPU use is a valid measurement.
`execution` identifies the selected execution when the record provides a reference.
The command fallback returns null for those three fields because the CLI row contains rounded values and no execution reference.
Both paths retain `stdout`, `stderr` and `cli_status` on success.

## Live process tree

`Host::process_tree` returns the local store, process reference, optional execution reference and a table sorted by PID.
The host reads operating-system process relationships directly.
The native CLI and local `process.top` use the same selection and run `/bin/ps` for compatibility output.
The process table can change between selection and display.

Each row reports `pid`, parent `ppid`, process group `pgid`, session `sid`, short name and `in_group`.
The session is null when unavailable.
Group members must match both the recorded group and session.
The table also includes visible descendants that started another group or session.
A local relay shows the processes on the relay host.
The `partial` flag indicates that the scan detected an access or session lookup failure.
An inactive process returns `not_running`. An uncertain state or missing group during selection returns `table_unavailable`.
A known PID namespace mismatch returns `foreign_namespace`.

## Process ports

`process.ports` returns `data.ports` as an array of listening endpoints.
Each entry uses the CLI format, such as `127.0.0.1:8080/tcp`.
An ended process returns an empty array.
The direct adapter reports `unavailable` for a running process on a host without Linux socket reporting.
It also rejects remote processes and known PID namespace mismatches because local process groups can identify unrelated programs.

If the Linux collector reports missing access or unreadable socket tables, the adapter marks surviving results with `partial: true`.
If the collector found no endpoints under those conditions, the action returns an error.
The command fallback reports `partial: null` because the CLI does not report coverage.
Both paths retain `stdout`, `stderr` and `cli_status` on success.

## Call and ownership boundaries

A pending blocking operation read can outlive its host.
If the host closes during the read, the final snapshot includes `data.host_closed` and omits `next`.
The worker may still be finishing. The caller cannot resume that operation ID on a new host.

- [Application](../crates/backmux/src/api/application.rs) exposes the local API methods and access to a host.
- [Host](../crates/backmux/src/api/mod.rs) owns action state. The [dispatcher](../crates/backmux/src/api/dispatch.rs) routes requests and subscriptions.
- The [process service](../crates/backmux/src/api/process.rs) copies the observation before the [native adapter](../crates/backmux-app/src/process.rs) releases its handle.
- The [application header](../include/backmux/app.h) specifies borrowing and destruction for the C interfaces.
- The [MCP guide](mcp.md) describes the wire format, access modes and connection limits.

The [launch service](../crates/backmux/src/api/launch.rs) accepts owned plans through `Host::create` and `Host::launch`.
`Host::create` returns a store and process ID after the native creator commits the record and any required public index.
Creation runs in the isolated worker because directory selection and invocation setup affect the process.
The CLI prints the ID. The worker copies it directly from the committed record through the publication callback.
`process.launch` uses that service directly.
A [worker](../crates/backmux-app/src/launch.rs) receives the plan on a pipe.
It isolates descriptor setup, signal handling, privilege changes and native launch failures from the host.
The [adapter](../src/cli/launch_adapter.c) borrows the options and calls the same native start function as both CLI grammars.
The [launcher](../src/runtime/start.c) supplies the receipt after publication.
For detached launches, the callback runs before the launcher releases the exit writer.
For foreground recall, the launcher releases the exit writer first so cancelling the reader cannot interrupt that step.
The host reads the receipt directly from the worker.

[`Host::start` and `Host::restart`](../crates/backmux/src/api/launch/retained.rs) resolve a local name, prefix or ID before dispatch.
The worker checks the store identity before passing the full process ID to the native lifecycle handler.
A start on a running process returns the current execution with `already_running=true`.
A restart returns the replacement execution. A subsequent wait can use either saved reference when exit tracking is available.
The MCP actions retain the command output fields. Targets containing `@` still use the command adapter.

`Host::recall` uses the same local resolution and restores the saved launch mode.
The [worker](../crates/backmux/src/api/launch/worker.rs) reads a bounded receipt before capturing program output.
The host verifies the store and process IDs before publishing the execution reference.
A foreground `RecallResult` includes the command status even when the program fails.
After the worker exits, a broker, waiter or restart supervisor can continue running.
A service without exit tracking can have no resident helper.
The direct MCP server can also resolve the root-managed store when running as root.
Embedded hosts default to their selected personal store.

### Execution-specific termination

[`Host::terminate`](../crates/backmux/src/api/launch/termination.rs) accepts a `Termination` action and a `TerminationTarget`.
A process name or ID selects the current execution. An `ExecutionRef` requires the same store, process and launch.
The host checks access and resolves the record. The isolated worker verifies the store and calls the native lifecycle handler directly.
The worker captures native diagnostics separately from its structured result. A missing acknowledgement returns `termination_unknown`.
MCP keeps `stdout`, `stderr` and `cli_status` for compatibility.

A registered owner resolves a name and receives the resulting execution reference on the same connection.
A caller with a saved reference can submit it directly. A late cancellation leaves the connection open for the receipt.
A missing or mismatched success receipt produces `termination_unknown`. The host never resends the shutdown automatically.
A saved reference survives missing records, store changes and connection failures.

The signal helper compares the execution ID with the record used for delivery.
The native batch operation keeps that ID through escalation. Broker requests confirm the console after connecting.
Records without execution IDs cannot supply a durable reference.
Disposable local viewers retain a cleanup handle until placement. Linked viewers retain it until the connection closes.
An unsuccessful placement or a closed link requests termination of the corresponding view execution.
A view started by the compatibility CLI still uses its process ID for cleanup.

### Process names and retention

[`Host::edit_process`](../crates/backmux/src/api/record_edit.rs) accepts `RecordEdit::Save`, `RecordEdit::Rename(name)` or `RecordEdit::Setting(change)` with a local process target.
These edits follow the persistent process across restarts. The receipt links to `process.observe` by process ID.
The [native handler](../src/runtime/record_edit.c) reads the record and its arguments under the store lock.
It returns the saved flag and name from that update. `changed` refers to the requested field.
The public index and saved layout copies have separate write outcomes.

Local pane prompts and layout saves use the same host service for personal records.
Linked panes, system stores, replaced executables and inputs outside UTF-8 retain the command path.
The action dispatcher also retains a command path for linked targets and hosts without a local adapter.
Record edits and removal share [typed failures](../crates/backmux/src/api/record_failure.rs).
The native adapter translates operation-specific integer statuses before returning to the host.

### Retained launch settings

Use `LaunchSetting::Set { key, value }` for a scalar setting, `LaunchSetting::Unset(key)` to clear it
or `LaunchSetting::Arguments(words)` to preserve argument boundaries. A setting receipt identifies the key
and process. It omits the submitted argument values. Changes to explicit command or working directory
overrides count toward `changed` even if the visible text stays the same.

The [application adapter](../crates/backmux-app/src/process/edit.rs) borrows the key, value and argument
array for one synchronous call. The [native handler](../src/runtime/settings.c) shares validation and
the locked record update with the CLI. Setting `name` uses the rename service. The local adapter admits
the operation after target selection. A later cancellation request leaves the final receipt available.

### Launch from the Record Manager

[`Host::launch_record`](../crates/backmux/src/api/launch/record.rs) takes a `RecordAction`, target,
optional source for home directory inheritance and optional caller directory for `Launch`.
The [selector](../src/runtime/manager.c) resolves the recipe and source in the same store before admission.
The worker verifies the store and calls the native Record Manager handler. Both the retained and copy paths
publish through the same callback as ordinary launches. The host checks the execution against the published
store and process. For `Relaunch`, the process must also match the recipe ID.

The receipt separates `recipe` from `process`. A copy starts unsaved with a new ID and keeps the configured
shell and remote machine. The original process keeps its own execution history. The grid, layout copies
and retained pane relaunches use the published process ID for local panes. The command adapter remains
available before submission for executable replacement, byte paths and system stores.

### Record Manager inventory and retention

[`Host::list_records` and `Host::show_record`](../crates/backmux/src/api/retention.rs) use the Record Manager inventory.
A row with `has_record=false` can still identify a log or recording. Use its ID with `record.show`.
`Host::change_retention` takes a `RetentionChange` and target. The local grid supplies full IDs
so tagged changes can skip repeated inventory scans. The CLI and application adapter share the
[locked update](../src/runtime/manager.c). Saving and unsaving update layout copies under the store lock.
The receipt reports the previous setting and any secondary write failures.

### Personal store cleanup

[`Host::purge_processes`](../crates/backmux/src/api/purge.rs) and local `process.purge` run the [native purge](../src/runtime/purge.c) without starting another Backmux process.
The host checks access and selects the personal store. The CLI also supports the system store, lost processes and `purge all`.
The operation admits the sweep before reconciliation. After admission, cancellation leaves the final receipt available.
The sweep checks the current execution, saved state and pending messages under the store lock before removing an eligible record.

`removed` counts eligible records. `corrupt_removed` counts invalid records removed after a second read.
`kept_live` includes records claimed for launch. `kept_changed` counts replacements and recovered records.
`kept_saved`, `kept_stale` and `kept_queued` count saved records, lost processes and brokers with pending messages.
`kept_other` includes created records and processes with unknown state. Each retained record contributes to one category.
`orphaned` counts files removed by the orphan sweep. `history_removed` counts unprotected output files collected separately.

A `purge_failed` reply retains the receipt in `data`.
`failed` counts record failures and `failed_errno` gives the last operating-system error for those failures.
`artifact_failures` counts orphan cleanup errors. `scan_failed` means the record scan stopped before history collection.
`history_failed` reports an error from the history collector. Temporary file cleanup remains best effort.

### Named process removal

[`Host::remove_process`](../crates/backmux/src/api/removal.rs) takes a `Removal` action and a local name or ID.
`Delete` uses native resolution. `Remove` uses Docker name and ID matching.
The host checks the caller's access. The application adapter selects the record and asks the operation to admit removal.
The [native handler](../src/runtime/remove.c) shares the CLI's store lock and execution check.
Only the Docker CLI offers forced removal. Local MCP calls use this service directly.
Linked targets retain the command adapter.

A successful receipt identifies the selected record and its execution, when available.
Treat these IDs as evidence of what was removed. The record can no longer supply a wait result.
`saved` describes the record at selection. A successful unlink commits removal.
Layout updates run afterward. `layout_count` counts successful rewrites and `layout_write_failures` counts failed writes.
These counts cover readable matching layouts. They do not account for unreadable files.

### Broker launch and attachment

[`Host::start_broker`](../crates/backmux/src/api/launch/broker.rs) accepts a `BrokerPlan` and returns a `BrokerReceipt`.
The receipt identifies the broker process and its execution. Attach separately to obtain the harness session ID.
The native interface, routed connections, MCP and delegation share the isolated worker.
The host supplies the operator role, administrative settings or inherited delegation policy independently of public launch arguments.
Only a rejected process alias triggers an interface retry without that alias.

The [native adapter](../src/cli/launch_adapter.c) and `backmux acp --serve` share policy checks and launch the server record directly.
The saved command runs `acp _serve` so the broker can outlive the caller.
The interface still uses commands for cleanup after a cancelled startup.
Delegation requests a local pane for the published broker through the shared placement service.
The result retains the published broker and execution if delivery fails.

`Application::dispatch` accepts a background request for `connections.create`.
Use the same application's operation handle to follow completion.
The API command keeps its foreground result format.
Saved connection reports include `broker` and the legacy `session` alias for the same process ID.

### Message delivery

[`Host::send_message`](../crates/backmux/src/api/collaboration/delivery.rs) returns a typed receipt for local recipients.
The host supplies the sender claim. Native routines verify it against the running process and resolve inbox names.
A first send from outside a managed process can create a reply inbox.

The CLI and API use the same ACP client, console request encoder and inbox writer.
The API checks the console execution before submitting a message.
Linked delivery still uses the command adapter.

The `delivering` event marks admission. Cancellation before admission prevents submission.
An admitted durable write can finish after cancellation. Keep the final receipt even when the caller requested cancellation.
The queue and inbox writers use blocking file locks. A stalled lock holder can delay completion.

### Outside sender replies

[`Host::read_inbox`](../crates/backmux/src/api/collaboration/inbox.rs) lists retained replies for the calling harness.
A local send receipt identifies the outside sender’s `reply_inbox` when available.
The CLI and the native host resolve the sender in the calling process.
Hosts without the native adapter still use the command path.

The CLI and API share the read position. A listing marks all returned messages read.
`message.monitor` starts at the first unread reply and returns a host operation.
The native reader borrows the cancellation descriptor and passes each complete message to the host.
The host masks each message before publishing it. A rejected event leaves that message unread.
Acceptance into the operation stream advances the read position even if the client disconnects before reading the event.
A failed position update can cause duplicate delivery. The inbox provides no durable per-client acknowledgement.

### Received messages

[`Host::received_messages`](../crates/backmux/src/api/collaboration/received.rs) accepts a local process target and an optional delivery ID.
The host resolves the process and checks read access against its canonical ID.
The native adapter verifies the store and process ID before reading.
Messages belong to the process record and can span several executions.

The CLI and API share a reader for the message log and the published ACP queue.
The API copies each masked preview or full message during the native callback.
MCP also returns the CLI rendering for existing clients.
The [message fields](mcp.md) distinguish queue state from a history entry.
The log and queue are separate reads. A message can move between them during a query.
Registered machine reads use the owner’s message history through `Host::call`. Reverse links retain the command path.

### Terminal transactions

The [terminal service](../crates/backmux/src/api/terminal.rs) accepts typed input, conditions and capture options.
`Host::step` returns delivery evidence independently of the wait and capture results.
The [native endpoint](../crates/backmux-app/src/process/terminal.rs) checks the stored execution and broker after connecting.
The endpoint sends no input on a mismatch.
A send can reach the broker even if the client loses the acknowledgement.

The local action path requires an application process source and an absolute store directory.
Requests for system records, unresolved local records and hosts without that source can use the command adapter.
The command adapter can find public records in the system store.
A registered machine can handle a forwarded request.
The direct route never retries a submitted transaction through a command.

### Pane placement

[`Host::open_pane`](../crates/backmux/src/api/pane.rs) accepts a terminal handle and a `PanePlan`.
Omit the handle to use the current terminal selection.
The service checks the terminal before launching a program through the isolated worker.
The compositor checks the terminal handle and stored execution ID before opening the pane.
The placement identifies the requested process and the process displayed in the pane.
A broker and its interface have separate process IDs.

The host returns `unsupported` for plans that require the command adapter.
MCP retains that adapter for older terminals, linked targets, system records and sessions without direct manager access.
When an existing terminal needs a launch, the host passes the published execution to the compositor.
A running terminal with multi enabled opens a copy. A running agent broker opens its interface.
The [native pane adapter](../crates/backmux-app/src/pane_launch.rs) uses `Host::launch` to start shells, interfaces and disposable viewers.
The compositor receives the published process ID. The linked console uses the same adapter for broker views.
A disposable viewer can request a generated name after a name conflict.
The compositor uses the installed CLI after executable replacement, for explicit system selection and for arguments outside UTF-8.
These decisions precede submission to the worker.
If placement fails after launch, check the execution in the error reply before retrying.
A cancelled request can leave a running process.

The [workspace client](../crates/backmux/src/api/workspace.rs) uses the compositor request handler directly for local views and changes.
The compositor still owns each pane.
The selected terminal checks the complete handle before applying a request.
The client can withdraw a request before the compositor claims it.
A claimed request may take effect even if the caller cancels.
On a shared map, the compositor waits for the primary to confirm the zone assignment.
An unavailable application adapter or a busy request slot can still use the isolated command.
The trace covered an initial inventory and two swaps, each followed by another inventory.

A process name can be reassigned. A process ID can survive recall.
The execution reference contains a store ID, the process ID and a distinct execution ID.
The store ID selects no path and grants no permissions.
The caller must supply the original store context and pass the current access checks.
A removal receipt can expire even if a client still has the reference.

## Interpreter and remote clients

The embedded Monty worker serializes a suspended read. The parent authenticates the saved state, checks the current caller and resolves the reference again.
A checkpoint cannot restore a live descriptor or a connection-local operation. See [script recovery](scripting.md#run-a-monty-script).

A future remote controller needs an authenticated machine binding in addition to the local reference.
A browser or view-only session needs a separate access decision for each operation and event stream.
A client that cannot confirm input delivery must inspect the terminal before deciding whether to repeat it.
The local scripting host does not start a web server.

## Removed features

Backmux removed its built-in agent sandbox and local project staging (`sandbox.*`, `network.*`, `api::stage::Stage`, `--stage`, and `backmux sandbox review|apply|discard`) in v0.6.4–v0.6.6. Permission policies govern ACP tool-call approval (`allow`, `ask`, `deny`) without providing filesystem or network isolation.
