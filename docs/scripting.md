# Backmux scripting and agent orchestration

Use the same operation names and structured arguments in local scripts, the native interface and the Model Context Protocol (MCP) broker.
This document defines the scripting design. The history operations below work today. Embedded Python and task tracking remain proposals.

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

## Embedded command design

The proposed Monty host will expose selected [application operations](internal-api.md) as Python calls.
The Rust application owns dispatch, validation, authorization, cancellation and event delivery.
Keep operation names, schemas, examples and result links in the [action catalog](../crates/backmux/src/api/actions.json).
The script host must expose only the operations granted to its caller. The script cannot grant itself access by supplying another agent's ID.

The following syntax illustrates the proposed binding. Backmux does not yet run this code.

```python
page = history.search(source="recording", query="test failed")
for hit in page["matches"]:
    if "occurrence" in hit:
        screen = recording.reconstruct(occurrence=hit["occurrence"])
        break
```

1. Resolve the operation against the caller's catalog. Validate named arguments before dispatch.
2. Return structured data for success. Preserve warnings and return distinct errors for cancellation, expiry, denial and timeout.
3. Suspend on pending work. Resume on an event from its owner. Closing a view must leave independent processes running.
4. Save the project, caller, script version, pending call ID and durable references with a suspended script.
5. Recheck access and reference lifetimes on restore. Reopen retained recordings by occurrence and resolve executions by their execution references.
6. If a launch or delivery outcome is unknown, reconcile it with the owner before retrying. Never replay a mutation solely because the interpreter restarted.

Search handles, operation handles and attached controllers belong to live connections.
Exclude credentials, file descriptors and native pointers from saved scripts.
The [Monty investigation](architecture/F-Python.md) records the interpreter experiments and remaining recovery work.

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

## Task coordination proposal

Keep the harness, agent profile, running agent, pane, conversation and task distinct.
One profile may start multiple agents. A task can span agents, models, sessions and ordinary processes.

1. Select or create a project task. Bind the authenticated caller and its execution to the task for a recorded interval.
2. Associate new messages, launches and recording positions with that interval. Preserve the original process and session references.
3. Delegate through the existing `agent.delegate` action. Record the delivery receipt separately from task completion.
4. Let the recipient retrieve authorized context by task or project. Treat previous output as evidence and require current authorization for actions.
5. On reassignment, close the prior interval. Keep earlier evidence searchable with its original attribution.

Open questions include concurrent task assignments, retention after a recording expires and consent for sharing context between projects.
The first embedded milestone is a read-only search followed by reconstruction.
Its acceptance test must cover a restored script, an expired recording, cancellation and a change in caller access.
