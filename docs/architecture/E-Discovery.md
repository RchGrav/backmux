# E · Agent context efficiency and progressive discovery

**Finding.** Backmux already answers “what should I do here?” differently from “what commands exist?” Its most effective discovery mechanism is a context-sensitive next action. Extending that behavior requires sharing operation facts and preserving the reader-specific presentation.

## What help knows

[runtime/child_env.c](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/runtime/child_env.c) sets identity variables after recipe overrides. [runtime/help_reader.c](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/runtime/help_reader.c) interprets `BACKMUX_ID` or `BACKMUX_NAME` as inside. It can resolve the current name after a rename, identify a parent and inspect the latest message or outside inbox. It keeps raw command names separate from friendly labels. A person as the last sender can make assistance relevant. Reading help need not create a record or claim an inbox.

Worker detection walks up to sixteen ancestors. It examines program name, argv and executable path components. This catches a version-named binary installed under a recognizable harness directory. Configured extra harnesses participate. The walk can pass through `backmux mcp` and stops at another Backmux process. An operator role selects a different overview and full command and pane help. `--full` bypasses reader selection.

[core/help.c](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/core/help.c) selects compiled pages from [cli/help](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/cli/help). Audience tags filter blocks. Substitutions add local facts where known. [console/mux_help.c](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/src/console/mux_help.c) and [ui/help_topics.rs](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/crates/backmux-core/src/ui/help_topics.rs) serve different live contexts. [acp/operator.rs](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/crates/backmux-core/src/acp/operator.rs) can also inject a primer at session start. A reader heuristic improves presentation. It is unsuitable as evidence of a caller's authority.

## Measured discovery costs

Linux test binary, development version string, temporary home. Forced person or agent detection with `BACKMUX_TEST_HELP_READER`. Inside used `BACKMUX_NAME=reviewer` and `BACKMUX_PARENT=lead`. Operator used `BACKMUX_ROLE=operator` and the same name. Counts include emitted UTF-8 whitespace. Words are whitespace-delimited. These are reproducible transport measures. Model tokenization, latency and comprehension were not measured.

| Reader | Overview bytes | Words | Lines | `help tui` bytes | `help peek` bytes |
| --- | ---: | ---: | ---: | ---: | ---: |
| Person outside | 2,908 | 351 | 50 | 2,839 | 1,970 |
| Worker outside | 1,372 | 179 | 27 | 161 | 1,957 |
| Worker inside | 1,335 | 171 | 28 | 161 | 1,957 |
| Operator inside | 1,788 | 252 | 33 | 2,839 | 1,970 |

`help all` returned 3,172 bytes across these cases. `help --full peek` returned 2,003. The worker overview is 54% smaller than the person's overview in this sample. Command-level peek barely changes. The worker TUI page sends the reader to `look`, `drive` and `test`. A worker who loads all three after that redirect spends 3,179 bytes. Going directly to `look` costs 1,015. The saving comes from choosing one task.

| Inside worker path | Bytes including overview | What the reader obtained |
| --- | ---: | --- |
| Overview only | 1,335 | Parent reply command and immediately usable examples |
| Overview then job | 1,931 | Job-specific guidance |
| Overview then look | 2,350 | Screen observation |
| Overview then look and drive | 3,648 | Observation and input |
| Overview then delegate and reply | 3,674 | Launch and communication |

