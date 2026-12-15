# B · Architectural contributions

These are engineering judgments drawn from the [execution traces](A-System-architecture.md). They identify decisions worth carrying into the programming interface. They make no priority or novelty claims.

## 1. Pay for the observation you need

Backing a process with a durable record costs less infrastructure than keeping a parent for every job. Exact exit status, automatic cleanup, secret masking and restart each need somebody present later. The launcher selects that participant. Interactive input adds another requirement. A pipe broker can preserve it without introducing terminal conventions.

**Measured distinction.** We gave four launch forms the same shell command, `sleep .1; exit 27`. The captures below omit generated IDs and process numbers.

| Launch | Startup output | Recorded exit | `wait --exit` |
| --- | --- | --- | --- |
| Native `server` | ID plus a diagnostic | null | Status 1 and guidance on `-w` |
| Native `-d` | ID plus a diagnostic | null | Status 1 and guidance on `-w` |
| Native `server -w` | ID plus a diagnostic | 27 | Prints 27, status 0 |
| Docker-compatible `run -d` | ID alone | 27 | Prints 27, status 0 |

[cli/docker_run.c:225](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/cli/docker_run.c#L225) inserts the native tracking flag and quiet behavior. Docker `-w` itself means working directory. [runtime/start.c:476](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/runtime/start.c#L476) makes the parent decision. Expose independent I/O, exit tracking and attachment choices internally. Preserve each established surface's defaults.

## 2. Separate custody from privilege

The invoking person, effective execution identity, persistent owner, visible discovery row and permitted console peer can all differ. Early log ownership protects the intended destination even if a program immediately exits. Public projection supports machine-wide discovery without putting private command data in every listing. A single `root` boolean cannot describe this result. Return scoped references and the projection the caller actually received. See [runtime/start_store.c](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/runtime/start_store.c), [runtime/start.c:459](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/runtime/start.c#L459) and [store/public_index.c](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/store/public_index.c).

## 3. Reconstruct intent at the right level

A process record preserves what can be relaunched. Terminal observation adds what the shell was doing. A layout names desired members and geometry. The current map describes where presentations can be reached. A layout can even retain a recipe after a record loses its saved status. Together these allow a workspace to be rebuilt without destroying unrelated work. Neither a terminal image nor a list of shell commands can reconstruct all those relationships.

The relationship also limits scripting. A restored variable pointing to a prior build can follow its record. An outstanding exit wait must still identify the intended run. A layout's permission to recall an ended member does not imply that restoring a script variable should launch anything. See [runtime/restore.c](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/runtime/restore.c), [store/layout_records.c](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/store/layout_records.c) and [console/mux_layout_member.c](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/console/mux_layout_member.c).

## 4. Let people and agents operate the same terminal

The broker owns headless application state. A person can attach. An agent can use snapshots and ordered input while the application continues. A pane can move, and a compositor can expose its own snapshot. These channels make a useful differential observation possible. If an application frame is correct but the user sees a blank pane, compare holder, visible rectangle and compositor image before sending more keystrokes.

A pre-input output counter is especially valuable. A wait can detect output that arrived between delivery and the next command. This reduces polling and accidental duplicate input. It cannot prove application-level success. Preserve the counter, input result and observation separately. See [console/broker.c](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/console/broker.c), [mcp/screen.rs](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/crates/backmux-core/src/mcp/screen.rs) and [workspace.rs](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/crates/backmux-app/src/workspace.rs).

## 5. Make the temporal representation do several jobs

An AI harness can repaint nearly every cell for a one-character change. libth records logical versions or spatial state changes. Compact glyphs, retained layers, inferred motion and optional dense coding operate before general compression. The [measurement](Terminal-history.md) found identical raw sizes for sparse and full repaints of the same changing digit.

The same ordered change can identify where to seek, which rows were displaced and what a remote receiver needs next. A scroll index can recover evicted content without storing another full copy at every scroll. Prefix buckets let search refinement reuse work already performed. Exact navigation benefits from preserving operation order inside a beat. A future live viewer should reuse that order.

## 6. Transfer presentation independently of execution

A relay can disappear while a remote holder continues. An installed peer can lend presentation to a terminal elsewhere, then reclaim it after a grace interval. An input acknowledgement, a durable spool offset and a holder generation solve different recovery problems. The combination allows remote interaction, retrospective diagnosis and local retrieval of work without moving the running program. Preserve which of these paths a machine actually supports. See [runtime/shim_apply.c](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/runtime/shim_apply.c), [runtime/linked_held.c](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/runtime/linked_held.c) and [console/mux_links.c](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/console/mux_links.c).

## 7. Preserve collaboration at several levels of structure

Terminal messages reach programs with no agent protocol. ACP supplies turns, controller transfer and recovery. The MCP broker adds delegation, discovery and asynchronous operations. Project history and disk comparisons let a person trace outcomes across sessions. The changes inbox closes the loop by opening a relevant editor in a managed pane. Its separation of recorded and live content is essential when several workers touch a file.

The strongest unifying operation is observation by identity. Observe a terminal frame, a delivered message, a turn event or a file change. Their evidence remains distinct. A synthetic global “agent completed” event would discard information. See [agent trace](Agents-inference.md).

## 8. Vary the harness separately from inference

The local session credential, per-adapter configuration, translation gateway and disposable evaluation project make controlled comparison possible. One can hold a model fixed and change the harness, or keep the harness fixed and vary the route. Record actual translation and tool outcomes. A failed tool round trip can arise in adapter configuration, protocol conversion, provider behavior or runtime access. A successful provider check settles only one part.

## 9. Move ownership before moving code

The compositor migration shows a workable boundary. Rust can own polling and cleanup while C retains live panes. Fill decisions pass small values. The changes inbox reverses the direction with a Rust-owned handle and borrowed render data. libth keeps codec state behind its own handles. These examples identify good migration units. Move services with a defined owner, lifetime and result. Preserve platform behavior behind tests. [D](D-API-design.md) applies this pattern to the highest-cost command paths.
