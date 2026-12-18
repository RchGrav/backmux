# F · Embedded Python and persistent scripting

The [native Monty client](../scripting.md#run-a-monty-script) now supports caller-approved requests and explicit checkpoints for reads. See [request recovery](../scripting.md#recover-a-local-request). The investigation below predates that implementation. After all approved requests succeed, `pause_after_requests` saves a pending read with no permission to submit. A disconnect before that point requires a check of the request journal.

## Earlier experiments

| Question | Result | Limit |
| --- | --- | --- |
| Can an external function receive a structured reference? | A Monty 1.7.0 session yielded the function name, call ID and a dictionary argument. | The probe used the Python binding. |
| Can a suspended call survive serialization? | A new checkout loaded the suspended snapshot and accepted a structured return value. An idle session dump retained variables for another checkout. | Both used the same version. |
| Can a managed process outlive a suspended interpreter? | A tracked native service stayed running. A new interpreter process recovered the outstanding call, re-read its Backmux record and returned exit 31. | An external fixture supplied the binding. No embedded Backmux module was added. |
| Can a stored process ID alone settle every old wait? | No. Recall of a silent service changed its exit from 19 to 42 under the same ID. | Current state lookup answered for the latest run. |
| Is the entire API available in process? | No. The [route audit](C-Internal-API.md) found 107 command-dependent typed actions on normal local routes. | Broker and remote messages are legitimate boundaries even after extraction. |

### Interpreter contract checked

We examined [monty 1.7.0](https://crates.io/crates/monty/1.7.0) at [46a2daa8](https://github.com/pydantic/monty/tree/46a2daa8a6273216bd3969d23576bfcfa998b460/crates/monty). The package declares Rust 1.98. The research build used Rust 1.100.1. Check release and cross-build toolchains before selecting that dependency. Backmux did not link Monty in this investigation.

- [REPL progress](https://github.com/pydantic/monty/blob/46a2daa8a6273216bd3969d23576bfcfa998b460/crates/monty/src/repl.rs#L708) can yield an external function, an OS call, a name lookup, pending future resolution or a completed value with the updated interpreter. Runtime errors can retain earlier mutations.
- [External progress](https://github.com/pydantic/monty/blob/46a2daa8a6273216bd3969d23576bfcfa998b460/crates/monty/src/run_progress.rs) supports supplying an immediate result or a pending future. The host supplies later values by call ID. A pending call ID identifies an interpreter request.
- [Dump format](https://github.com/pydantic/monty/blob/46a2daa8a6273216bd3969d23576bfcfa998b460/crates/monty/src/dump_format.rs#L64-L76) uses versioned framing. This release writes version 17 and accepts versions 13 through 17. It includes idle or suspended REPL state and supporting metadata. The published same-version compatibility contract excludes arbitrary development builds.
- The [crate guide](https://github.com/pydantic/monty/blob/46a2daa8a6273216bd3969d23576bfcfa998b460/crates/monty/README.md#L74-L130) distinguishes session dumps from serialization of one-shot run objects. Choose the persistent REPL model for an interactive environment. Preserve the interpreter release and host schema alongside the snapshot.

Monty supports a Python subset. The application can use explicit host functions and structured values immediately. Object syntax below is a proposed ergonomic layer. Validate method dispatch, type stubs, exceptions and supported syntax against the selected release.

### Recovery experiment

The fixture used a temporary personal store, a named pipe and a shell. A tracked service waited for a line from the pipe and exited 31. The host obtained its full ID from `info --json`. A Monty session received `p` as a dictionary containing local machine, user store and ID. The fixture evaluated this snippet.

```python
result = await wait_for_exit(p)
result["exit_code"]
```

1. At the external call the fixture saved the reference separately. It resumed the call as a pending future, dumped the waiting interpreter and ended that Python process.
2. A separate writer released the service. Backmux reported 31 through `wait --exit`.
3. A fresh Python process loaded the 2,451-byte snapshot and enumerated pending calls. The fixture read the record again using the saved ID.
4. It supplied `{"exit_code":31}` for the pending call. The snippet returned 31. A following expression still saw the original ID and the result.

This proves a narrow but useful property. The detached relationship can be recovered when the host retains the binding and the process record still denotes the same run. The fixture used Backmux commands solely as external test instruments. It did not exercise a Rust embedding, automatic event subscription, restore on another version or a remote reconnection.

### Counterexample and refinement

We launched `server -w` with a shell that exited 19 before a marker file existed and 42 afterwards. It printed nothing. We created the marker and recalled the same ID. In one trial, `info --json` changed only PID, PGID, SID and exit code. Both displayed start times and both log offsets matched. Waiting by the old ID printed 42. In a second trial we compared the stored records directly.

| Stored fact | First | Recalled |
| --- | ---: | ---: |
| `id` and `run_id` | `e2fd2ff9f5aa` | `e2fd2ff9f5aa` |
| `created_unix_ns` | 1797275239856162351 | 1797275239856162351 |
| `start_unix_ns` | 1797275239856162351 | 1797275239880279389 |
| `proc_starttime_ticks` | 476975 | 476977 |
| `log_start` | 0 | 0 |
| Exit | 19 | 42 |

[store/lifecycle.c:34](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/store/lifecycle.c#L34) hashes launch material on initial reservation. [store/record.c:96](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/store/record.c#L96) sets `run_id` from the ID. [runtime/start.c:691](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/runtime/start.c#L691) initializes the new start time while retaining creation time. [store/history.c](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/store/history.c) stores protection and identity metadata. Its name can suggest a full run journal to an unfamiliar reader.

**Design consequence.** Start with native start evidence to detect replacement. Verify its meaning for supervised workers and remote relay changes. Record the observed completion against the original binding before it can be overwritten. Detecting replacement alone cannot recover the earlier result. If the original exit is unavailable, report that fact. Reusing the replacement exit would silently complete the wrong script operation.

## Proposed host organization

A host owns a Monty session, a small table of resource references and the mapping from pending call IDs to Backmux observations or operations. Use existing stores, connections and policies through explicit caller context. Interpreter state should contain data and references. File descriptors, raw pointers, current controller rights, decrypted credentials and runtime futures belong to their owners.

| Monty yield | Host responsibility | Existing Backmux support |
| --- | --- | --- |
| Name or method lookup | Resolve an operation or object description and present relevant type information | MCP schemas and host descriptions |
| Immediate call | Decode named fields and reference types, call the owner and return structured data | Provider definitions, catalog and selected history queries |
| Long call | Submit work once and bind the yielded call to a waiter or operation | Console wait, event log, operation reader, search readiness |
| Futures ready to resolve | Supply completed calls by ID, retaining other pending work | Existing per-source cursors and cancellation callbacks |
| OS request | Use the execution environment's actual context and scoped I/O semantics | Existing native environment and runtime boundaries |
| Complete or exception | Preserve subsequent session state and record known effects | Existing atomic publication pattern plus a proposed session journal |

**Scheduling.** A script awaiting a screen must leave the compositor free to produce that screen. Queue owner-thread work, then return to the host scheduler. Use readiness descriptors or the broker's existing wait. [runtime/wait_record.c](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/runtime/wait_record.c) already rearms PID watches and falls back when watches are unavailable. Preserve this behavior. Do not run a blocking wait inside a pane callback.

### Durable suspension

Proposed checkpoint contents are the interpreter snapshot, session and host versions, caller and project references, resource bindings, pending calls and consumed event positions. Publish a consistent checkpoint under one generation. A single atomic file replacement can publish a manifest pointing to immutable payloads. Keep snapshot integrity and disclosure requirements consistent with the private state it contains.

| Interruption | Recovery behavior |
| --- | --- |
| Before dispatch | A persisted, unsubmitted request can be submitted. |
| During a query | Re-observe the bound subject and report freshness. Historical reads keep their original coordinate. |
| After possible launch, before receiving an ID | Reconcile with owner-side request evidence when available. Otherwise retain an unknown outcome. Blind relaunch can duplicate a process. |
| After sending input, before a wait completes | Retain delivery evidence and sequence. Continue observation without sending again. |
| After completion, before interpreter settlement | Supply the recorded result to the matching pending call. |
| After server loss | A volatile operation can be gone. Reconstruct only from a durable owner or report loss. |
| After session replacement or remote disconnect | Report replacement or current connectivity. A reconnect can restore observation without reacquiring control. |

Record intent for recoverable mutations and the owner's receipt as distinct facts. A client journal cannot make a remote effect atomic. A future owner-side request identity would help where measured duplicate effects justify it. Keep old CLI and protocol contracts intact.

### Proposed Python experience

The following examples are design sketches. The short form is suitable for a first experiment with explicit host functions.

```python
p = resolve_process("checks")
state = observe(p)
if state["exit_tracked"]:
    result = await wait_for_exit(state["run"])
```

An object layer could follow relationships without introducing a separate resource cache.

```python
bm.help("terminal")
editor = bm.processes.get("editor")
editor.console.help("step")
frame = editor.console.snapshot(format="png")
step = await editor.console.step(
    events=[{"key": "Down"}],
    when={"idle_ms": 150, "timeout_ms": 2000},
    observe={"format": "json"},
)
step.delivery
```

```python
job = bm.processes.launch(["make", "test"], io="log", track_exit=True)
outcome = await job.run.wait()
worker = bm.agents.get("reviewer")
turn = await worker.session.prompt("Explain the first failed test")
changes = worker.session.changes(compare="live")
```

```python
peer = bm.machines.get("lab")
remote = peer.processes.get("build")
view = bm.workspaces.current()
placement = await view.present(remote)
recording = remote.recordings.get(run=1)
hits = await recording.search("failed")
frame = recording.snapshot(at=hits.items[0].position)
```

```python
provider = bm.inference.providers.get("openrouter")
models = await provider.models(tools=True)
route = provider.route(model=models.items[0].id, offline=True)
trial = await bm.agents.get("codex-acp").test(route)
trial.scenarios
```

These sketches assume relevant capabilities, a matching resource and nonempty selections. Discovery should expose those conditions. Persistent resources should retain references across snippets. Changing a workspace or replacing an agent session should update their observations.

## Readiness verdict

Start with structured reads, one terminal transaction and a tracked process wait. Test replacement and partial delivery before extending suspension to launch, delegation or billed inference. The hard dependency is reliable evidence about effects outside the interpreter. Monty's suspension features already address the interpreter half of that problem.
