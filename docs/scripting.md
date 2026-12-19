# Backmux scripting and agent orchestration

Use the same operation names and structured arguments in local scripts, the native interface and the Model Context Protocol (MCP) broker.
This document defines the scripting design. Backmux tracks project tasks and runs native Monty scripts. Scripts can read by default. The caller can authorize individual local operations.

## What a project should let people and agents do

The design goal is a programmable workspace. A person, an agent or a saved script should be able to continue the same task.
The following workflow describes the proposed behavior. The sections below distinguish available operations from proposed ones.

1. Open the project from any linked worktree. Discover the available operations, participating agents, tasks and retained evidence.
2. Select a task. Let two agents use the same profile with different persistent messaging names.
   Give either agent a reusable skill for one step. The agent can continue with other work afterwards.
3. Delegate a step to an existing agent or launch one explicitly. Record the recipient, delivery receipt and eventual outcome separately.
4. Launch a test process. Bind the wait to that execution even if someone renames or recalls the process.
   Let the human move the pane or attach another view without changing task ownership.
5. Search the task from a different harness. Open a conversation excerpt, tool event or exact recorded screen with its original source.
   Preserve the distinction between a broker event, the interface that displayed it and a child's own output.
6. Resume a suspended script after the original worktree closes. Recheck access, recover the wait and report any missing evidence.
   A restart must never send the same instruction twice.

### Ownership and identity

| Concern | Design |
| --- | --- |
| Portable project | Use `.backmux/project.toml` for identity. Proposed project resources include agent definitions, skills, task descriptions, scripts, policies and layouts. |
| Local state | Keep credentials, private history, execution references, participation intervals and suspended interpreters in the owning store. Retain links to evidence under its existing retention rules. |
| Related projects | Keep submodules and independent checkouts distinct. Allow explicit relationships for authorized searches across projects and machines. |
| Agent | Give each participant a stable address independent of a pane, tab title, broker process, harness, model or conversation. A profile can launch several participants. |
| Launch | Resolve the harness through the registry. Keep reusable launch options separate from the agent's identity. Require explicit selection for automatic startup. Discovering a project must never launch a harness or grant access. |
| Context | Let a participant load selected evidence from another session into a new one. Keep the original session, provider route and authorship visible. Do not assume that another harness can resume private model state. |
| Terminal | Keep the process record, execution, recording run and foreground workload distinct. Registry recognition is a hint. Identify a historical writer only when there is evidence for it. |
| Authority | Bind the caller at the host. Treat stored prompts and tool output as evidence. Recheck permission for each action, including after a handoff. |

The [application interface](internal-api.md) owns operations and their results.
Expose the same named operations through the terminal interface, local client, MCP and native Monty bindings.
The host should provide discovery, typed arguments, structured errors, event delivery, cancellation and recovery.
Keep the broker, execution supervisor and recording reader responsible for their own state.
A scripted operation should call the same Rust service as its interactive counterpart.

### Delivery sequence

1. Establish project identity and preserve the origin of shared history across worktrees.
2. Add task selection and participation intervals to the caller context. Connect messages, delegated work, launches and recording positions.
   Support project-wide search alongside task filters. Decide whether task selection is optional or required per project.
3. Embed a read-only Monty client of the shared catalog. Exercise lookup, search, reconstruction and a recoverable execution wait.
4. Extend scripting to controlled terminal transactions, delegation and launch after testing partial delivery and recovery.
   Require explicit authorization to run any project script.
5. Extend attribution to supervised child output where available. Keep coverage gaps explicit.
   Coordinate any new recording interfaces with the libth maintainers.

## Find an operation

Start with `access.self` to identify the participant and project. Use `task.current` for the active selection.
Search with the same words in each client. For example, find the operation that waits for a handoff response.

| Client | Search | Inspect the arguments |
| --- | --- | --- |
| Local command | `backmux bmux bmux.help '{"query":"handoff wait_ms"}'` | `backmux bmux bmux.help '{"method":"task.activity"}'` |
| Interface | `/bmux bmux.help '{"query":"handoff wait_ms"}'` | `/bmux bmux.help '{"method":"task.activity"}'` |
| MCP broker | `backmux_catalog` with `{"query":"handoff wait_ms"}` | `backmux_describe` with `{"action":"task.activity"}` |
| Monty | `script.catalog(query="handoff wait_ms")` | `script.catalog(method="task.activity")` |

