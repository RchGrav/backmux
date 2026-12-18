# H · Implementation roadmap

The [current implementation](../internal-api.md#consolidation-record) includes native Monty, caller-approved requests and recovery of suspended reads.
The stages below describe the earlier research baseline and proposed verification work. See [scripting](../scripting.md) for supported operations and limits.

## Dependencies

```mermaid
flowchart TD
    F0["0 Preserve contracts"] --> F1["1 Context and run identity"]
    F0 --> F2["2 Operation descriptions"]
    F1 --> F3["3 Terminal transaction"]
    F1 --> F4["4 Launch and wait"]
    F1 --> F5["5 Session and route services"]
    F3 --> F6["6 Completion and recovery"]
    F4 --> F6
    F5 --> F6
    F2 --> F7["7 Monty read and call"]
    F3 --> F7
    F7 --> F8["8 Persistent script"]
    F6 --> F8
    F8 --> F9["9 Extend by domain"]
```

The diagram shows dependencies for the full milestone. A local wait experiment can precede agent work. Independent readers can be exposed when their context and results are clear. The [evidence ledger](Evidence.md) identifies which existing tests need a different execution environment.

## Foundational work

### 0 · Record adapter contracts while development continues

**Current.** [cli/specs.c](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/cli/specs.c), [cli/docker_run.c](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/cli/docker_run.c), [mcp/actions.json](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/crates/backmux-core/src/mcp/actions.json) and [bmux/api.rs](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/crates/backmux-core/src/bmux/api.rs) each define part of the surface. The [command](Command-routes.md), [action](Action-routes.md) and [host](Host-methods.md) tables pin their behavior at the research revision.

**Change.** Capture fixture requests and outputs for the four launch modes in [B](B-Contributions.md), direct and broker MCP, and host calls. Record stdout, stderr, process exit, tool errors and observable stored effects separately. Annotate deliberate differences. Update the coverage matrix against the engineering branch at the point of implementation.

**Verify.** Start with [tests/test_docker.sh](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/tests/test_docker.sh), [tests/test_help.sh](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/tests/test_help.sh) and [tests/test_mcp.sh](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/tests/test_mcp.sh). Include command-named programs, repeated flags, empty arguments, combined short options, multiple targets and a child exiting with a CLI error number. Compare original and refactored adapters on independent temporary stores.

### 1 · Make context, evidence and ownership explicit

**Current.** [access/invocation.c](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/access/invocation.c), [runtime/start_store.c](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/runtime/start_store.c), [runtime/state.c](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/runtime/state.c), [store/record.c](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/store/record.c) and [bmux/providers.rs](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/crates/backmux-core/src/bmux/providers.rs) select different parts of context. Current IDs alone cannot bind a wait across recall.

**Change.** Introduce explicit caller and resolved resource values at the service boundary. Retain machine, store, effective and invoking identities, display context, broker and native run evidence. Expose an observation through one copied result. Compare native start evidence across recall, supervised retries and shim reconnect before choosing any new field. Keep existing state paths.

**Verify.** Repeat the silent 19→42 case, rename during observation, a fast exit, stale PID, a surviving session child, foreign namespace and XDG path change. Use the privilege lanes in [docs/CI-PARITY.md](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/docs/CI-PARITY.md) for home-contained and outside-home targets. Compare public and private rows. Test a stored old record missing optional fields.

### 2 · Share discovery facts

**Current.** [runtime/help_reader.c](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/runtime/help_reader.c) and [core/help.c](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/core/help.c) personalize command pages. [mcp/catalog.rs](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/crates/backmux-core/src/mcp/catalog.rs) validates action schemas. The Rust host returns name and description pairs. The Rust-first provider topics are hard to reach through general help.

**Change.** Associate each operation with its owner, inputs, output variants, lifetime, example, applicable adapters and related calls. Begin with observe, wait, step and provider list. Derive links, schema fragments and Python type stubs. Keep command grammar and task-specific writing in their existing owners.

**Verify.** Repeat the four-reader measurements and 360 description requests in [E](E-Discovery.md). Replay valid and invalid examples against handlers. Compare previously advertised tools, unknown-topic handling, inside reply guidance and the operator primer. Measure bytes and successful actions per task.

### 3 · Extract one complete console transaction

**Current.** [mcp/screen.rs](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/crates/backmux-core/src/mcp/screen.rs) orchestrates child commands around [runtime/screen_cmds.c](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/runtime/screen_cmds.c). The broker already separates control traffic from attachment.

**Change.** Extract a nonprinting console client with typed delivery, condition and frame results. Keep the broker message format. Move the current ordering into one common operation. Adapt CLI and MCP formatting independently. Use a copied image buffer or an owned result handle.

**Verify.** Reproduce sequence 7→28→39 with the [fixture](C-Internal-API.md#measured-partial-success). Compare input bytes and count actual deliveries. Test resize, alternate screen, disabled mouse, large images, ended target, broker replacement and FIFO fallback. Compare program and compositor screenshots. Measure process starts, broker requests, copied bytes and elapsed time.

### 4 · Separate launch planning from publication and waiting

**Current.** [runtime/start.c](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/runtime/start.c) combines mode selection, child setup, handshakes, log handling and record publication. [runtime/child_env.c](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/runtime/child_env.c) prepares global state. [runtime/wait_record.c](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/runtime/wait_record.c) has event-driven waiting and platform fallbacks.

**Change.** Return an owned launch plan and a typed receipt containing the selected store, record, run, I/O mode and exit-tracking evidence. Keep native fork, descriptor and terminal work behind a narrow interface. Preserve a dedicated worker where process-global setup still requires one. Keep supervision responsible for its own workers.

**Verify.** Compare detached tracking and quiet output, initial dimensions, exact argv, inherited and sourced environment, cwd, launch failure, group cleanup, restart exhaustion, recall and removal. Check that a plain native service gains no resident helper. Gather descriptor counts and memory for each mode before and after.

### 5 · Move session and inference operations below their adapters

**Current.** [bmux/api.rs](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/crates/backmux-core/src/bmux/api.rs) depends on MCP and UI entry points. [mcp/agents.rs](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/crates/backmux-core/src/mcp/agents.rs) retains connections. [acp/server_handshake.rs](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/crates/backmux-core/src/acp/server_handshake.rs) owns recovery. [bmux/gateway/harness.rs](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/crates/backmux-core/src/bmux/gateway/harness.rs) stores the broker route.

**Change.** Share the ACP client and observer/controller logic among the UI, MCP and host. Separate installation, route preparation, broker launch, session join and model-use evidence. Retain the sandbox spawner and registration behavior explicitly. Expose requested and observed execution context separately. Keep provider secrets with their existing owners.

**Verify.** Exercise version negotiation, recovery into the same segment, replacement, relayed messages, controller transfer, steering, cancellation and queue recovery. Compare tool IDs and fragmented streams using [bmux/gateway/tests.rs](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/crates/backmux-core/src/bmux/gateway/tests.rs). Use offline evaluations, mock endpoints, missing price, interrupted stream and usage persistence failure. Check project read and edit capability under actual platform setup.

### 6 · Define operation completion and resumption

**Current.** [mcp/operations.rs](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/crates/backmux-core/src/mcp/operations.rs) retains bounded volatile updates. [acp/event_log.rs](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/crates/backmux-core/src/acp/event_log.rs) has durable segments. [runtime/shim_apply.c](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/runtime/shim_apply.c) tracks remote progress. Each source has different recovery semantics.

**Change.** Provide owner-bound operation references, event cursors, delivery evidence and terminal outcomes. Reuse owner readiness signals. Persist only the pending script bindings and effects needed for recovery. Keep volatile jobs explicitly volatile. Retain per-source sequence and gap semantics.

**Verify.** Exercise completion before subscribe, after a page truncates, during cancellation and across server replacement. Interrupt after launch publication, message receipt and input delivery. Observe whether a result can be recovered or must remain unknown. Check idle wakeups against [tests/test_event_waits.sh](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/tests/test_event_waits.sh).

## Python milestone

### 7 · Embed the smallest useful host

**Current.** [F](F-Python.md) establishes standalone snapshot and external-call behavior. The application already uses Rust archives and callbacks. Neither a Monty integration nor the proposed Python objects exist at the pinned revision.

**Change.** Use a persistent Monty session with structured calls for discovery, process observation, console snapshot and step. Decode results without parsing CLI text. Schedule live terminal work on its owning thread. Deliver owned values and image references. Generate stubs from the same definitions as the other interfaces.

**Verify.** Run the unfamiliar-agent sequence with only the initial help surface. Compare exact targets, cells and delivery outcomes with CLI and MCP. Test invalid arguments, exceptions after effects, session reuse and cancellation during a pending wait. Measure startup, resident memory and distribution size on supported builds.

### 8 · Restore outstanding work

**Current.** The external fixture retained the reference separately. Existing process records and layout reconciliation supply useful evidence. A layout restoration may launch an ended member.

**Change.** Save a versioned session with references, pending call IDs, operation bindings and observed results. On restore, re-resolve each resource and continue only the outstanding observation. Preserve explicit launch and recall as separate actions. Use the same event sources after reattachment.

**Verify.** Repeat exit 31 with the host process gone. Repeat the replacement case with both outcomes retained, then without the earlier evidence. Check lost peers, removed records, renamed processes, stale panes, incompatible snapshot versions and a result saved just before a crash. Confirm restoring a variable causes no launch.

### 9 · Extend by responsibility

| Existing owner and issue | Proposed extension | Verification |
| --- | --- | --- |
| [workspace.rs](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/crates/backmux-app/src/workspace.rs) and [console/mux_layouts.c](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/console/mux_layouts.c) can produce partial effects | Expose live snapshots and per-member load results | Move an active pane, restore an ended member, leave an omitted process running, recover an embedded record and test numbered copies |
| [acp/server_msg.rs](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/crates/backmux-core/src/acp/server_msg.rs) and [mcp/discovery.rs](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/crates/backmux-core/src/mcp/discovery.rs) separate launch from delivery | Return delegate identity, message receipt, conversation and turn references | Lose the connection after creating a delegate, recover without starting a second one |
| [bmux/evaluation.rs](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/crates/backmux-core/src/bmux/evaluation.rs) and [bmux/gateway/mod.rs](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/crates/backmux-core/src/bmux/gateway/mod.rs) observe different compatibility layers | Expose scenario results and observed usage through the common API | Compare offline routes, supported and unsupported translation, missing usage and budget exhaustion |
| [src/ffi_search.rs](https://github.com/RchGrav/libth/blob/5a5a774c3414731e7072b08f5d5144b487bdb73c/src/ffi_search.rs) and [runtime/manager_recording.c](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/runtime/manager_recording.c) have richer state than MCP | Expose exact positions, refinement, pages and export controls | Compare native and browser landing, backward seek, fixed footer and dense same-beat changes |
| [runtime/linked_held.c](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/runtime/linked_held.c) and [runtime/shim_relay.c](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/runtime/shim_relay.c) have different remote owners | Expose machine capabilities, presentation holder and reconnect evidence | Separate plain transport, shim and installed peer. Test generation mismatch and grace expiry on two machines. |

## Optional work after measurement

- **Live WebSocket transport.** Reuse the codec and recovery evidence in [terminal history](Terminal-history.md). Measure first-frame latency, resynchronization and slow clients against representative harness traces.
- **Embedded web control and authenticated A2A.** Map authenticated principals to the same caller context. Reuse existing delivery and reply evidence. Test role changes, cross-machine correlation and interrupted replies separately from screen transport.
- **Further Rust migration.** Use the [component decisions](G-Gaps.md#rust-and-c-evolution). Compare fixture behavior, unsafe boundary size, copied bytes and source dependencies. Keep platform-specific code where extraction offers little benefit.
- **Search implementation sharing.** Establish shared fixtures before deciding whether to share code across native, browser and changes-inbox implementations. Measure maintainability against decoder size and portability.

The end state is an agent that can discover an operation, perform it once, observe what happened and resume later with the right resource. Existing scripts should continue seeing the same external contracts.
