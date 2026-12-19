# Backmux development handoff, December 14, 2026

The current priority on `dev` is full alignment of the internal application programming interface (API). Defer broad interface and sandbox testing. Use focused checks for changed paths, unresolved defects and unknown behavior. Monty now supports reads and selected caller-approved local requests. Web services and remote orchestration remain future consumers.

Rich plans to complete the v6 recording format and export tools separately. Leave libth, playback, recording and export adapters to that branch until integration. Earlier playback tests covered particular fixtures. They do not establish v6 format or exporter completeness.

## Local API command, December 19, 2026

Run `backmux api` to list local operations. Use `/api` in the interface.
Service names now use `help`, `providers.list` and `sessions.events` without the old prefix.
The local service catalog in `api/services.rs` separates trusted calls from ordinary actions.
See [the local API guide](../docs/bmux.md#local-api) for the command syntax.
## Project issues, December 19, 2026

`backmux issue`, `/issue` and the four `issue.*` actions share the project task database.
See [Project issues](../docs/issues.md). Run `tests/test_project_history.sh` for shared worktree and review checks.
Run `tests/test_operator_context.sh` for first-turn instructions and `test_mcp_actions` for system prompts on session creation and reset.

## Screen capture, December 19, 2026

Use `screenshot` for a live screen and `recording.screenshot` for a recorded frame.
The CLI, interface, MCP tools and tests use the new names.
The private console protocol still sends `peek` so existing process brokers can answer.
Restart the terminal compositor to include its pointer position in whole-terminal captures.
See [the MCP guide](../docs/mcp.md) and [the capture tests](../tests/mcp_screenshot.py).

## Provider selection update, 18 December 2026

The local agent inspector reads installed provider settings. The provider list accepts `details` and `refresh`.
See [provider sources](../docs/provider-sources.md) for the separate ACP, proxy and vault checks.

## Resume here

Read the [implementation log](../docs/backmux_implementation_and_verification_20261214.md) and [API consolidation record](../docs/internal-api.md) before selecting work. Check changes since the last recorded checkpoint. Preserve completed observations across sessions.

At `5fa4b5a0`, direct local paths already covered process launch receipts, execution-bound waits, terminal transactions, process queries, saved layout reads and workspace transactions. Recording search already supported incremental refinement, exclusions, regions, bookmarks and reconstruction. Preserve the isolated launch worker and durable broker.

The next work is to share typed requests, identity resolution, results, errors and event delivery across consumers. Keep externally visible command and protocol behavior. Test cancellation before and after publication, recovery and access checks. Record which compatibility paths remain and why.

### Execution logs and exit recovery, December 17

See [Read the output of one execution](../docs/scripting.md#read-the-output-of-one-execution).
`tests/mcp_logs.py` compares both log ranges after recall. `tests/project_requests.py` resumes a Monty wait and pages the same execution's output twice.
`tests/mcp_peer_reads.py` and `tests/mcp_peer_stream.py` use a second local store as the owner.
The C adapter starts the existing reader at the record's output boundary. Rust resolves the target, validates identity and handles masked pages.
`tests/mcp_execution.py` covers reused names with tied file times. New exit notes record publication time. Old notes still use file modification time.
Use the execution object when two processes share a name.

### Resume after approved requests, December 17

See [Authorize a launch and wait](../docs/scripting.md#authorize-a-launch-and-wait).
Use `pause_after_requests` to suspend a read after the last successful submission.
The parent removes spent IDs and restores read permissions only. An interrupted submission still requires `request.read`.
`tests/project_requests.py` checks two launches, a retained Python function and terminal input across repeated resumes.
`tests/project_catalog.py` checks broker descriptions, local aliases and services, Monty reads and the destinations of result links.
The local and Monty catalogs now omit absent links. Previously they could return a null value.

### Launch attribution, December 17

`tests/mcp_workspace.py` checks task changes during launch, cancellation after publication and a second view of a running process.
`tests/project_peers.py` checks an offline provider connection and the print interface with a simulated ACP harness.
The public Rust launch methods use the caller's selection. The interface resolves its account or managed process in the supplied project.
A compositor without a verified participant or selected task cannot infer the original user's selection. Raw commands can bypass attribution.

### Agent discovery, December 17

See [agent discovery](../docs/scripting.md#find-agents-and-harnesses) and `tests/project_peers.py`.
`agent.list` and history now share recognition. Monty can list peers and inspect the cached registry with `agent.harnesses`.
The tests run two instances of one terminal program and an unrelated interpreter, then delegate through an installed synthetic adapter.
Additional registry IDs require local launch access. Remote harness support remains separate.

### Operation discovery, December 17

See [Find an operation](../docs/scripting.md#find-an-operation) and `tests/script_host.py`.
Add local and script bindings in `api/actions.json`. Check the projected schema, result links and dispatch together.
Local commands now include process details, terminal snapshots and captured output. The MCP broker still owns live log readers and PNG attachments.
A broker session label does not narrow account controls. Test narrower command grants with an embedded host.
The launch worker and direct application entry points still need a comparison against typed task receipts.

### Task handoffs, December 17

See [Follow a delegation](../docs/scripting.md#follow-a-delegation). The sender and recipient use the same private project event log.
`tests/project_handoffs.py` exercises Monty submission, receipt recovery and a filtered wait. The simulated ACP harness calls its injected MCP server.
The ACP record reader now uses the installed process source for boot identity.
A test override previously affected production ACP reads while the native record writer ignored it.
Use the production executable for the project suites. The MCP removal fixture needs the test build to inject an unlink failure.
The inbox follows a process record. Each response identifies its participant. A terminal's ordinary messages remain separate.
Monty reads the managed caller's messages. Selection and task responses require direct calls.
`tests/project_requests.py` also checks a failed copy alongside a successful primary delivery.

### Local request recovery, December 17

See [Recover a local request](../docs/scripting.md#recover-a-local-request) and [Authorize a launch and wait](../docs/scripting.md#authorize-a-launch-and-wait).
`api/requests.rs` shares local handlers with the CLI, interface, MCP and Monty. The parent binds the approved arguments before script execution.
`tests/project_requests.py` covers concurrent launches, duplicate delivery, lost hosts, interrupted scripts and separate observers.
A reservation with no receipt means the outcome is unknown. Remote recovery and resuming a mutation remain open.
Use `request.read` for durable evidence. Keep `operation.read` for live progress on the original host.

### Task participation and activity, December 17

Read [Work on a shared project task](../docs/scripting.md#work-on-a-shared-project-task) for caller scopes, supported operations and gaps.
The project history test now runs `tests/project_tasks.py` with isolated CLI, MCP and Monty clients.
The process adapter reuses the message sender's ancestry scan. A socket peer or inherited label cannot establish task identity.
`api/tasks/receipts.rs` binds the selection before background dispatch. The ACP prompt path binds its session segment while attached.
Task search narrows local history to related sources. It does not establish per-line or per-turn authorship.
The shared directory watcher moved from the file changes inbox to `events/directory.rs`.
Keep exact evidence separate from source membership and reconcile effects before enabling scripted delivery or launch.

### Embedded Monty client, December 17

Read [Run a Monty script](../docs/scripting.md#run-a-monty-script) for working examples and scope.
The host in `api/script` uses the caller's narrowed action catalog and existing operation callbacks.
The isolated interpreter in `crates/backmux-app/src/script` has no application handles.
The CLI, interface and MCP expose the same script actions. The local client also exposes process listing, observation and waits.
Run `tests/test_project_history.sh` against the built binary. It checks CLI and MCP reads, restoration after worktree removal, recording expiry, changed caller scope and cancellation.
Rust checkpoint tests cover tampering and changed permissions. Verify the submodule pin before running the recording tests.

Remaining work includes portable discovery of permissions and results and reconciliation of delivery and launch receipts before enabling scripted mutations.
The current checkpoint holds one read suspended by explicit request. It cannot recover an interrupted mutation.
Local record access extends beyond project history membership. A session label alone cannot establish participant identity.

### Project identity and shared history, December 17

See the [scripting workflow](../docs/scripting.md) for the proposed sequence from project discovery to orchestration and native Monty.
`project.current` and local history use the same checkout resolution. The portable ID and local history scope serve different purposes.
`bm_project_scope` resolves membership for the native launcher. Process records retain `project_scope`.
Local harness sessions acquire an association when Backmux discovers them. See the [membership limits](../docs/scripting.md#what-shares-history).

Run `tests/test_project_history.sh` to check both clients, linked worktrees, broker working directories, removal, reconstruction and path reuse.
The next proposal binds task participation to the host's caller and execution. Keep delegation receipts separate from task outcomes.
Task selection, cross-project grants, script execution and per-run attribution for mixed recordings remain open.

### Project history update, December 17

Use the [scripting design](../docs/scripting.md) and [current paths](../docs/internal-api.md#project-history-and-scripting).
The local client now exposes the broker's four history actions and `recording.reconstruct`.
The project picker and search action use the existing libth worker across recorded runs.
Local discovery no longer needs to start an adapter. Select `acp` or `all` to include adapter replay.
The recording format and exporter remain unchanged.

Run `tests/test_project_history.sh` against the selected binary for cross-client search and reconstruction.
The Rust history tests cover adapter replay and overlapping native session IDs.
The interface tests cover the picker and paging. Embedded scripting, task attribution and private child output remain open.

The installed Linux build passed the 5,202-line recording test and the simulated ACP replay test.
A local check found the same phrase in one broker transcript and two interface recordings.
Reconstruction returned one logical match and two screen matches. The live harness continued running throughout the check.

### Command paths at the checkpoint

Paths below are relative to `crates/backmux/src/` (renamed from `crates/backmux-core/src/`). This inventory comes from source inspection. It does not measure subprocess counts.

| Operations | Where to investigate |
| --- | --- |
| Process creation, start, recall, restart, exec, shutdown, removal, saved settings and names | `api/actions.rs` and `api/actions.json`. Creation parses an ID from command output. |
| Broker launch, including agent sandbox launches, routed connections and native interface starts | `api/actions.rs`, `api/admin.rs`, `api/application.rs`, `acp/launch.rs`, `ui/agent_tasks.rs` and `ui/agent_pane_setup.rs`. Preserve broker lifetime while sharing launch receipts. |
| Delegation, delivery, received messages, inbox and monitoring | `api/collaboration.rs` and `api/actions.rs`. Delegation parses broker identity and delivery output. |
| Record Manager inventory, target resolution, retention, launch and export | `api/actions.rs` and `api/recording/source.rs`. Names can identify retained recordings after process removal. |
| Pane and client opening, layout rename and removal | `api/workspace.rs` and `api/actions.rs`. Launching the requested application remains necessary. |
| Machine management, remote checks, agent installation and authentication, configuration, MCP server management and log reads | `api/actions.json` and `api/actions.rs`. Separate local dispatch from remote or interactive work. |
| Sandbox setup, network management and observed isolation | `api/admin.rs`. The inspection result reports the request. Its `actual` field is null. |
| Conditional command paths | `api/bridge_guard.rs` resolves names and prefixes. Review fallbacks in `api/native/screen.rs`, `api/logs.rs`, `api/process.rs`, `api/records.rs` and `api/workspace.rs` separately. |

For each converted path, compare the native and Model Context Protocol (MCP) results, add discovery metadata and test failure cases. Include Docker syntax and bmux where applicable. Distinguish a reader cancellation from cancelling the operation itself.

## Process creation checkpoint

`Host::create` and `process.create` now receive the store and process ID directly at publication. No execution exists until start. The isolated worker calls the native creator and shares the CLI working directory check. Record creation stops if the store lock fails.

The Linux run passed 48 Rust API tests and four local shell suites. The offline container passed four suites, including root and personal store selection. These runs overlap. Cases included terminal and nonterminal records, name conflicts, a missing directory, exact arguments, cancellation during creation and starting a retained command. The Rust test compiler needed a retry with `RUST_MIN_STACK=33554432`. `make lint` passed. Strict Clippy reported 11 diagnostics outside the changed paths.

## Retained process checkpoint

`Host::start` and `Host::restart` share the local MCP path and the native lifecycle handler. The host resolves the process ID and store together. The worker verifies the store before applying the request. A running start returns the original execution with `already_running=true`. A new execution returns its reference at publication. The catalog links both results to `wait`. Targets containing `@` retain command dispatch.

All 48 Rust API tests, six local Linux suites and four offline container suites passed. The shell suites overlap. Checks covered personal and system records, names, ID prefixes, missing records, attached Docker starts, concurrent redials and console retention. A restart held at the claim lock completed after a cancellation request. A fresh host recovered the earlier exit codes 19 and 42 after another recall. `make lint` passed. Remote lifecycle behavior and older running records without execution IDs remain unverified.

## Recall checkpoint

`Host::recall` and local `process.recall` restore the saved foreground or detached mode. Native recall now passes its selected store and process ID directly to the retained launcher. The earlier redial path searched again across stores. No misdirected recall was reproduced.

The worker writes a bounded receipt before foreground output. Background recall publishes the verified execution reference. Cancelling the foreground reader preserved that reference and a subsequent wait returned 31. A foreground program that exited 5 returned `execution_failed` with separate stdout and stderr. Detached recall of a newly created record returned the process ID and waiting returned 29. A running record refused recall.

All 48 Rust API tests, ten local Linux suites, four overlapping offline container suites and `make lint` passed. Container cases included both system and personal recall. Strict Clippy still reported 11 diagnostics outside the changed files. Cancellation with an interactive terminal, remote recall and macOS behavior remain unverified.

## Broker publication checkpoint

The native interface, MCP, delegation and routed bmux connections use the shared broker service. The worker sends a typed request to the existing native launcher. The CLI uses the same broker preparation function. Both paths retain the separate durable `acp _serve` process. The intermediate `server` command and broker ID parsing are gone from these paths.

Only `name_taken` triggers an alias retry. A test counted attempts for name conflicts, policy denial, command failure and uncertain publication. The native interface at 100×28 showed the alias notice, controller state, sandbox status and reply in a ruler PNG. The first manual run placed the simulated harness outside the visible project. Moving the fixture into the project allowed the agent to start.

An offline routed connection exposed the broker ID under `session` on inspection. List and inspection replies now include `broker`. The legacy field and stored format remain unchanged. A fresh client attached after the launcher closed. The returned harness session ID differed from the broker ID.

Verification passed 54 focused Rust tests, four final shell cases, the policy bridge suite and the native interface session suite. Earlier checks in this pass also covered 80×24 and 120×40 sessions, message delivery and control transfer. Tests used simulated adapters, a local linked transport and offline routing. Strict Clippy reported the same 11 diagnostics as before. Live provider calls, physical remote hosts, macOS, successful background routed creation and root broker selection need further verification.

Next, consolidate message delivery, received messages and the remaining pane request in delegation. Preserve the published broker reference when later work fails or the client cancels. Review native interface cancellation cleanup and the other process mutations in the baseline inventory.

## Deferred agent interface and sandbox work

The [Linux compatibility report](../docs/acp-compatibility.md) covers 47 installed Agent Client Protocol (ACP) adapters that initialized. Live tests created 21 sessions. Sixteen list calls and ten load calls succeeded. Twelve adapters completed text, context, read and edit checks. Nine answered `access.self` through MCP. These were isolated projects with a selected provider. They do not establish native account support.

The December 14 log covers rendered terminal checks, queued input, cancellation, history, diffs, control transfer, model selection and credential masking. Simulated ACP version 2 events established client behavior only. The earlier percentage estimates were judgments, not measured coverage.

The [v0.6.2 workflow](https://github.com/RchGrav/backmux/actions/runs/49446932802) passed all 19 jobs. The public Linux amd64 installer ran in a temporary directory. Backmux screenshots confirmed setup from a disposable home, a simulated reply and replay in a second pane. Dummy files under SSH and Backmux configuration directories stayed hidden during a sandboxed write test.

The built-in system role used the host network namespace and wrote outside the project as the invoking user. Both direct startup and `/permissions system` worked with a simulated agent. The switch restarted the broker and displayed a shutdown warning. Check that warning when aligning broker lifecycle events. Session continuity across the switch remains unverified.

Return to sustained development assignments, concurrent worktrees, package managers, local services, native credential refresh, hardware access and physical remote hosts when requested. Earlier runs do not establish these workflows end to end. Keep secret values out of model context while supporting authenticated work. Treat historical design proposals and regression expectations as evidence to evaluate.

## Message history checkpoint

Local `message.received` and `Host::received_messages` use the same message log and queue reader as the native CLI. The application adapter copies borrowed fields during each callback. The API checks the process ID and store. A result link binds a preview to its full message. The CLI rendering remains available in MCP replies.

The ACP queue stores pending and sending states. The old reader labeled both as queued. History now reads the last queue snapshot published by rename, even while a writer holds the lock. The broker also records refusals and oversized messages in the log. The API labels those log entries `recorded` because the log alone cannot prove successful delivery.

Verification covered 76 focused Rust tests, MCP actions, the sandbox policy bridge and the ACP messaging suite. The tests exercised delegation, denial for an unrelated process, a stopped broker, a held queue lock, UTF-8 previews and exact multiline text. They also distinguished missing IDs, empty results and unreadable queues. A temporary vault entry stayed masked in both structured and compatibility output. Lint and whitespace checks passed.

The log and queue are separate observations. Check concurrent transfers between them for missed or repeated entries. Linked targets retain the command path. Root store selection and macOS still need verification.

Next, consolidate `message.send` and delegation delivery. Check the reported status for operator inboxes, validate sender identity and preserve the broker receipt on later failures. The delegation pane request also still uses a command. Keep the recording branch independent.

One policy suite run passed the bridge assertions and then failed at the sandbox interpreter fixture in `tests/test_policy_bridge.sh`. The error was `/usr/bin/env: ‘mynode’: No such file or directory`. The full suite passed in isolation on the same build. The cause remains unknown.

## Local message delivery checkpoint

The Rust host, MCP actions and compact tools now use the same local delivery service. The service calls the ACP client, terminal endpoint or inbox writer directly. Linked targets and clients without native bindings keep the command adapter. Delegation still invokes `open` for its pane request.

The native adapters share sender verification, inbox selection and console encoding with the CLI. Embedded verification includes the host in the ancestry scan. The inbox name buffer is thread-local. An unnamed process can now use its display ID as its reply label in an operator inbox.

Named inboxes now report `inbox`. They reject messages over 65,536 bytes instead of silently truncating the text. Tests exercised both sides of that boundary. Local process receipts include process, store and message IDs. The discovery links for sending and delegating lead to the corresponding history entry. Missing or mismatched broker acknowledgements no longer imply successful delivery.

A test held the offline queue lock until the operation reported `delivering`. Cancellation stayed visible and the final receipt identified the saved message. A separate test submitted an oversized task after broker publication. The error retained the broker and execution. A smaller task reached that broker.

The focused run passed 79 Rust tests and 15 shell cases, including sender attribution, linked delivery and launch cancellation. Four final shell cases, the policy bridge suite and the ACP messaging suite passed after receipt validation changed. The bridge suite included delegation recovery. The ACP suite exercised a real child sender and chat replies to `:user`. A 100×28 interface PNG showed the same sender and text as the MCP history entry with a simulated agent. Help captures at 80×24 and 48×16 showed the new limit. The surrounding fixed-width text wraps inside words at 48 columns. Strict Clippy reported the same 11 existing diagnostics.

Next, replace the delegation pane command and align its result with `pane.open`. Check terminal selection and distinguish a submitted pane request from an attached pane. Keep broker identity available when a pane fails. Review blocking queue and inbox locks, cancellation before sender registration and timeouts during publication. Physical remote hosts and macOS remain unverified.

## Local pane placement checkpoint

The shared API now places new programs and running local processes through the compositor. The shell, viewer and interface actions use the same path. Delegation can request a view for the broker it just published. The compositor checks the terminal handle and stored execution ID. Discovery links identify the terminal, process and execution.

The 122×38 Backmux capture showed a simulated agent in pane 1D beside the original shell. The broker and interface had different process IDs. Reopening the broker focused the same interface at the same home. The policy fixture verified delivery without a terminal and recovery after an oversized task failed with an open pane.

The release test build, 56 focused Rust tests, six shell cases, policy bridge suite and lint passed on Linux. A stale handle launched nothing. Cancellation while the worker waited for the store lock preserved the published execution without adding a pane. A short program returned 37 through the execution link. That test accepts either order of exit and placement.

Next, replace the command that starts the disposable interface in src/console/mux_procs.c. Preserve the broker working directory and automatic removal. Check the linked caller in src/runtime/linked_held.c. Native open, Record Manager launches, linked targets, system records and older terminals still use command paths. Test cancellation after the compositor claims a request. Keep the separate v6 and export work out of this series.

## Native pane launch checkpoint

The compositor and linked console use the Rust launch service for disposable broker interfaces. Native shells, shell creation during layout loading, new interfaces and output viewers share that adapter. The isolated worker returns a publication receipt. The C adapter passes the resulting process ID to the existing pane operations. A viewer that fails placement now requests cleanup.

The first build passed ten shell cases and failed the reinstall case. The old executable could start its own worker after an invalid replacement. The compatibility adapter now uses the installed command after executable replacement. Explicit system selection and arguments outside UTF-8 also retain the CLI. Only a name conflict allows a disposable viewer to retry with a generated name.

The final Linux build passed 12 shell cases, 56 focused Rust tests, the policy bridge suite, lint and strict Clippy for backmux-app with --no-deps. The cases covered reinstall, a viewer name conflict, layout restoration, inherited descriptors and a simulated linked machine. The policy fixture used different directories for the broker and compositor. Ending the interface removed its record and left the same broker execution running. Two 122×38 PNG captures showed the delegated reply and the new interface after closing the first view.

Unverified cases include explicit system selection, byte paths outside UTF-8, failed placement cleanup, macOS and physical remote machines. Next, align process.end, process.stop and process.kill with the shared execution references. Check native and Docker behavior before replacing the cleanup commands. Also retain the pending check for cancellation after a compositor claims a request.

## Execution-specific termination checkpoint

The shared host and MCP now accept execution references for process.end, process.stop and process.kill. Local requests use a structured worker message and result. The isolated worker captures native diagnostics and calls the lifecycle handler without parsing a Backmux command. Existing clients keep the CLI output fields. Discovery links connect process observations and launch results to termination, then to exit waits.

The native signal helper checks the selected execution before delivery. The Docker-compatible path, native batch escalation and the signal during restart use this check. Console requests verify the execution, broker PID and endpoint after connecting. A disposable interface now retains its launch reference through placement or linked console release. The compatibility CLI still supplies only a process ID.

A second host rejected all three termination actions for a previous execution. Replaying an old request directly to the worker also failed and left the replacement running. A terminal held its TERM handler until cancellation. The operation kept its receipt and the final wait returned 23. A mismatched store initially produced a different error from wait. Both now return store_changed.

The Linux integration run passed 35 shell cases and skipped the root fixture with sudo disabled. Coverage included Docker commands, simulated remote processes, linked ACP, automatic removal and concurrent batch shutdown. Five cases passed again after the final diagnostic changes and added removal test. The final Rust run passed 56 focused tests. Lint and strict application Clippy with --no-deps passed. Strict core Clippy still reported the same 11 existing diagnostics.

In the live Backmux terminal, ending the interface by execution returned a historical exit code of 129 after automatic removal. Reopening the same broker produced a new interface process. A 122×38 PNG showed the earlier exchange and the simulated agent's new reply together. The old console closure notice briefly covered the new status line. Revisit the notice during interface work.

Next, inspect process.save, process.rename, process.delete and process.remove for identity, command parsing, result and cancellation differences. Keep record removal distinct from ending a running execution. Preserve the separate v6 work. Outstanding checks include loss of the worker acknowledgement, cancellation after compositor claim, legacy records, privileged mixed stores, macOS and physical remote hosts.

## Named process removal

Local process.delete and process.remove now use Host::remove_process and the same native handler as delete and rm. The API returns the selected process, store, execution when present, saved flag and layout write counts. It retains the compatibility output fields. Linked targets still use the command adapter. The catalog contains 32 entries mentioning “command output” after this change. That count measures wording, not subprocess use.

Native delete previously resolved the process again and could end a replacement that started after the first check. The handler now keeps the selected store and compares the execution before and under the store lock. Docker rm keeps its own exact name and ID matching. Only the Docker CLI can request forced removal. A failed layout rewrite used to count as a success. The receipt now separates successful and failed writes after record removal. Unreadable layouts remain outside those counts.

The final Linux integration run passed 12 cases with sudo disabled. Tests substituted a different completed execution under the store lock for each action. Both returned run_changed and preserved the replacement. Late cancellation preserved the committed receipt. An injected unlink failure preserved the record. A read-only layout directory produced one failed layout write and zero successful writes after removal. The focused Rust run passed 56 tests before the layout counter adjustment. Final lint, diff checks and strict application Clippy with --no-deps passed.

In a live 122×38 Backmux terminal with a simulated ACP harness, both actions refused to remove either the running interface or its broker. After those four refusals, send and wait completed another exchange. The ruled peek PNG showed the new reply and the controller prompt.

Next, consolidate process.save and process.rename. Check failed writes, name collisions, saved layouts, native pane callers and cancellation. Keep the v6 recording format, libth and export work on Rich’s branch. Mixed privileged stores, macOS and physical remote hosts remain unverified for removal.

## Save, rename and pane identity

Local process.save and process.rename now use Host::edit_process. Both return a process reference, store, name, saved state, changed flag and secondary write outcomes. Discovery links the receipt to process.observe. Record edits and removal share typed failures. The catalog still contains 30 entries mentioning “command output”.

The native CLI and application adapter share the locked update in src/runtime/record_edit.c. The handler uses the command arguments already loaded with the record. Lock and write failures return to the caller. The previous write failure exited the host. Save reports failed layout rewrites separately and a repeated save retries cleanup. Local pane prompts and layout saves use the host directly. Linked panes, system stores, replaced executables and non-UTF-8 pane input retain command compatibility.

A ruled 122×38 capture exposed a mismatch. Rename displayed the agent broker name but changed the disposable interface process. The corrected Rename view prompt shows the interface name, and the title keeps the broker name. The new pane.list field view_name identifies the process behind that title. A retry cleared the reserved-name error. The simulated agent answered again after the rename. Its status row remains behind temporary pane notices.

The final Linux run passed 19 targeted shell cases, including linked pane rename, layout restoration, shell workload recall and MCP lifecycle checks. Read-only process and layout directories distinguished failed edits from committed saves with incomplete cleanup. Cancelling each edit while the store was locked preserved its committed receipt. A separate CLI wait by the new name returned 19. The sandbox bridge suite passed with the new disposable interface test before the final error type refactor. The focused Rust run passed 56 tests. Lint, diff checks and strict application Clippy with --no-deps passed. Inspected help excerpts at 80×24 and 48×16, corrected a narrow wrap and reran the help case.

Next, trace record.unsave, record.protect and record.unprotect through the Record Manager and the CLI. Verify process retention, launch settings and layout copies separately from log and recording retention. Keep format and export work on Rich’s branch. Remaining checks include privileged mixed stores and public index write failures, executable replacement, macOS and physical remote hosts.

## Record Manager inventory and retention, December 15

Local record.list, record.show, record.unsave, record.protect and record.unprotect use the shared API. The CLI and host share inventory selection and locked updates. The personal store grid uses the host directly when the executable is unchanged. Unsaving replaces outdated layout copies after a failed save. Full IDs avoid an inventory scan on each successful tagged update. The catalog has 27 entries mentioning “command output”. This counts descriptions, not subprocesses.

On Linux, 56 focused Rust tests passed. Twelve shell cases passed on the first run. The new retention case initially looked for store at the top of the launch receipt. It passed after reading execution.store. It compared native and MCP inventory, checked cancellation after admission, recovered a stale layout, and resolved retained history after purge. Lint, diff checks and strict application Clippy with --no-deps passed.

In a 122×38 Backmux terminal with a simulated ACP harness, the Record Manager and record.show agreed on both states of Launch Recipe and Keep Running. Inspected ruled PNGs of the grid and help excerpts at 48×16 and 80×24. Mixed privileged stores, executable replacement, macOS and physical remote hosts remain unverified.

Continue API alignment with process.set and process.unset. Trace validation, field updates, store selection, cancellation, receipts and discovery across native and MCP callers. Keep broad agent interface and sandbox exercises deferred. Rich owns v6, libth, playback and export on a separate branch. At integration check inventory presence, coverage, retention and purge against the new format.

## Retained launch settings, December 15

Local process.set and process.unset now call Host::edit_process with LaunchSetting. Native CLI and application calls share settings validation and the locked recipe update in src/runtime/settings.c. The adapter uses the record already loaded under the lock, removing a second JSON read and argument parse. Setting name goes through rename. An optional args array with setting "args" preserves spaces, empty strings and leading dashes. Discovery links receipts to process.observe. The catalog has 25 descriptions mentioning “command output”.

A test exposed a program assignment that accepted a non-executable file by path. The shared validator now checks program and shell paths before changing the recipe. Both the CLI and MCP refused the invalid changes, and the existing program ran with exit code 37. Tests also checked write failure, late cancellation, explicit overrides and recall with exact arguments.

Linux verification passed 9 targeted integration cases with sudo disabled, 55 focused Rust tests, make lint, strict application Clippy with --no-deps and git diff --check. Both backmux and backmux-test built. The static build retained glibc link warnings. A ruled 122×38 capture alongside a simulated ACP session showed that the running cat process still responded after changing the next launch to printf. The pane title followed the external rename on the next stats refresh. The refreshed title and pane.list agreed. Linked settings, mixed privileged stores and macOS remain unverified.

Continue with record.launch and record.relaunch. Compare source pane home, working directory, multi copies, execution publication, cancellation and restored waits. Preserve isolated launch setup. Keep recording format, playback and export work on the separate video branch. The installed Backmux receiver api-alignment received the video agent’s test. Check its delivery history with backmux msg api-alignment --received when resuming work.

## Record Manager launch and pane placement, December 15

Host::launch_record now serves record.launch and record.relaunch. The host resolves the recipe and optional source in the manager store. The worker checks that store and publishes the execution directly. The receipt distinguishes the selected recipe from a numbered copy. Discovery links recipe to record.show, process to process.observe and execution to wait. Background operations retain a publication event and the committed receipt after a late cancellation request.

The local grid, layout copies, retained pane restarts, native open of retained records and eligible pane.open requests now use the shared launch service. Pane restart uses the retained launch mode instead of reconstructing mode flags from the pane. Explicit system selection, executable replacement and non-UTF-8 inputs still have compatibility paths. Opening an arbitrary command through the native open CLI and restoring a purged record from a layout still have separate command paths.

The first shell regression reproduced an explicit shell disappearing from the recipe after relaunch. The launcher now retains that field. A numbered copy uses the configured hosting shell while retaining the program and arguments for its next launch. Copies also pass the configured remote host to the launcher. The local remote transport fixture verified the copied host and terminal output. A running process and an ambiguous prefix now have distinct errors on the direct path.

In a 122×38 Backmux terminal with a simulated ACP interface, a ruled PNG showed ready-copy-2 in its own pane receiving input. The pane ID matched the copy's execution. For this check wait for the unique copy title because the manager can display the command text before launch.

Final Linux verification passed 24 focused integration cases with sudo disabled, including resumed wait from a fresh MCP host, working directory and inherited home, cancellation, terminal placement, layout copies and local remote shims. The focused Rust run passed 56 tests. Both builds, lint, strict application Clippy with --no-deps and diff checks passed. Static linking retained the glibc warnings. Mixed privileged stores, macOS, replacement binaries and physical remote hosts remain unverified.

The catalog has 23 descriptions mentioning “command output”. Next, trace process.top against process.stats and process.inspect. Share process-group observation and distinguish unavailable data from an empty result. Review process.purge separately with retention, saved records and cancellation in mind. Keep v6 and export ownership on the separate video branch.

## Local process tree, December 15

The native top command missed a live child launched by a secondary Python thread into another session on Linux. The original Linux child lookup read only the main thread's child list. The regression failed before the change and passed afterward.

Host::process_tree now selects group members and visible descendants from operating-system parent IDs. The C platform adapter supplies relationships during the process table scan. Rust selects rows and retains the process and execution references. Native top and local process.top use the same selection. Only compatibility display runs /bin/ps. The local action shares output bounds, masking and cancellation with other command adapters. Targets containing @ still use the command path.

Linux verification passed 58 focused Rust tests and 17 shell cases with sudo disabled. Both builds, lint, strict application Clippy with --no-deps and diff checks passed. Static linking retained the glibc warnings. A ruled 122×38 capture showed the same four PIDs, parents and names as the structured broker rows beside a simulated ACP harness. macOS, inaccessible process tables, live PID namespace mismatches and cancellation during ps formatting remain unverified. Other users of backmux_proc_for_each_child still need separate review for multithreaded parents.

The catalog has 22 descriptions mentioning “command output”. Next, trace process.purge through cmd_prune_store_all in src/runtime/list.c. Preserve saved records, queued messages, lost records and protected history. Report partial changes and distinguish cancellation before and after removal. Coordinate shared recording interfaces with defiant_beacon through api-alignment.

## Personal store purge, December 15

Host::purge_processes and local process.purge now call the same sweep as the CLI. The application adapter validates the personal store. Rust checks access and manages admission, masking and structured results. The existing C cleanup code moved from list.c into purge.c. The listing file now fits the source limit. The orphan sweep checks all five transient file suffixes in one directory pass.

Two regressions reproduced status 0 despite an unreadable record entry and an orphan file that could not be removed. The sweep now distinguishes read failures from malformed content under the store lock. It rechecks execution identity and eligibility before removing a record. Partial failures retain counts, diagnostics, store identity and CLI status. Cancellation after the purging event preserved the final receipt while the test held the store lock.

Linux verification passed 26 focused shell cases with sudo disabled, 58 focused Rust tests and the separate ACP message suite. Coverage included simultaneous purges, a redial, protected history, saved and lost records, queued broker messages and restart delivery. Both builds, lint, strict application Clippy with --no-deps and diff checks passed. Static linking retained the glibc warnings. A ruled 122×38 capture showed the CLI beside the simulated ACP harness. The API removed one ended job and two output files, kept four live processes and left the broker running. The following CLI sweep removed zero records.

Unverified cases include macOS, privileged stores, interrupted directory reads and cancellation before admission. Temporary file cleanup remains best effort. The catalog has 21 descriptions mentioning “command output”. Next, compare layout.rename and layout.rm across saved files, startup zones and active workspaces. Check partial changes when a configuration write fails. Keep the separate video worktree independent.

## Saved layout edits, December 15

Host::edit_layout, the native CLI, the Record Manager and local MCP share one Rust editor for rename, removal and startup defaults. The C adapters resolve paths and check files using existing settings and ownership rules. The rename uses the operating system's exclusive rename operation. The editor shares the existing startup settings writer. The manager no longer starts Backmux commands for these changes.

Previously the removal command ignored startup update failures. Rename printed a warning that the layout editor could replace with a success message. A failed startup update after a file change now sets startup_update_failed. The file change stands. The new layout.default action lets a caller retry the setting or clear a stale assignment after removal. The CLI retains status zero for a committed file change and prints a retry instruction. A direct failure to update the default returns an error.

A ruled 122×38 capture beside a simulated ACP session exposed a second defect. Renaming a filtered layout left the old filter active and showed an empty list. The filter now follows the renamed layout when the old filter would hide it. A second capture showed the new row selected with zone 3 after a failed settings write and an Enter retry. Pane identities and rectangles matched before and after the edits. Revised help excerpts fit the inspected 48×16 and 80×24 terminals.

Linux verification passed 16 focused integration tests without sudo and 58 Rust tests. Both builds, lint, strict application Clippy with --no-deps and diff checks passed. Static linking retained the glibc warnings. macOS, filesystems without exclusive rename support, simultaneous configuration writes, cancellation during the edit and physical linked machines remain unverified.

The catalog has 19 descriptions mentioning “command output”. Next, trace config.get, config.set and config.unset in src/runtime/config_cmd.c. Check stored and effective values, supported settings, caller scope, changed defaults and compatibility output. Preserve the video agent's separate ownership of the recording format and export tools.

## User settings, December 15

The local application now shares configuration validation and persistence across the CLI, Host::user_setting, MCP, setup and the chat name editor. Standalone hosts retain the command fallback. The adapter distinguishes an absent value from failed reads and reports whether the file changed. The setting link reads the latest value. The application keeps the existing administrator check for default-policy.

Ten simultaneous CLI writes previously reported success while only two values survived. The writer now locks the configuration directory across each update. All ten values survived the regression. The test also held that lock after admission, requested cancellation and verified the committed value through the setting link. A separate read-only test confirmed that an active chat rename can succeed before the file write fails. The reply names the previous inbox and the retry saves the new name.

The CLI and local MCP now accept a saved terminal size as one argument and support negative playback speeds. Chat and help read the full agent list. A regression saved 36 custom names, added another with --agent and found that agent in chat. Ruled captures showed a repeated error during first-run setup. The corrected screen showed one permission error. Restoring access and pressing Enter saved the defaults. I checked the revised help excerpts at 48×16 and 80×24.

Linux checks passed 62 focused Rust tests, 14 shell regressions, both offline first-run suites, both builds, lint and application Clippy with --no-deps. The static linker still warned about glibc. This pass did not verify macOS, sudo, physical linked machines or concurrent edits to the same list. The file lock protects individual updates. It does not cover separate reads before an agent append or a layout assignment.

Sixteen action descriptions still mention command output. This count includes partially direct operations. Next, trace remote.list and the machine registry edits. Separate local metadata from connection attempts and preserve remote execution boundaries. Coordinate changes affecting record.export with the video agent.

## Local machine registry, December 15

Host::machine_registry and local MCP share the CLI handlers for remote.list, remote.add, remote.color, remote.rm and remote.unlink. Remote.color now accepts an optional color. Listing returns structured rows and reads the saved commands, link preferences and colors from one configuration snapshot. The probe reader uses a separate tokenizer state for each call. Rust copies and masks the results before returning them.

A registry with duplicate names previously showed two rows. Launches selected the first command. Listing preserves that destination and shows one row. An enabled link without a status file previously appeared linked. The API now reports a null link_status independently of link_enabled. The CLI reports an unknown status. The Record Manager reads the same status file. Status and cached probes can be stale.

The Record Manager dropped arguments after word 59 when saving a connection command. The test reproduced that loss with 63 words. The form now passes all words directly to the registry. It also saves colors and removes machines through that service. Removal clears the command, color and link setting together. An inaccessible settings directory left the original color intact. After admission, cancelling a removal during lock contention preserved the final receipt.

With 15 configured machines, four of eight simultaneous additions succeeded before the fix. The file held 19 commands and the reader could show only 16. The writer now checks capacity inside the lock. Exactly one addition succeeded in the regression. A replacement at capacity also succeeded.

Linux verification passed 14 shell regressions, 62 Rust tests, both builds, lint, application Clippy with --no-deps and diff checks. The static linker retained the glibc warnings. Local peers exercised linked terminals, command replacement, rename, authentication refusal and recording access. The listing test verified that reading the registry did not execute a saved command. Ruled captures beside a simulated ACP session showed the unknown CLI status and a complete Unreachable label in the Record Manager. I inspected help excerpts at 48×16 and 80×24.

Physical SSH peers, macOS, simultaneous edits to the same name and failure during cleanup after a committed removal remain unverified. The local CLI adapter still handles remote.check, remote.link and remote.rename. The manager keeps link control separate from its input loop. Eleven action descriptions still mention command output. Next, trace mcp.list, mcp.add and mcp.rm through upstream registration and broker discovery. Check whether registration changes affect running brokers. Keep record.export coordinated with the video agent.

## Upstream MCP registrations, December 15

Host::upstream_registry, mcp.list, mcp.add and mcp.rm use the Rust registry under api/upstreams. CLI registration and removal use the same writer. CLI listing now uses the same path resolver and still returns raw bytes for manual inspection. The old Rust import path reexports the registry. A typed host test used an explicit path and a nonexistent Backmux executable for all three operations.

A relative XDG_CONFIG_HOME previously made mcp ls print nothing after a successful add. The CLI now follows the broker's rule and uses only absolute overrides. In an initial concurrent run, all 12 additions reported success but one disappeared. The writer locks the directory across load and replacement. The regression retained all 12 entries and checked owner-only permissions on new files. An identical registration skips replacement. Cancellation while waiting for the lock after admission preserved the committed result.

Two live brokers shared one temporary registry. Adding a server changed the saved list while the first broker's catalog stayed unchanged. A second broker saw the tags and description. Removing the registration did not prevent the second broker from starting that command and calling its tool. The first broker's empty startup snapshot matched the saved state again. Results now report loaded_names and restart_required for the calling broker. No automatic reload occurs.

The CLI accepted missing names on either side of a vault binding. It now rejects those entries. A replacement still clears earlier bindings. Tests verified masking of a quoted vault value in structured fields and compatibility JSON. Plain arguments and environment values are still part of the saved file. Use CLI vault references for credentials. The typed registration action retains the caller's existing credential restrictions.

Linux checks passed 67 focused Rust tests, six shell integrations, both builds, lint, strict application Clippy with --no-deps and diff checks. Strict core Clippy with --all-targets still failed at the same 11 source locations as the previous baseline. Static linking retained the glibc warnings. I checked saved JSON and the broker comparison beside a simulated ACP session, plus ruled help excerpts at 48×16 and 80×24. macOS and external upstream services remain unverified.

Eight catalog descriptions mention command output. Next, trace inbox.read and message.monitor through src/runtime/inbox.c and the outside sender identity used by message.send. Verify the effect of removing a child process on parent identity. Check read markers, concurrent arrivals, cancellation and retained message boundaries. message.received already has a direct local path. logs.read still needs comparison with the shared logs.search reader. Leave recording export changes coordinated with the video agent.

## Outside sender replies, December 15

At 2462a555, a managed process replied to a message from the test broker. The CLI displayed the reply. The broker reported that the sender had no inbox. Running the read in a child changed which ancestor identified the sender with the test executable.

The local API now calls the native reader in the host process. The send receipt includes the outside sender's reply address when available. Host::read_inbox and inbox.read return masked rows and formatted output. The CLI and message.monitor share the unread position. The reader scans complete lines and serializes changes to that position. The operation checks cancellation, vault changes and event capacity before accepting a row.

Acceptance into the operation stream can precede client retrieval. A disconnected client can use inbox.read to recover retained messages. Saving the read position can fail after delivery. In that case the API reports mark_failed and the next monitor can repeat messages.

Linux verification passed 68 focused Rust tests, 14 shell integrations, both builds, lint, strict application Clippy and diff checks. Strict core Clippy reported the same 11 diagnostics as the upstream registration checkpoint. A managed responder exercised queued and live replies, cancellation, resumption, masking and a failed marker write. A ruler PNG showed the simulated ACP reviewer, managed reply pane and formatted reply at 122 by 38. The installed Backmux receiver api-alignment also exchanged messages with the video agent. The development binaries ran in separate temporary homes. No macOS run or live inbox expiry test was performed.

Six catalog descriptions still mention command output. Next, compare logs.read with the local log search reader. Check snapshot boundaries, live follow, masking, cancellation and process identity. Keep the recording format and export changes with the video agent.

## Local process logs, December 15

At 2064d18a, logs.read started a command. The local search decoder opened logs under the user store even after separate target resolution. The local host now resolves the process and store for both actions. Host::read_logs and logs.read return separate masked output streams and their UTF-8 byte counts. Search and read share a decoder and return execution references when available. The native adapter owns file descriptors, watches and index decoding. Rust handles access, operation lifetime, masking, results and discovery links.

A job wrote output, waited on a pipe, changed names, wrote Unicode stdout and separate stderr, then exited 17. Live counts and the retained snapshot matched the CLI. A six-byte test value remained visible under the existing eight-byte masking threshold. An eight-byte fixture verified masking. A separate test suspended the MCP host across recall. The follow returned run_changed for the original execution without emitting replacement output. A new read included both launches. A read above 8 MiB returned output_limit and search still reached later matches.

A Backmux workspace ran a simulated ACP reviewer beside a managed terminal. The test used send, wait, MCP step and a ruler PNG at 122 by 38. Each emitted line appeared once. The MCP host had no child processes during the live follow observation. Cancellation left the terminal usable. Linux checks passed 68 focused Rust tests, 12 shell integrations, both builds, lint, strict application Clippy and diff checks. Strict core Clippy still reported the same 11 diagnostics. This pass did not exercise macOS, a linked machine, or system-store log delivery.

Six descriptions still mention command output. Two describe linked fallbacks for logs.read and message.received. The remaining four are agent.install, remote.link, remote.rename and record.export. Leave export with the video agent. Next, inspect remote.rename and remote.link for shared registry, identity and operation behavior. The count does not cover all adapter fallbacks or missing result links.

## Machine renaming, December 15

At 8b501491, renaming lab to studio moved the first entry to the end. The unrelated box entry changed from orange to blue. The old path removed the machine before adding the new name, then saved color and link settings separately. The settings writer now checks the selected entry and destination under lock and replaces the three keys in one write, preserving row order.

Host::machine_registry, remote.rename, the CLI and both Record Manager rename controls share the native registry handler. The Rust receipt identifies the committed name, incoming links, process record counts, deferred reconnection and incomplete updates. The incoming rename uses the control socket connector because the previous helper changed the working directory. Remote link workers retain their separate process lifetime.

Linux checks passed 68 focused Rust tests, seven shell integrations, both builds, lint, strict application Clippy and diff checks. Strict core Clippy reported the same 11 diagnostics. Before and after ruler PNGs at 122 by 38 showed the renamed first row and unchanged second row over a simulated ACP workspace. Tests covered contention at the settings lock, late cancellation, a full registry, a failed redirect and a linked terminal that stayed active during rename. The expanded machine test also passed separately. Two renames each updated one live process record and preserved its execution reference.

The settings replacement is atomic. File moves, redirects and process record edits remain separate. The tests used local transports on Linux. No two-machine SSH or macOS check was performed. Next, separate remote.link and remote.check results from their displayed output. The probe currently uses a process-wide tokenizer and can wait indefinitely if a transport closes its output before exiting. Verify that case before moving it inside a long-lived host. Keep the durable link worker isolated.

## Probe deadline and native account discovery, December 15

The local transport closed both output streams and remained alive. At 0c3653a5 the probe was still waiting after 33 seconds. The rebuilt production binary reported timeout in 30.03 seconds. The reader now watches the child through the original deadline and uses a per-call tokenizer. A regression covers both closed streams and incomplete probes that print a system line and ignore termination. Seven focused shell tests, both builds, lint and diff checks passed. The remote.check and remote.link command adapters remain to be consolidated.

The installed 0.5.0-a9ad0ec picker showed Agents, Venice and OpenRouter. In a temporary home, the native agent row showed Get adapter and Choose model. The latter opens provider routes. Enter on the Agents row selects native startup. The attached session exposes its own models through /model. The labels do not explain that distinction. No subscription session was launched.

## Native accounts and provider selection, December 15

The registry specifies adapter distributions. Backmux applies its pins before detecting installations. The raw registry listed 0.117.1 and Backmux selected the approved 0.115.1 package. That adapter accepted both v1 and v2 initialization. The v1 status response distinguished a plan from an API key. No prompt, subscription session or credential change was needed.

The shared Rust account probe resolves an installed adapter, uses discovery policy and the harness vault mappings, and checks advertised auth/status. An unknown response can resolve through auth/status_update within the original deadline. The picker does not create a session to check credentials. First-run discovery retains its session fallback. The provider list offers native launch alongside endpoint routes. The v1 client advertises its boolean control support. Broker history omits personal account fields from standard and legacy status updates.

The ACP migration guide distinguishes the v2 baseline from experimental operations. A connection uses its negotiated dialect. The account query, terminal authentication and boolean configuration proposals are complete. Configurable providers and stateless MCP over ACP remain drafts. Keep application state in the broker and service layer. Pass independent request context to future transport adapters. Do not infer a billing source from the presence of a credential or a method name.

Follow up on v2-first negotiation, attached-session account updates, login and explicit logout controls. Verify each against the negotiated protocol and advertised methods. Check real package execution under the sandbox separately from the direct status probe. Keep the remote.check and remote.link work queued.

Linux verification passed 46 focused Rust tests, both builds, lint, diff checks and application Clippy. The simulated wrapper showed an active plan with OAuth detail and an inactive API key in ruler PNGs at 80×24 and 48×16. These are fixture labels. The real adapter reported a plan without an explicit OAuth detail. Core Clippy had 11 diagnostics, including the size of RegistryResolution. The picker variant was boxed afterward and cargo check passed.

## ACP version negotiation and identity, December 15

The broker, ACP client, interface, print mode, discovery, evaluation and history now request v2 first. A peer can select v1 directly. Backmux also handles a legacy version rejection with one v1 request when the error permits it. The internal API now sends a versioned greeting to the broker and omits replayFrom for a live v2 join. A signed-out probe that negotiated down without terminal methods reconnects with v1 to discover login methods within its original deadline. The second connection sends no session request.

The installed 0.115.1 adapter selected v2 and advertised two terminal authentication methods and stdio, HTTP and ACP transports for MCP. A read-only v2 query reported the same active plan as v1. These checks involved no login, logout, paid request or session creation. The probe ran directly outside the project directory. We have not tested an actual subscription session under execution protection.

The [migration guide](https://agentclientprotocol.com/protocol/v2/migration) separates the baseline from draft features. [ACP session setup](https://agentclientprotocol.com/protocol/v2/session-setup) requires a conversation ID. [MCP over ACP](https://agentclientprotocol.com/rfds/mcp-over-acp) makes attribution optional for individual tool requests. The shared API keeps broker identity, log segment, execution and controller separate. The draft transport has not been implemented.

Linux verification passed 248 focused Rust tests. The interface session, tool display, first-run, agent registry and MCP action suites passed. First-run passed again after the v1 login reconnect change. A simulated v2 wrapper resolved unknown status with an event. The 48×16 ruler PNG showed active OAuth and inactive key details. Both builds, lint, diff checks and strict application Clippy passed. Strict core Clippy now reports 10 diagnostics. Boxing the picker removed the large enum diagnostic.

Remaining work includes attached-session status updates, account actions, checking v1 agents that need explicit boolean-setting advertisement on downgrade, and additional harness compatibility tests. Keep draft feature negotiation separate from baseline version selection. Continue API consolidation for remote.check and remote.link.

## Remote machine checks and links, December 15

The CLI and shared host now use the same native handlers for remote.check and remote.link. The configured transport runs directly. The persistent link worker still runs independently. Tests verified the transport's parent process and compared CLI diagnostics with MCP results.

A failing command previously produced a successful plain SSH check. Explicit checks now reject failed commands and missing or malformed system replies. A failed refresh clears the old cache. The API separates the saved preference from the observed worker state. Tests covered stale status, protocol mismatch, sign-in, timeout, cancellation with open and closed output, a changed command during the probe and cancellation after admission.

Both Linux builds, 68 focused Rust tests, 12 shell regressions, lint and strict application Clippy passed. Strict core Clippy reported the same 10 diagnostics as the preceding checkpoint. Tests used local peer stores and simulated transports. Real two-machine SSH and macOS remain unverified.

A 122×38 ruler PNG from a workspace with a simulated ACP agent showed the completed error alongside a stale checking message. The second capture showed the request and its result together. The Record Manager still runs these commands separately to stay responsive. The agent interface rejected /bmux remote.check as unknown. Review the trusted method catalog and cancellation path before exposing machine actions there. Keep the command allowlist under the embedding application's control.

## Local machine methods, December 15

The bmux CLI and agent interface now list and accept the eight remote machine actions. Both read schemas, examples and descriptions from the shared catalog. The embedding application still selects its verbs. The command parser rejects raw remote commands and the separate remote agent installation and authentication actions.

The native client uses operation handles for checks and links. The interface test cancelled a slow command with Esc and ran another check. The MCP test compared the successful check data with the bmux CLI. The 61×36 agent capture first showed duplicate error text. The revised display showed the failure once with its code and a successful check with system, transport, compatibility and link state. The CLI retains structured results. The new help section fit at 48×16 and 80×24 after shortening two lines.

Both Linux builds, 71 focused Rust tests, the simulated interface session and three MCP regressions passed. Lint and strict application Clippy passed. The 10 strict core Clippy diagnostics were unchanged. The installed binary was left in place. The native checks used an isolated test build.

Next, trace remote agent installation and authentication, including what a caller can recover after cancellation. Check linked log and inbox results against their local counterparts. Leave recording export to the format 6 branch. Keep broker identity independent of optional attribution on forwarded requests.

## Remote adapter installation and sign-in, December 15

At 969ee8b2, a missing machine produced the code ambiguous and a successful installation returned display text. The shared host now resolves the machine through the native settings reader and calls the Rust deployment service directly. The CLI and API share the scripts and decoder. A missing adapter check in the probe now stops deployment. The result identifies the canonical harness, pinned version, platform, adapter path and installation state. The catalog links that result to agent.auth.

The initial integration run caught a missing platform header in the new native resolver. After the fix the same case returned not_found. Both transport stages reported the MCP server as their parent. An offline npm stand-in exercised the actual install script in a home with spaces. Repeating the request through MCP and the native CLI reused the wrapper. Cancellation tests distinguish a stopped probe from an interrupted installation with unknown remote state.

The original cancellation path stopped the sign-in helper before the remote login received its signal. The helper now forwards cancellation, bounds the exit wait and checks approval files on directory notifications. The API separates the login exit from internal command statuses. A sign-in exit of 7 returned login_failed. A simulated login that handled termination exited 23 and one that ignored it exited 137. Both operations reported cancelled. Foreground and background checks kept the login transcript out of results and history.

Linux verification passed both builds, lint, strict application Clippy, 72 focused Rust tests, four MCP shell regressions, the eight approval scenarios and both shim tunnel checks. Strict core Clippy retained the same 10 diagnostics. A 122×38 ruler capture used send, wait, MCP step and peek alongside a simulated ACP pane. The receipt showed the reused adapter and login exit. The adjacent /bmux remote.list repeated the table inside JSON.

No live login, package download, physical second host or macOS run. Further checks should cover the duplicated default login command definitions, loss of a transport during publication and linked log and inbox results. The installer still stages directories with two renames and can leave an old directory if the second rename fails.

## Shared harness names and machine presentation, December 15

At de928fe2, installation accepted codex-acp and default sign-in rejected it before invoking the installed CLI. Default remote login now uses the Rust harness registry for names, aliases and arguments. The C helper passes the generated script to a separate shell so its own exit trap can remove the temporary browser wrapper. An explicit login command still overrides the default.

A local shim with a stand-in CLI accepted codex-acp and recorded the expected login argument. A Rust test exercised every built-in login with a stand-in executable and compared registry IDs and aliases. The agent interface now renders remote.list from structured machine rows. It offers the remote.add help method when the list is empty. The 122×38 capture showed the deployment receipt beside one concise machine entry. Reviewed the remote help excerpt at 80×24 and 48×16 and shortened it to fit the smaller view.

Linux verification passed both builds, 76 focused Rust tests, the MCP remote agent suite, the interface session suite, lint, diff checks and strict application Clippy. Strict core Clippy retained the same 10 diagnostics. These tests did not authenticate a real account. Continue with interrupted installation recovery and linked log and inbox result alignment.

## Interrupted deployment recovery, December 15

At 44d93160 a matching adapter left in codex.old triggered another npm installation. The shared archive and npm publication script restores a missing directory and checks the version under the lock. It attempts rollback on failure of the last rename. A hard stop can still leave staging files. Legacy directory locks lack a portable shell release event.

Both Linux builds, 77 focused Rust tests, the MCP remote agent regression, lint and strict application Clippy passed. Strict core Clippy retained the same 10 diagnostics. The offline archive check used a real tarball and digest. The npm test executed the restored wrapper after an injected rename failure and then updated successfully. A 122×38 ruler capture showed already_installed with npm disabled beside the simulated ACP interface. No physical disconnect, live registry download or macOS run. Next check the peer transport and linked log and inbox replies.

## Machine reads and transport ownership, December 15

Control calls now run the saved machine command directly. The native adapter shares the remote startup script with the compatibility command mcp _peer. The owner still serves MCP. The host resolves the saved command before accepting a background history read. The owner resolves the target when the request arrives.

Log snapshots, searches and received messages accept machine selection or a qualified target. Discovery links carry the owner to the next read and identify local waits. Identical names in two stores returned distinct process and execution references. The first masking test exposed an escaped quote in a synthetic secret. The API now masks decoded fields before calculating byte counts. The ruler capture at 122×38 showed both stores and the masked values beside a simulated ACP session.

The message test uses a delivered message log. A regular job correctly ignored the first test fixture, which had placed an entry in a broker queue. The cancellation test waited for the complete request, cancelled the operation and verified that the local transport exited. Both Linux builds, 77 focused Rust tests, five MCP regressions, lint, diff checks and strict application Clippy passed. Strict core Clippy retained the same 10 diagnostics.

Remaining work includes live linked log streams, reverse-only forwarding, compatibility with older owners and large encoded responses. The owner response limit includes JSON framing. Physical SSH and macOS remain unverified. The two history descriptions still mention command output for legacy paths. Leave record.export with the recording branch.

### Next goal

Preserve the selected store and execution across the remaining linked operations. Check how clients consume discovery links when an action only accepts local references. Exercise cancellation and reconnect with real owner connections. Keep handles bound to the host that owns them. Verify typed results and caller masking before exposing the same operations to scripting.

## Owner selection and restored waits, December 15

At 624cfb42 an explicit remote wait recovered a previous exit after recall and reconnection. The discovery link from process.observe lost the machine and the same wait failed with store_changed. Log links incorrectly limited waits to local targets.

The host now resolves the saved command before accepting a background owner action. Discovery uses the same rule for all machine selectors. The remote group manages registrations locally. Other actions with a machine selector use the owner. Links carry data.machine to compatible actions and flag local-only destinations. The process list links to observation. A background wait echoes a supplied execution at acceptance. A successful reply must confirm that exact execution.

Two stores had jobs with the same name. A new client followed links from observation, log snapshots, search and wait after the owner recalled its job. The original exit was 0 and the replacement exit was 23. A simulated owner returning the replacement for the old reference produced invalid_output. A different store returned store_changed. A 122×38 ruler image captured both waits and their historical flags beside the simulated ACP interface.

Linux verification passed both builds, 77 focused Rust tests, nine MCP regressions, lint, diff checks and strict application Clippy. Strict core Clippy retained the same 10 diagnostics. No physical SSH or macOS run.

### Next goal

Carry live log events from the registered owner through one open connection. Keep operation handles local to each host. Check the execution at the owner, mask output across chunk boundaries, verify cancellation and handle transport loss without switching to a later launch. Test older owners and the reverse-only path separately. Check owner deadlines on long background waits. Keep the recording branch independent.

## Live owner logs and waits, December 15

At f6ff1080 the host rejected an explicit machine on a follow and used the command stream for a qualified target. A background wait sent a foreground request to its owner. The shared dispatcher now keeps one owner connection for either operation. Each host owns its own handle. The caller receives the machine at acceptance. The following or waiting event reports the identity selected by the owner when available.

The MCP adapter shares the upstream stdio client. Pipe reads and writes observe deadlines. Cancellation wakes the client and stops the transport group. The owner and caller share the log decoder and publication checks. The caller verifies the owner's final identity and byte counts. A timeout initially returned a bare target. All owner replies now use the same target formatting.

With two local Backmux stores, cancelling a follow and terminating a second transport left the job running. A third reader followed the same execution through rename and exit. The indexed job kept stderr separate. A service used in the first experiment combined the streams. A synthetic secret split across events stayed masked. A simulated older owner without a log identity returned unsupported. A real reverse link without a saved command retained snapshot and follow output through the command adapter.

A 122×38 ruler capture beside the simulated ACP interface showed the live output and pending wait. After 35.45 seconds the wait returned exit 19. The final capture showed the masked value and separate stderr. Used send, wait, MCP step and peek. The installed coordination receiver stayed active. Its previous log reader exited with status 143 and monitoring resumed.

Linux verification passed both builds, 79 focused Rust tests, seven integration suites, lint, diff checks and strict application Clippy. Strict core Clippy retained the same 10 diagnostics. No physical SSH, macOS, idle interval over 570 seconds or installed older release was tested.

### Next goal

Check the remaining owner boundaries. Compare the encoded response limit for snapshots with the local stream limit. Check what a saved execution can recover when its machine registration changes between calls. Audit structured failures and owner result links for process inspection and lifecycle actions. Keep the recording branch independent.

## Registered owner log limits and restored waits

The old transport applied one 8 MiB command limit to the encoded MCP conversation. A 5 MiB stdout and 4 MiB stderr pair, a 3 MiB line of quotes and two 8 MiB streams all returned peer_unavailable. Search failed on the quoted line too.

Registered snapshots and searches now share the owner connection and negotiate structured replies. Only these dedicated connections increase the encoded frame limit after negotiation. Snapshot publication uses the local decoder, checks the owner's counts and applies the caller's mask. Search retains the owner's cursor. Responses use buffered JSON writes. The reader still buffers one bounded frame. Older text replies retain the 16 MiB frame limit.

Linux verification used two temporary stores and a local command transport. In a 122×38 Backmux workspace beside the simulated ACP interface, send, wait, MCP step and ruler PNG inspection confirmed all three snapshots, cursor 3145728 for search and output_limit for 9 MiB of stdout. A separate regression resumed after a caller mask changed the displayed line length. Cancellation during initialization reaped the transport. Changing a saved machine to a different store returned store_changed for foreground and background waits. Restoring the registration recovered the original result.

Both binaries built. The 79 focused Rust tests, seven integration suites, lint, diff checks and strict application Clippy passed. Strict core Clippy retained the same ten diagnostics. No physical SSH, macOS or installed older owner was exercised here.

The ACP v2 session setup and MCP-over-ACP draft use different scopes. The draft permits requests without conversation attribution. The internal API guide records the distinction. No draft transport was enabled.

### Next goal

Audit process inspection and lifecycle action results and discovery links on registered owners. Check missing fields and unavailable observations against the local service. Preserve the owner and execution on recovery, and keep work on recording format 6 separate.

## Process queries across registered owners

A 122×38 Backmux ruler capture beside the simulated ACP interface showed four rejected machine arguments. Qualified stats returned not_found for an existing job. The tree query reported command_failed for a stopped job. Inspection and ports lacked execution references.

The shared dispatcher now sends inspection, resource, port and tree requests to registered owners with either selector. Process observation links to the queries. Their links preserve the owner when observing the record or waiting on its execution. The native C adapter now fills the existing store field for every view. Rust copies identity and detail fields before closing the same snapshot. The info result keeps the scope label in store and supplies store_id separately. A missing record in the eligible native stores ends resolution without starting another command.

A regression with a quoted synthetic secret showed a masked record alongside inconsistent compatibility JSON. Inspection and statistics now render that JSON from the final masked fields. The test checks both representations and the replacement label.

Backmux send, wait, MCP step and peek confirmed matching execution references for both machine selectors. The stopped tree returned not_running. Tests also covered a live tree, background sample, missing records, null measurements, empty ports and waits reached through discovery. Both Linux binaries built. The 79 focused Rust tests and nine local integration suites passed. The locally skipped root fixture passed in an offline Podman container for personal and system records before and after launch. Lint, diff checks and strict application Clippy passed. Strict core Clippy retained ten existing diagnostics. Physical SSH, older peers and macOS remain unverified.

### Next goal

Check lifecycle failures against saved execution targets. Preserve the requested reference when a record disappears or the selected store changes. Test owner delivery and late cancellation before advertising remote termination links. Preserve the local-only scope until the remote outcome can be reported reliably.

### Owner termination and recovery

Registered owners resolve a name once before termination. The request and receipt must identify the same execution. Late cancellation preserves the receipt. A broken connection or mismatched receipt after dispatch returns termination_unknown with the owner and execution for follow-up. Local failures also retain explicit references. Local background acceptance by name still needs review.

Backmux send, wait, MCP step and ruler images confirmed the owner references and local failure details. Six shell suites and 79 focused Rust tests passed. The skipped system store fixture passed separately in offline Podman. Both binaries built. Lint, diff checks and strict application Clippy passed. Strict core Clippy produced the same ten baseline diagnostics. Physical SSH and macOS remain unverified.

### Project staging for local ACP brokers

The CLI and agent.start share opt-in staging through BrokerPlan and the broker launch adapter. Rust owns project identity, manifests, leases, review, previews, revision checks, publication and discard. The platform adapters integrate the sandbox and mount namespace. Ordinary shared launches remain the default.

Linux uses the descriptor-based [Bubblewrap mount pattern](https://github.com/containers/bubblewrap/blob/main/bubblewrap.c). Review remounts the merged view so the kernel interprets deletions and opaque directories. Backmux unmounts before writing to the source. [OverlayFS requires a stable source](https://docs.kernel.org/filesystems/overlayfs.html#changes-to-underlying-filesystems). Project locks coordinate staged brokers. Outside writers must leave the source alone.

The macOS path uses [clonefile](https://manp.gs/mac/2/clonefile) separately for regular files, rebuilds directories and links, and sets the harness working directory to the clone. Seatbelt grants access to that view and denies writes to the original. A missing clone capability or a cross-volume source fails setup. A Mac is still needed to verify this behavior.

The Linux policy test covers a Git project, ACP attachment to a simulated harness, shell edits, two brokers, restart, a binary file, previews, source conflicts, stale revisions, apply and discard. A mode-000 OverlayFS work directory initially prevented discard. Cleanup now restores owner access to private directories before removal. The parallel Rust test exposed a lock lingering after release. Explicit unlock and independent Git roots passed the final concurrent run. The restart test waits for ACP attachment because queue acceptance alone can precede harness readiness.

Backmux send, wait, MCP step and ruler images showed the restarted agent, host file checks, refusal messages and final publication beside the ACP interface. Inspected sandbox and ACP help at 80 by 24. A separate Linux storage check found only the edited file in the upper directory beside an unchanged 16 MiB source file. Directory usage measurement could not traverse the kernel work directory. Discard succeeded.

Both Linux binaries built. The 82 focused Rust tests, sandbox policy suite and six focused shell suites passed. The skipped system-store fixture passed in offline Podman. Lint, diff checks and strict application Clippy passed. Core Clippy retained its ten baseline diagnostics. One intermediate run failed the existing remote login fixture. The final run passed it without changes to that fixture.

### Next goal

Continue shared API alignment before Monty. Reuse the stage service for a permission-aware review interface and structured operations. Keep namespace changes in isolated workers. Test APFS and Seatbelt on macOS with a real adapter. Exercise large repositories, linked worktrees, interrupted publication, recovery when the source changes, and filesystem metadata. The current manifest hashes the tree, skips Git metadata and requires an unchanged source. Apply replaces files individually. It does not provide project-wide rollback. Changes and the agent permissions panel still need integration. Keep the separate recording worktree independent.

## Engineering review and repair checkpoint, December 16

The CLI dispatcher in `src/cli/main.c` now routes `provider`, `models`, `bmux`, and `acp test` through `bm_cli_operation` before usage rejection. `backmux_prepare_broker` validates `--agent` synchronously through `bm_acp_validate_agent` and `registry_detect::validate_local_agent_launch` before daemonizing `acp --serve`. `run_rust_acp_connect` resolves targets by name and prefix with `backmux_resolve_quiet`.

`Runner::recording_archive` resolves retained recording names in process through `ProcessSource::inventory` before falling back to `manager --json show`. `Runner::pane_action` and the `actions.rs` fallback omit the undocumented `mode` field to match `actions.json`. `AgentsPanel` loads provider catalogs asynchronously through an event-driven wake pipe, and `backmux interface --profile` honors `profile.cwd` and unique session names.

The interactive interface and print mode gate `initial_query` dispatch on requested model, permission mode, and profile settings. `ErrorContext` in `session_errors.rs` separates live request failures and routed authentication errors from startup adapter crashes.

`backmux_proc_for_each_child` scans `/proc/<pid>/task/*/children` on Linux with child PID deduplication. `acp/records.rs` and `acp/connection/record.rs` verify `boot_id`, `pid_ns`, and `proc_starttime_ticks` before marking a record running, and `purge.c` cleans orphaned `.acp.sock` and `.acp.lock` files.

`mux_copy_blit`, `mux_fx_apply_pane`, and `mux.c` freeze the active pane at mouse-down and pause effects while selecting. `holder.c` restricts its 250 ms loopback port scan to `SHIM_OAUTH_PORT` requests from `remote_agent.c`, while `oauth/tunnel.rs` and `acp/registry_net.rs` wait on `CancelPipe`, `poll`, `pidfd_open`, and `kqueue`. `help/search.rs` and `src/cli/specs.c` expand compound key terms and domain aliases for task discovery.

### Recording format boundary

`api/recording/source.rs` reports `unsupported_recording` for a timeline the current libth reader rejects as unsupported. A fresh run can preserve the old recording set under `<id>.thst.saved.XXXXXX`. References still identify the original run by start time. Verify the current PTY paths with [the production tests](../docs/terminal-history-benchmarks.md). A separate build-log checkpoint showed a trailing blank cursor row live and an extra line of earlier output at the top in `thst_text`. Check layout after the final newline.

### Recorded pointer

The [mouse checks](../docs/terminal-history-proposal.md#implemented-behavior) cover the exported HTML player.
The broker and remote shim use `record_moves_tick`. The compositor uses `CompositorCapture::mouse_timeout`.
Both wait for the earliest pending beat. The common stop time includes deferred pointer actions.
A rapid relaunch can therefore start later on the recording clock than the system time at launch.