Each word must match part of the group, name, description or an input field name. Case and word order do not matter.
A query can contain up to 256 characters. Supply either `method` or `query` to the local and Monty catalogs.
Monty sees only the bindings enabled for that invocation. Include `script.catalog` in an explicit allowlist to search from a script.
A result link shows how to reuse a value. The destination checks permissions when called.
For example, local `screenshot` accepts text, ruler or JSON output. The MCP broker can also return a PNG attachment.

## Find agents and harnesses

Use `agent.list` to inspect running peers. Each entry in `peers` identifies a process.
Use its `id` with `process.observe` to get the current execution. Two processes can use the same harness.
Only the IDs in `brokers` identify running ACP brokers. A terminal peer marked `inferred` can be a foreground program inside a shell.
Backmux recognizes program and package names using built-in rules, configured names and the cached registry.
Recognition alone grants no permission to send input. A live shell can change its foreground program between reads.
History checks recorded launch arguments. A recording cannot prove which child produced a particular line.

Use `agent.harnesses` to inspect adapters without launching one. The optional `search` filters registry names and IDs.
A built-in name is valid even if the adapter is missing. The `local` array lists additional installed IDs for local delegation.
Pass a harness to `agent.delegate` only when requesting a new broker. Omit it when addressing an existing recipient.

## Identify the current project

Run `backmux bmux project.current` in a project directory.
The operation takes no arguments. The host supplies the working directory.
The result includes the project `id`, optional `name`, current checkout `root`, local history `scope`, `kind` and `manifest` path.

A Git checkout works without configuration. To give the project a portable identity, commit a `.backmux/project.toml` file at its root.
Choose an ID unique to your project. For example, a project called Example could use this definition.

```toml
id = "da018fdc-8d7f-4b61-ac53-ed51695e3fb8"
name = "Example"
```

Use 1 to 128 ASCII letters, digits, periods, underscores or hyphens for `id`.
The optional name accepts up to 160 UTF-8 bytes without control characters.
Backmux reads a regular file of at most 64 KiB. Reading the definition starts no agents or scripts.

Backmux uses the nearest ancestor with Git metadata or a project definition.
A linked worktree without a definition can use the primary checkout's definition.
Without a definition, `id` defaults to the local scope.
Outside Git, a definition groups directories under its root. Otherwise each working directory has its own scope.

### What shares history

Linked Git worktrees in the same Backmux store share history through their common Git directory.
Independent clones and submodules have separate local scopes, even with identical project IDs.
Moving or replacing the common Git directory can change the scope.
The scope controls project history discovery. Existing permissions for direct recording access still apply.

| Source | How Backmux determines membership |
| --- | --- |
| New local process or broker | The process record stores the scope at launch. A broker can specify a different working directory. A retained record spanning different scopes stays out of project search. |
| Older process record without a scope | Backmux checks the directory recorded for the process. A missing or reused path can lose or misattribute older evidence. |
| Supported local harness history | On discovery, Backmux remembers the session's association in the local store under `projects/`. A later search still needs the original transcript or database. |
| Adapter replay | The adapter chooses which sessions it reports for the requested directory. Backmux checks the returned paths against live project directories. |

Search local harness history before removing a worktree. Backmux cannot recover a directory association it never observed.
The local index stores hashes and scope associations. It also keeps matching Gemini directory paths because Gemini reports directory hashes.
Deleting a source can leave its association in the index. The index contains no conversation text.

## Search project history

Run these commands in the project directory. The default search reads local conversations and recordings without starting adapters.

```sh
backmux bmux bmux.help '{"method":"history.search"}'
backmux bmux history.list
backmux bmux history.search '{"query":"test failed","source":"recording"}'
backmux bmux history.search '{"query":"migration","source":"conversation"}'
```