**Observed mismatches.** The example worker was named `reviewer`. The overview suggested launching another worker named `reviewer`. An example generated from the current context could use a distinct placeholder. Also `help provider`, `help models` and `help bmux` each returned status 1. Their first-word `--help` paths returned status 0. [bmux/operations.rs](https://github.com/RchGrav/backmux/blob/a9ad0ecb7763c12929b533cb0896361d9ef762af/crates/backmux-core/src/bmux/operations.rs) owns these descriptions outside the C page table. Link these entry points from the existing discovery path.

### Tool discovery

We sent newline-delimited JSON-RPC over stdio with an empty upstream registry. Byte counts include the response envelope and newline. We used the same small numeric request IDs. Calls were made to independent servers.

| Response | Direct MCP | Basic broker | Control broker |
| --- | ---: | ---: | ---: |
| Initialize | 515 | 717 | 717 |
| Tools list | 26,226 for 40 | 2,792 for 5 | 2,792 for 5 |
| Catalog | — | 593 | 638 |
| TUI group | — | 274 | 428 |
| Describe step | — | 125, unavailable | 2,216, schema and example |

The broker list was 89.4% smaller. A control client taking all five steps received 6,791 bytes. Direct initialization and listing cost 26,741 bytes. The direct tool list describes a different capability set. The comparison measures the cost of getting oriented. It cannot establish equivalent work or end-to-end speed.

We also tried every catalog action with basic, control and control plus system policy. Successful descriptions numbered 19, 106 and 120. A basic TUI listing included peek, wait and resize. A control listing added send and step. Describing step in basic returned JSON-RPC `-32602`. This explains why an agent should discover the current view before assuming availability. See [the complete matrix](Action-routes.md).

## Walkthroughs using current interfaces

### A worker receives an unfamiliar terminal

1. Run `backmux help`. Read the current parent and the `look` and `drive` entries.
2. Run `backmux help look`, then `backmux peek editor --json`. Read dimensions, output sequence, mouse mode and cursor.
3. For a visual issue, use `backmux peek editor --image editor.png`. For a panel issue, inspect `backmux peek --mux --image workspace.png` in the relevant terminal.
4. Use the ruler coordinates for a pointer action. For a keyboard action use `backmux send editor -k Down --seq`.
5. Wait for relevant output using `backmux wait editor --since SEQ --match Ready --timeout 2000`. Substitute the returned counter. Inspect again if the wait expires.

The process and workspace images can legitimately differ. When the target is a terminal UI, a PNG shows grid alignment, clipping, colors and overlays that text loses. Avoid returning full text and an image for every observation.

### A control broker drives a program

Ask `backmux_catalog` for group `tui`. Ask `backmux_describe` for target `backmux` and action `step`. In a controlled test, the program printed READY, read a line, echoed it, read again and exited 17. The following arguments to `backmux_call` caused one input transaction.

```json
{
  "target": "backmux",
  "action": "step",
  "arguments": {
    "target": "drivebox",
    "events": [{"text":"hello"},{"key":"Enter"}],
    "when": {"match":"seen=[hello]","timeout_ms":2000},
    "observe": {"format":"json"}
  }
}
```

The response was 774 bytes with a transition from sequence 7 to 28. The [next call timed out after sending](C-Internal-API.md#measured-partial-success). The useful next operation was a single Enter. A compact result preserving delivery and the latest sequence would let a worker recover without repeating the first input.

### Find a prior screen

Ask for the records group, describe `record.runs` and select the relevant run. Describe `recording.peek`. In our fixture, `{"target":"loop","run":1,"at_ms":5,"format":"json"}` returned an 80 × 24 frame with READY and the reply. The full result cost 365 bytes. To refine by exact occurrence use the existing playback search. The action schema exposes a millisecond position. It cannot express all internal libth positions.

### Follow a delegated task

Read `access.self` where available. Use `backmux_delegate` for launch and delivery or `backmux_msg` for an existing target. Preserve the returned recipient or operation ID. Read `operation.read` for outstanding work and `agent.events` for conversation history where available. A completed request and a reply from the delegate are separate evidence. For a terminal-only recipient, inspect its screen or received messages.

## Proposal for common discovery

Use the operation description proposed in [D](D-API-design.md) as a common source for the facts in each view. Preserve the authored role pages, task sequence and examples. Generate field lists, result variants, related operation links and adapter coverage from the implementation inventory.

| Depth | What to return | Example |
| --- | --- | --- |
| Orientation | Current role and useful tasks | “Inspect the editor. Report to lead.” |
| Object | Available actions and current state | “Running PTY. Snapshot, send, wait, resize.” |
| Operation | Required fields and one relevant example | `step(events, when?, observe?)` |
| Detail | Constraints, optional fields and side effects | Mouse coordinates, pre-input sequence, image visibility |
| Recovery | Phase, observed effect and next query | “Input sent. Wait expired. Inspect the frame or wait after 28.” |

Illustrative Python discovery could start with `bm.help("screen")`, then `p.console.help()` and `p.console.help("step")`. A task page can point to the same descriptor as a tool schema. Display existing capability restrictions where relevant. Return related actions through a short link or object reference. Repeating all schemas on every result would erase the benefit.

Measure cold and warm discovery separately. For a representative task, count response bytes, host calls, process starts, image transfers and repeated facts. Track task success and recovery after a partial failure. A shorter answer that forces another lookup can cost more overall.
