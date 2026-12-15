# D · API cohesion and consolidation design

**Proposal.** The names and types below describe an internal design. [C](C-Internal-API.md) describes today's interfaces. The first deliverable should be a direct, typed path for an existing terminal operation. That path would prove a script can share behavior with current callers.

## Where to place the API

Move reusable work one level below the adapters that currently parse commands and render results. Start with the existing Rust host's lifetime. Give it explicit access to the native services it needs and to retained connections. Keep long-lived state with the component that already owns it.

```mermaid
flowchart TD
    Native["Native and Docker parsers"] --> Ops["Typed operations and caller context"]
    MCP["MCP and bmux adapters"] --> Ops
    App["Interface and Python host"] --> Ops
    Desc["Operation descriptions"] --> Native
    Desc --> MCP
    Desc --> App
    Ops --> Local["Store and native runtime"]
    Ops --> Live["Console and compositor clients"]
    Ops --> Agent["ACP and inference"]
    Ops --> History["History and recording readers"]
    Ops --> Peer["Remote peer"]
    Peer --> Remote["Operations on owning machine"]
```

An operation can call an in-process service, a broker or a peer. Only the adapter should care about a CLI spelling. Keep helper processes where the process boundary carries meaning. Examples include execution inside a shell, the remote holder, the sandbox relay and an upstream tool server. Replacing their isolation with library calls would change behavior.

## Identity rules

| Proposed type | Minimum useful fields | Binding rule |
| --- | --- | --- |
| `MachineRef` | Stable linked ID where available, display name, connection kind | Keep a configured transport without a peer ID explicitly unresolved. A rename changes a label. |
| `StoreRef` | Machine, personal owner or system scope, resolved store identity | Preserve selection at operation time. Do not recalculate from the next caller's effective UID. |
| `ProcessRef` | Store and full record ID | Durable through rename and ordinary recall. A refreshed lookup can return missing. |
| `RunRef` | Process and a persisted run discriminator | Pin waits, screen input and exit to the intended incarnation. Preserve existing run evidence until a durable discriminator exists. |
| `ConsoleRef` | Run, endpoint and current broker evidence | Reopen by record and check current run. Keep descriptors transient. |
| `TerminalRef`, `PaneRef` | Machine, terminal handle, map and observed assignment | Re-observe after a transfer. A coordinate identifies a place. A process identifies its occupant. |
| `LayoutRef` | Owning machine, configuration owner and name | Load into a selected terminal and zone. Record per-member effects. |
| `BrokerRef`, `SessionRef` | Scoped ACP broker, harness session ID and log segment | A replacement starts a new conversation boundary. An observer is a separate connection. |
| `MessageRef`, `TurnRef` | Sender and message ID, or session and request ID | Preserve producer scope for replies and cancellation. |
| `RecordingRef`, `Position` | Recording owner, recording run, stream and exact coordinate | Retain native operation order, logical versions and span timing. A recording run is not automatically a process generation. |
| `ProviderRef`, `ModelRef`, `Route` | Endpoint ID, provider-qualified model, credential reference, mode and applicable budget | Attach route evidence to a broker. Keep the live gateway separate from its saved definition. |
| `OperationRef` | Owner instance and existing operation ID, or durable journal key | A stale `O1` must never resolve to a new server's first job. |

**Open identity decision.** Today's record already contains boot, PID, start, session and log evidence. An empty-output recall can reuse a log offset and the stored `run_id`. [The recovery experiment](F-Python.md#counterexample-and-refinement) found that the nanosecond start changed. A restarted worker can share the same record. A shim reconnect can change the relay while preserving a remote run. First document when each event starts a new incarnation. If existing metadata cannot distinguish them durably, assign a generation at launch publication. Preserve a distinct attempt counter for supervision. A process-following subscription can cross generations explicitly. An exit wait stays bound to one.

**Resolution.** Accept names, ID prefixes, places and qualified targets at the boundary. Return the resolved reference and how it was selected. Preserve ambiguity with candidate references the caller can already see. Keep the current context-sensitive order for bare CLI operands. A task requesting a pane by place can choose to follow that place. A task sending input to a program should bind the observed occupant.

## Capability domains

Operations below are examples of organization. Keep today's public names, output and policy. An operation domain does not imply a new daemon, protocol or process.