Backmux searches the [local project scope](#what-shares-history) of the caller.
Use the full session ID returned by Backmux. A session ID selects a source within that project.

| Source | What Backmux reads | Can start an adapter |
| --- | --- | --- |
| `local` | Saved conversations and recordings | No |
| `recording` | Recorded terminal output, including available agent and interface recordings | No |
| `conversation` | Local broker messages and supported harness history files or databases | No |
| `acp` | Sessions reported by installed Agent Client Protocol (ACP) adapters | Yes |
| `all` | Local history and adapter sessions, including overlapping results | Yes |

Omitting `source` selects local history unless you pass an explicit `acp:` session ID.
Such an ID can reopen the adapter during a search, read or context request.
To limit adapter discovery, select a harness. For example, the following call can start the installed Codex adapter.

```sh
backmux bmux history.search '{"source":"acp","harness":"codex","query":"migration"}'
```

Backmux requests `session/list` and replays sessions with `session/load` or version 2 `session/resume`.
The adapter controls which sessions and messages it returns. Backmux searches the replay locally without sending a prompt.
Check `data.warnings` for unavailable sources. A failed request or incomplete source cannot establish that a phrase never occurred.

### Choose the evidence

| Need | Operation and result |
| --- | --- |
| Identify the source | `history.list` returns sessions ordered by update time. Use `data.sessions[].id`. |
| Find a phrase | `history.search` returns `data.matches`. Each match includes the session ID, source, working directory, harness, role and snippet. |
| Read nearby messages | Pass `session` and the zero-based `message` as `offset` to `history.read`. Decrease the offset for preceding context. |
| Read recent messages | Pass `session` and an optional `limit` to `history.context`. |
| See a recorded screen | Pass the complete `occurrence` object to `recording.reconstruct`. Use `data.lines` for the reconstructed text. |
| Inspect broker activity | Use `agent.events` for recorded protocol events. Conversation search covers user and assistant messages. |

Use `process` when present to identify the Backmux process record. The optional `program` gives the executable basename from that record.
An interface can run `backmux` while its attached broker runs a different harness.
Backmux checks the broker association, recorded arguments and locally cached registry information where available.
A label alone cannot identify the foreground process at a past instant or authorize message input.

A broker conversation, its recorded transcript and an interface recording can contain the same text.
Keep the source and session with each result. Two interface panes can show the same agent while retaining separate process records.
A program's private output pipes are outside this history unless their contents reach a recorded source.

### Follow a result

Check `status` before reading `data`. Use only links whose required fields exist on the selected row.
In particular, a screen match can lack a message offset. An overwritten logical line can have both references.
The offset reads the current line version. The occurrence selects the historical version in its recorded run.

For lists and searches, pass the numeric `data.next` back as `offset` with the same filters.
For reads, merge the fields of `data.next` into a new `history.read` request with the same session.
The optional `character` continues a long message. Clear it when the next cursor omits it.
A null cursor ends the page sequence. Concurrent writes can change result positions between calls.

This Python example runs with the installed command. It reconstructs the first indexed occurrence it finds.

```python
import json
import subprocess

def call(method, **arguments):
    output = subprocess.check_output(
        ["backmux", "bmux", method, json.dumps(arguments)], text=True
    )
    reply = json.loads(output)
    if reply["status"] != "ok":
        raise RuntimeError(reply)
    data = reply["data"]
    if data.get("warnings"):
        raise RuntimeError(data["warnings"])
    return data

def find_screen(phrase):
    offset = 0
    while offset is not None:
        page = call("history.search", source="recording", query=phrase, offset=offset)
        for hit in page["matches"]:
            if "occurrence" in hit:
                screen = call("recording.reconstruct", occurrence=hit["occurrence"])
                return hit["session"], screen["lines"]
        offset = page["next"]

print(find_screen("test failed"))
```

### Use the same operations interactively

- In the interface, use `/history phrase` to select a source. The picker shows one preview per matching source.
- Use `/bmux history.search '{"query":"test failed"}'` for individual results. Use `/bmux next` when offered.
- In the [MCP broker](mcp.md), call `backmux_call` with `target` set to `backmux`. Pass the operation as `action` and its object as `arguments`.
- For a background search, set `background` to true. Follow `operation.read` on that connection and use `operation.cancel` to stop the search.

Indexed recordings use the player's threaded search across recorded runs. Matching ignores case and normalizes whitespace and common punctuation.
Background counts can change while a run is being searched. Project search waits for completed results before assigning page offsets.
For interactive query edits on one recording, use the broker's `recording.search.open`, `recording.search.edit`, `recording.search.read` and `recording.search.close`.
Legacy logs and snapshots provide text offsets only. Page limits restrict returned results. They do not restrict searches to recent lines.

## Work on a shared project task

1. Run `backmux bmux access.self` to check the participant and project.
2. Run `backmux bmux task.list` to find existing work.
3. Use `task.select` with the task ID or create a task with `select` enabled.
4. Call `task.current` to check the selected task and the sequence where participation began.
5. Pass the same ID to `task.leave` when you finish. A stale request cannot end a different selection.

```sh
backmux bmux task.create '{"title":"Verify terminal search","select":true}'
backmux bmux task.current
```

Participation is optional. Selecting another task closes the previous interval in this project.
Each selection event has a sequence number. The corresponding leave event records that number in `detail.since`.
Repeating a selection leaves its interval intact. An open interval records the last selection. It cannot establish that the caller is still running.

### Who selects the task

The host supplies the participant. Requests cannot supply another participant's ID.

| Caller | Selection scope |
| --- | --- |
| Managed caller identified through process ancestry | The nearest running user process record and its execution when available. Renaming a record preserves the selection. |
| Local CLI or interface outside a managed process | The local account in this project. Independent outside shells share this selection. |
| Outside MCP client | One connection. Two connections with the same broker label have separate selections. |
| Monty | The invoking host. Scripts can read tasks and activity. Task changes require a direct client request. |

A broker label or an inherited `BACKMUX_ID` cannot prove process ancestry. An independent daemon can fall outside the managed process tree.
Task membership grants no process, message or recording privileges.
The private task database uses the local history scope. Linked Git worktrees share tasks. Copying the project manifest cannot import them.

### Review activity and follow work

Use `task.activity` with `task` set to the task ID. Events are ordered by `seq`.
Pass the last sequence as `after` to receive later events. To wait for new activity, set `wait_ms` to at most 60,000.
Backmux waits for database changes or cancellation. An empty page at the deadline leaves the cursor unchanged.

```sh
backmux bmux script.run - <<'PY'
current = task.current()
events = []
if current["task"]:
    page = task.activity(task=current["task"]["id"], after=current["since"], wait_ms=1000)
    events = page["events"]
events
PY
```

The application binds supported calls to the selection at submission, including background work.
The final reply can include a top-level `task` with the task ID, selection sequence and event number.
A `task_error` reports an attribution failure. Check the original operation result before considering another attempt.

| Operation | Evidence recorded when available |
| --- | --- |
| `process.launch`, `process.start`, `process.restart`, `process.recall`, `record.launch`, `record.relaunch`, `agent.start` | Execution reference, broker ID and result status |
| `pane.open`, `shell.open`, `interface.open`, `viewer.open` | Execution and placement status when the reply confirms a new launch. Focusing an existing process adds no receipt. |
| `agent.prompt`, `agent.steer` | Broker ID and the recorded session segment matching the attached session at submission |
| `step` | Execution reference and status. Use `request.read` for delivery evidence after a disconnect. |
| `message.send`, `agent.delegate` | Delivery status, recipient record, store and message ID. Starting a broker can also produce a launch receipt. |

A local provider connection or a new interface broker records an `agent.start` event when the caller has selected a task.
For a pane launch, check `detail.execution` even when `detail.opened` is false. Placement can fail after the program starts.
The activity log omits prompt text, message bodies and command arguments.
A delivery receipt confirms a delivery state. The recipient chooses its own task.
These records cover local application actions. Raw commands, remote forwarding and work performed inside a harness can bypass this path.
A host crash between an effect and its receipt can leave a gap.

### Follow a delegation

Select a project task before calling `agent.delegate`. Use a recipient process in the same local project and store.
Check the reply for `task.id`, `task.event` and `data.delivery.id`.
The event number identifies this handoff within the project. The message ID locates the text in the recipient’s history.

| Caller | Operation |
| --- | --- |
| Sender | Call `task.activity` with `task` set to `task.id` and `handoff` set to `task.event`. This filter returns only responses to that delegation. |
| Recipient | Call `task.inbox` from the receiving process. Read `events[].task`, `seq`, `revision`, `response` and `detail.delivery`. |
| Recipient | Pass the delivery’s `process` as `target` and its `id` to `message.received` to check message state and text. |
| Recipient | Call `task.select` with the task ID before accepting or reporting work. A decline requires no selection. |
| Recipient | Call `task.respond` with `task`, `handoff` from `seq`, the latest `revision` and `status`. Keep the returned revision for your next response. |

Use `accepted`, `blocked`, `completed` or `declined` for `status`. The last two close this delegation. A response leaves task selection unchanged.
A repeated identical response from the same participant with the same prior revision returns its existing receipt while it remains current.
After `handoff_changed`, refresh `task.inbox` before deciding whether to respond.
The inbox follows the recipient process record across executions. Responses identify the participant who reported them.
Backmux cannot independently establish whether the reported work succeeded.

Use `after` and `wait_ms` on `task.inbox` to wait for newer deliveries. Use `task.activity` to wait for responses to an existing handoff.
Pass `next` as `after` for more results. In the interface, use `/bmux next`.
A recorded delegation can outlive the message or its place in a queue.
A queued or withdrawn message can still have a delegation record. Ordinary messages and outside chat inboxes produce no task handoffs.

For a script, supply one approved `agent.delegate` request and its ID in `inputs.id`.
Allow `request.submit`, `request.read` and `task.activity`. This example waits up to five seconds for a response.

```python
request.submit(id=inputs["id"])
receipt = request.read(id=inputs["id"])["result"]
selection = receipt["task"]
task.activity(task=selection["id"], handoff=selection["event"], wait_ms=5000)
```

This example assumes successful submission and task attribution. After a failure, check `request.read` before taking further action.

### Search related sources

Use `task.link` with a task ID and a local `session` from `history.list` or `history.search`.
Include a recording hit's `occurrence` to retain the exact screen reference in the event.
Linking a source does not copy its contents or extend its lifetime.

Pass `task` to `history.list` or `history.search` to restrict the results to related local sources.
Backmux first checks project membership. It then considers explicit links, recorded prompt segments and process records associated through execution references.
A process can have multiple recorded runs. A session can contain work for several tasks.
Use the activity receipt or bookmarked occurrence for precise evidence. A source match alone cannot establish who wrote a line.

## Recover a local request

Use `request.submit` for a local `process.launch`, `step`, `message.send` or `agent.delegate` when a lost reply could lead to duplicate work.
The request ID identifies an attempt. The execution reference identifies a launch. A background operation ID works only on its original connection.

1. Run `backmux bmux bmux.help '{"method":"request.submit"}'` or describe `request.submit` through MCP.
   Check `argumentSchemas` for the methods and arguments available to this caller.
2. Call `request.id` and keep `data.id` before submitting. You can also generate 32 random lowercase hexadecimal digits.
3. Pass `id`, `method` and `arguments` to `request.submit`. For `step`, also pass `execution` from `process.observe` beside `arguments`.
   A stale execution prevents delivery. Messages resolve their recipient at delivery. Use the process ID to avoid reusing a name.
4. Check the original operation reply and its top-level `request`. If the reply is missing, call `request.read` with `id`.
   Set `wait_ms` to wait for a receipt. Backmux watches the directory for changes.
5. For a finished launch with an execution reference, pass `result.data.execution` to `wait` as `target`.

| Result | Meaning |
| --- | --- |
| `data.state` is `finished` | Check `data.result.status`. A timeout can include `data.result.data.delivery` equal to `sent`. |
| `data.state` is `unknown` | Dispatch may still be running. A crash or storage error can leave this state indefinitely. Inspect the process or inbox before acting. |
| `request_missing` | The ID has no visible reservation in this scope. A queued operation may still start. |
| `already_submitted` | The store has reserved this ID. A duplicate cannot dispatch another effect, even with changed arguments. |

Backmux publishes a private marker before dispatch. It records selected references, delivery evidence and status in a separate receipt.
Arguments, prompts, terminal frames and error messages stay out of these files. The original process or broker can retain its own history.
For addressed messages, `result.data.deliveries` follows the supplied recipient order, then the copy order. Check each status even when the request failed.
The store keeps the reservation indefinitely. Removing the files or switching stores loses duplicate protection.
Reads require the original local project scope, session label, caller type and access settings. Managed callers also need the same execution.
An outside MCP connection can reconnect with the same settings and ID. Keep request IDs private.
A direct command or a new ID can repeat an effect. A delivery receipt cannot establish that the recipient completed the work.

## Run a Monty script

Use `backmux bmux script.catalog` to list the available operations.
Pass `{"method":"history.search"}` to inspect one operation's arguments, example and result links.
The interface accepts the same JSON through `/bmux`. In MCP, use `backmux_call` with the action and its arguments.

The CLI also accepts Python on standard input. This example returns the first matching screen or null.
It passes the search phrase as data so quotes and newlines cannot change the Python program.

```sh
backmux bmux script.run - '{"inputs":{"phrase":"test failed"},"allow":["history.search","recording.reconstruct"]}' <<'PY'
page = history.search(source="recording", query=inputs["phrase"])
print(page["warnings"])
screen = None
for hit in page["matches"]:
    if "occurrence" in hit:
        screen = recording.reconstruct(occurrence=hit["occurrence"])
        break
screen
PY
```

For JSON clients, put the Python text in `source`.
Pass named arguments to application calls. Each successful call returns the operation's `data` directly.
The last expression becomes `data.value`. The reply also includes `stdout` and the ordered list of completed `calls`.
An application failure stops the script and preserves its status and error.
Use `background: true` on the MCP request for long waits. Follow progress with `operation.read`.
Cancelling the operation stops the script and requests cancellation of its active read. The observed process continues.

### Authorize a launch and wait

Get a fresh ID with `backmux bmux request.id`. Replace both copies of the example ID with that value.
This example runs `true` as a job and waits for that execution.

```sh
backmux bmux script.run - '{
  "allow":["request.submit","wait"],
  "inputs":{"build":"aa826460ba137d924b4887cc93b0a566"},
  "requests":[{
    "id":"aa826460ba137d924b4887cc93b0a566",
    "method":"process.launch",
    "arguments":{"mode":"job","argv":["true"]}
  }]
}' <<'PY'
job = request.submit(id=inputs["build"])
wait(target=job["execution"], when={"timeout_ms": 5000})
PY
```

Review every supplied request before running the script. The script can choose which requests to submit and in which order.
The parent validates up to 64 distinct requests before starting Monty. It keeps the arguments and binds the task and terminal execution.
Monty receives the permitted IDs through its catalog. It can select an ID once. It cannot replace the arguments.
If you specify `allow`, include `request.submit` to use `requests`. A script failure leaves earlier effects in place.
Use `request.read` to inspect each result independently.

To save the wait in this example, add `"pause_after_requests":"wait"` beside `"allow"`.
Backmux removes each submitted ID from the script catalog. After the last successful submission, it saves the interpreter before the next matching read.
A restored script can repeat the read. It cannot submit another request, even through a function it saved earlier.
Leave at least one of the 64 calls for the pending read. If the script skips a request or finishes before reaching that read, it returns its ordinary result without a checkpoint.

### Read the output of one execution

Use `logs.read` for separate `stdout` and `stderr` when the process uses pipes. Terminal output can combine both streams.
Use `logs.search` to page through masked lines. Run this example with a local process named `build` that records its exit.

```sh
backmux bmux script.run - '{"allow":["process.observe","wait","logs.search"]}' <<'PY'
job = process.observe(target="build")["execution"]
result = wait(target=job, when={"timeout_ms": 30000})
page = logs.search(target=job, query="error", limit=10)
[result["exit_code"], page["lines"], page["cursor"], page["eof"]]
PY
```

Reuse the target and filters with `cursor=page["cursor"]` for the next page.
An execution target starts at the current launch's boundary. A process name or ID includes earlier retained output.
After recall, a saved execution can still identify an exit. Log reads for a replaced execution return `run_changed`.
Use [project history](#search-project-history) to find an earlier terminal recording when available.
Each page opens a new snapshot. Offsets count masked UTF-8 bytes in standard output followed by standard error.
For stable paging, wait for completion first. Keep each reply within the interpreter's 4 MiB limit.

### Access and limits

The caller selects the script. Project discovery runs no scripts.
The optional `allow` array restricts the operations available for this invocation. An empty list allows computation alone.
When omitted, all available script reads are enabled. A script can inspect its own subset with `script.catalog()` if allowed.
The parent checks the caller's permissions and validates each call against the script schema and the application schema.

- `agent.list` reads running peers in the local store. `agent.harnesses` reads cached registry and installation metadata. Both can return information outside the project. Scripts need an explicit request grant to start a broker through delegation.
- Managed processes can use `task.inbox` for project delegations and `message.received` for their own process history across executions. Message history can include other projects.
- `project.current` and `history.list`, `history.search`, `history.read` and `history.context` use the caller's project. Scripts cannot start an ACP history adapter.
- `process.list`, `process.observe`, `logs.read`, `logs.search`, `screenshot`, `wait` and `recording.reconstruct` use the caller's local process and recording access. These operations can address records outside the current project. Omit them from `allow` for a project history query that requires no direct record access.
- Scripts cannot select remote machines, request PNG output or call the operating system directly. A caller-approved launch can run a program with the caller’s permissions.
- Each invocation uses an isolated interpreter in the Backmux executable. The host allows 64 application calls, 64 KiB of printed output and 4 MiB per interpreter message. The Monty execution limit is two seconds excluding time suspended in application calls. The worker also requests a five-second CPU limit and a 512 MiB address space limit.

### Resume an execution wait or screen lookup

Use `pause_before` for a script without requests. With requests, use `pause_after_requests`.
Both options accept `wait`, `request.read`, `task.activity`, `task.inbox` or `recording.reconstruct`.
Backmux saves the interpreter before the first eligible read.
A wait requires the execution object from `process.observe` or `process.launch`.
For example, replace `build` with a tracked process name.

```sh
backmux bmux script.run - '{"pause_before":"wait"}' <<'PY'
record = process.observe(target="build")
wait(target=record["execution"], when={"timeout_ms": 30000})
PY
```

Pass the returned `data.checkpoint` as `checkpoint` to `script.resume`. A fresh host can finish the pending operation and continue the script.
Each resume reissues the pending read. Earlier calls stay in the saved interpreter state.
A missing recording or unavailable execution returns the underlying operation error. Backmux never substitutes the latest run.
Use `script.discard` with the same ID to remove the checkpoint when finished.

The private Backmux store holds encrypted interpreter state, including inputs, earlier results and printed text.
Keep secrets out of scripts. The encryption key lives in the same private directory. Protect the entire store.
Restore requires the original project ID, local history scope, broker session label, access settings, vault revision and a compatible interpreter.
Managed callers also need the original process and execution identity.
A broker label identifies a configured session. It does not authenticate an agent across independent hosts.
A changed scope or vault can leave an inaccessible checkpoint on disk. There is no automatic expiry.
To prepare for a disconnect during a launch, save a separate observer script before submitting. Pass the request ID in `inputs`.
Pause before `request.read` and resume that observer after reconnecting. Check the receipt before waiting on the execution.
Backmux cannot resume an interrupted mutation or guarantee a receipt after a crash.
The [Monty investigation](architecture/F-Python.md) records the earlier experiments.

## Execution journal proposal

A script needs to distinguish the process Backmux launched from the program that wrote a matching line.
The [WSL2 trials](execution-coverage-20261217.md) show where those identities diverge.

Start with one explicitly supervised child inside an opted-in workload. Keep its live output available to the parent.
Give the child a separate [execution reference](../crates/backmux/src/api/execution.rs) through the existing launch service.
Link it to the parent execution and, when known, the broker session, task and tool call.
Use a sequence number for event ordering. Keep the execution ID opaque.

| Question | Evidence to retain |
| --- | --- |
| What ran? | Execution reference, approved command metadata, working directory, start time, completion time and exit code or signal |
| Where did the output come from? | Separately captured standard output or error, a combined terminal stream, or a harness report |
| Who wrote it? | The writer's execution reference only when independently established. Otherwise identify the recorded stream owner and leave the writer unknown. |
| What can a script reopen? | An existing recording occurrence or a reference to a retained output range |
| What might be missing? | Declared capture scope and observed gaps with their reasons and last confirmed positions |

Keep the journal as an index over retained evidence. Reuse Backmux's log and terminal recorders for the output.
Treat a stream outside the declared scope separately from output lost after capture began.
An unobserved private pipe cannot generate its own gap marker.

For the first test, have a synthetic parent collect a child's output through a supervised relay.
Compare the bytes received by the parent with an unrecorded run. Check normal exit, cancellation and early pipe closure.
Verify that the journal masks a synthetic secret split across writes while the parent receives the original bytes.
Exclude input, raw arguments and environment values from the journal.
Then test slow storage and explicit loss reporting before measuring overhead. No execution journal flag is implemented yet.

## Further coordination work

The [handoff tests](../tests/project_handoffs.py) cover a managed terminal, a simulated ACP harness and the MCP server supplied to it.
The [request tests](../tests/project_requests.py) exercise concurrent submissions, script failures, lost hosts and receipt recovery.
The [task tests](../tests/project_tasks.py) cover caller identity, background submission, reassignment, event waits and recorded session changes.
The [script tests](../tests/script_host.py) exercise read-only search, restore, unavailable recordings, cancellation and caller changes.

Open work includes attributing individual messages and terminal positions, recovering interrupted effects, and carrying authorized context between machines.
Keep an agent's messaging address independent of its profile, harness, model, conversation and pane.