| Domain | Proposed calls | Existing owners to reuse | Important result |
| --- | --- | --- | --- |
| Processes | `list, resolve, create, launch, observe, recall, restart, signal, wait, exec` | [runtime/start.c](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/runtime/start.c), [runtime/state.c](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/runtime/state.c), [runtime/exec.c](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/runtime/exec.c) | Process, run, streams, tracking capability, exit or unknown |
| Records | `inspect, set, save, protect, remove, list_runs` | [runtime/manager.c](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/runtime/manager.c), [store/session_list.c](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/store/session_list.c) | Recipe, inventory, coverage and retention effects |
| Logs | `read, follow, search` | [runtime/logs.c](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/runtime/logs.c), [runtime/indexed_log.c](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/runtime/indexed_log.c) | Stream, offset, time, gap, continuation |
| Consoles | `snapshot, send, wait, step, resize, attach` | [console/control.c](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/console/control.c), [mcp/screen.rs](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/crates/backmux-core/src/mcp/screen.rs) | Frame or image, delivery and output sequence |
| Workspaces | `terminals, snapshot, focus, move, swap, detach, set_view, save_layout, load_layout` | [workspace.rs](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/crates/backmux-app/src/workspace.rs), [console/mux_workspace.c](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/console/mux_workspace.c) | Map, holder, visible geometry and member outcomes |
| Machines | `list, register, check, link, unlink, present, return` | [runtime/remote_cmd.c](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/runtime/remote_cmd.c), [runtime/linked_held.c](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/runtime/linked_held.c) | Peer identity, transport, owner, hold generation |
| Agents | `discover, prepare, install, probe, start, delegate` | [acp/registry.rs](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/crates/backmux-core/src/acp/registry.rs), [mcp/discovery.rs](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/crates/backmux-core/src/mcp/discovery.rs) | Registry identity, installation evidence, broker reference |
| Sessions | `join, release, resume, prompt, steer, cancel_turn, configure, events, close` | [mcp/agents.rs](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/crates/backmux-core/src/mcp/agents.rs), [acp/client.rs](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/crates/backmux-core/src/acp/client.rs) | Observer or controller, segment, turn and stream |
| Messages | `send, receive, follow, reply` | [runtime/inbox.c](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/runtime/inbox.c), [acp/server_msg.rs](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/crates/backmux-core/src/acp/server_msg.rs) | Recipient, delivery kind, ID and reply evidence |
| History and changes | `find, read, context, diff` | [history/mod.rs](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/crates/backmux-core/src/history/mod.rs), [changes_inbox/model.rs](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/crates/backmux-core/src/changes_inbox/model.rs) | Project, source, range and recorded or live comparison |
| Recordings | `open, seek, snapshot, search, refine, export` | [src/ffi_rec.rs](https://github.com/RchGrav/libth/blob/5a5a774c3414731e7072b08f5d5144b487bdb73c/src/ffi_rec.rs), [src/ffi_search.rs](https://github.com/RchGrav/libth/blob/5a5a774c3414731e7072b08f5d5144b487bdb73c/src/ffi_search.rs), [runtime/manager_recording.c](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/runtime/manager_recording.c) | Exact position, generation, coverage and artifact |
| Inference | `providers, models, route, test, connections, usage` | [bmux/api.rs](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/crates/backmux-core/src/bmux/api.rs), [bmux/evaluation.rs](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/crates/backmux-core/src/bmux/evaluation.rs) | Configuration, cached or fresh model evidence, scenario and cost |
| Execution context | `credentials, policy, network, inspect_runtime` | [vault/mod.rs](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/crates/backmux-core/src/vault/mod.rs), [acp/server_policy.rs](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/crates/backmux-core/src/acp/server_policy.rs), [runtime/network_cmd.c](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/runtime/network_cmd.c) | References, configured values and observed enforcement separately |
| Tool servers and operations | `describe, invoke, read, cancel` | [mcp/upstream.rs](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/crates/backmux-core/src/mcp/upstream.rs), [mcp/operations.rs](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/crates/backmux-core/src/mcp/operations.rs) | Bound owner, progress, partial effects and completion |

Use singular operation identifiers in metadata, such as `console.step`. Object collections in Python can remain plural. Keeping `console` for program I/O and `terminal` for a displayed workspace avoids a costly ambiguity. A provider connection is an inference route, while a machine connection is a transport.

## The first concrete service

Proposed signatures use descriptive shorthand.

```text
resolve(context, selector) -> Resolution<ProcessRef>
observe(context, process) -> ProcessObservation
snapshot(context, run, FrameOptions) -> Frame
send(context, run, InputEvent[]) -> Delivery
wait(context, run, Condition, since?, deadline?) -> WaitOutcome
step(context, run, InputEvent[], Condition?, FrameOptions?) -> StepOutcome
```

`Context` carries invoking and effective identities, resolved store, machine, current terminal, sender, role, existing policy context and cancellation. Supply these facts at the boundary. The host should not modify process-wide cwd, environment or terminal descriptors for each request.

`InputEvent` retains text, paste, named key and mouse variants in order. `FrameOptions` reuses current text, JSON, ruler, PNG, alternate-screen and presentation controls. `Condition` preserves match, regex, idle, exit and timeout behavior. `Delivery` records the target, delivery state and pre-input sequence. A wait consumes the sequence from the same run. Observation remains independently optional.

**Example result from the proposed service**, based on the [observed partial outcome](C-Internal-API.md#measured-partial-success). It omits the other screen rows.

```json
{
  "target": {"machine":"local","store":"user","id":"aa1287d30c0a"},
  "delivery": {"state":"sent","before_seq":28},
  "wait": {"state":"timeout","timeout_ms":240},
  "frame": {"output_seq":39,"rows":24,"cols":80,"excerpt":["unsubmitted"]},
  "error": {"phase":"wait","code":"timeout","effect":"input_sent"},
  "related": ["console.snapshot","console.wait"]
}
```

Here 240 ms represents the requested wait limit. Actual elapsed time should come from a clock. A caller can inspect or continue waiting. A blanket retry of `step` repeats the input.

**Execution plan.** Factor typed request and response extraction out of [runtime/screen_cmds.c](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/runtime/screen_cmds.c). Keep the console protocol and its control client. Resolve once through an explicit native context. Reuse current identity checks at delivery. Share the ordered orchestration now in [mcp/screen.rs](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/crates/backmux-core/src/mcp/screen.rs). Format only at the edge. A current local step can involve info, send, wait and peek command children. The intended direct path removes those executions. Measure broker calls and process starts separately before combining wire operations.

### Launch contract

Use a `LaunchSpec` with argv, working directory, environment edits or source, I/O kind, initial size, input ownership, attachment, exit tracking, restart, removal, host, policy and secret references. Preserve environment absence versus an explicit empty value. Retain OS-native bytes until the adapter specifies text conversion. Keep store selection an explicit decision derived from caller and arguments.

| Adapter | Map into the shared operation | Preserve on return |
| --- | --- | --- |
| Docker `run -d` | Detached, tracked ordinary execution, quiet formatting | ID only, Docker error mapping |
| Native `server` | Detached ordinary execution, tracking selected by flags and required work | Native startup detail and unavailable exit when untracked |
| Interactive `call` | Attached PTY with initial dimensions | Terminal ownership and handback |
| MCP `process.launch` | Existing detached choices and action field constraints | Existing structured reply, including a failure to identify an apparent launch |
| Python launch | Explicit spec or documented convenience constructor | Reference and tracking evidence immediately, later completion by run |

Extract result production before trying to embed startup. [cli/docker_run.c](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/cli/docker_run.c) retains translated argv statically. [runtime/start.c](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/runtime/start.c) uses launch-specific failure paths. The current executable can change directory and own signals. A multithreaded host cannot assume these are ordinary reentrant function calls. Retain worker process boundaries where child setup requires them. A typed worker request differs from parsing a human command transcript.

## Results, errors and events

1. A synchronous query returns its value, source, scope and relevant coverage. Distinguish redacted, inaccessible, absent, ended and unknown. Avoid sending empty metadata for unaffected cases.
2. A mutation reports acceptance and observed effects. A multi-target action retains one outcome per target. A transport failure after submission can leave the outcome unknown.
3. A task that outlives the request returns an operation reference. A completed submission can contain a queued message. The message's subsequent delivery belongs to the message owner.
4. Preserve native cause, phase and status. Adapter mappings are projections. A launcher's status, child exit, signal, MCP error, user cancellation and deadline are different values.
5. A large frame or export can travel separately. Return content type, dimensions, scope and retrieval lifetime. Avoid re-encoding a PNG into text for each internal hop.

Use existing readiness sources. A proposed event carries `source, subject, kind, cursor, payload` and an optional originating operation. Order is local to the producer. An ACP segment offset, log offset, output sequence and playback position cannot be sorted as one clock. For example, correlate `turn.completed` with `changes.observed` by session and request when available. A later disk read still has its own observation time.

| Existing producer | Retention and recovery proposal |
| --- | --- |
| Console output | Wait after sequence or return a fresh frame on discontinuity. Report run replacement. |
| ACP event segment | Read from segment and offset, signal replacement and preserve replay behavior. |
| MCP operation | Keep current bounds and truncation reporting. Add owner identity in the common service. A server restart can invalidate the reference. |
| Recording search | Return generation, page and exhaustion separately. Refresh a stale page from the active query. |
| Remote holder | Keep applied spool position, input acknowledgement and ownership generation separate. |

`cancel_operation` ends or requests cancellation of the operation it names. `cancel_turn`, `release`, `detach` and `stop` retain their actual effects. Closing an interpreter should release its client resources. Process lifetime continues under the original launch contract.

## Authoritative descriptions

Start with the fields already in [mcp/actions.json](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/crates/backmux-core/src/mcp/actions.json). Add result variants, owner, locality, lifetime, related operations, relevant errors and examples alongside the implementing domain. Retain command-specific syntax in [cli/specs.c](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/cli/specs.c) and the Docker parser. Generate an index from the association between operations and adapters. The compiler can check that a described action has a handler. Behavior still needs executable fixtures.

For `console.step` the descriptor would point to the existing event schema, optional wait and observation fields, and success, partial and failed delivery examples. The CLI can link the three relevant commands. MCP can expose `step` under its existing discovery rules. Python can show only operations applicable to the resolved object. This shares facts while preserving different grammars. [E](E-Discovery.md) tests that distinction against actual context sizes. [F](F-Python.md) applies it to suspended work.
