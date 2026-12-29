# Backmux documentation

Backmux runs named programs that you can return to, inspect, and stop.
Terminal processes have a screen for people and agents to read and control;
background processes keep output in a log. Agents can exchange messages even
when their harnesses run outside Backmux.

## Start with a task

New to Backmux? [Install it](install.md), then run the
[README quickstart](../README.md#inspect-a-terminal).

| Goal | Terminal help | Guide |
| --- | --- | --- |
| Use browser terminals and panes | `backmux help web` | [Browser workspace](browser-workspace.md) |
| Install or update Backmux | `backmux help install` | [Installation](install.md) |
| Navigate panes, windows, and chat | `backmux help panes` | [Interactive controls](backmux.md) |
| Troubleshoot a terminal UI | `backmux help tui` | [Drive a TUI](../src/cli/help/guides/tui.txt) |
| Debug with your coding agent while using the app yourself | `backmux help share` | [Share a terminal app](../src/cli/help/guides/share.txt) |
| See what an agent can do: the agent task pages | `backmux help agents` | [Agent tasks](../src/cli/help/tasks/index.txt) |
| Send messages and receive replies across harnesses | `backmux help messaging` | [Exchange messages](../src/cli/help/guides/messaging.txt) |
| Run a service or CI job, check it, and clean up | `backmux help service` | [Run in the background](../src/cli/help/guides/service.txt) |
| Play or export recordings | `backmux help manager` | [Pinot recording spec](pinotcord-spec.md) |
| Search a recording or region | `backmux help manager` | [Recording search](search/README.md) |
| Search project conversations and recordings | `backmux api help '{"method":"history.search"}'` | [Project history and scripting design](scripting.md) |
| Record issues and review proposed work | `backmux issue list --state proposed` | [Project issues](issues.md) |
| Track issues and supervise ACP agents | `backmux help todo` | [Backmux Todo](todo.md) |
| Run a program on another machine | `backmux help remote` | [Remote machines](remote.md) |

## Look up a command

`backmux help` is the short overview. `backmux help all` is the index of
commands, guides and agent tasks; `backmux help launch` has every launch
flag. No command prints every page in one text (why: [help.md](help.md)).
Use `backmux COMMAND --help` when you know which command you need.

| Topic | Terminal help | Read here |
| --- | --- | --- |
| Launch modes and options | `backmux help launch` | [Launch reference](../src/cli/help/reference/launch.txt) |
| Names, IDs, and prefixes | `backmux help targets` | [Target reference](../src/cli/help/reference/targets.txt) |
| Exit codes, standard output, and scripts | `backmux help scripting` | [Scripting reference](../src/cli/help/reference/scripting.txt) |
| User and root-managed processes | `backmux help system` | [System reference](../src/cli/help/reference/system.txt) |

The [in-depth guide](guide.md) explains screenshots, keyboard and mouse
input, waiting, messaging, and CI, with worked examples. The help pages
under [src/cli/help](../src/cli/help) are compiled into the binary, so help
is available without a network connection or separate documentation files.

## Authoritative specifications

Read these first—they are the only active specifications (see [SPEC-STATUS.md](SPEC-STATUS.md) before treating any feature as live):

- **[Ground-truth status & spec lock](SPEC-STATUS.md):** verified implementation status across Backmux, `libth`, and FluiTTY (`Verified Live` vs. `Partial / Broken` vs. `Not Implemented`) plus the non-negotiable product invariants.
- **[System overview and architecture](general-spec.md):** target system architecture (process-first lifetime, `9×9×4` Homes, Pinot v3.0, 47-harness intelligence, binary personalities, 3-tier TLS, Bluetooth-simple LAN pairing, unified Rust holder/shim with SSH→WSS shift-over, `SPAKE2+` + `BMV1` vault, and weather physics).
- **[Workspace map & panels](map-spec.md):** `9×9×4` Homes, Window Panel (Layout `0`), separate Layout Panel (`1–9`), and placement rules.
- **[Terminal design](../DESIGN.md):** pane controls, motion, and non-negotiable UX invariants.
- **[Pinot unified transport and recording specification (v3.0)](pinotcord-spec.md):** byte-accurate master contract for two-buffer `50%` promotion, 1-bit adaptive `Cell-XOR | 6-Layer Byte-Plane XOR`, independent resting cursor, 1-byte glyph scoring, Dual-Primary `ED 3` 1D Carry-EOL scrollback, and `PNSTRM01`.
- **[Harness intelligence and 47-harness specification](harness-intelligence-spec.md):** native CLI/TUI execution, SVG console watermarks, `Ctrl-O` -> `.traj.zst` interception, remote `$BROWSER` OAuth relay, `HarnessIntelligenceRecord` JSON schema, and Monty Python orchestration.
- **[47-harness deep research prompt and schema](harness-deep-research-prompt.md):** roster, 4-tier evidence standard, and extraction checklist for populating verified `HarnessIntelligenceRecord` entries.
- **[Implementation invariants](SPEC.md):** on-disk store, record, and signal safety contract.

## Mechanism references & subsystem guides

- [Glossary](glossary.md): definitions and consistent product terminology.
- [Interactive controls](backmux.md): pane and window navigation, resizing, movement, and help.
- [Product model](backmux-identity.md): managed processes, launch modes, and command groups.
- [Docker familiarity contract](docker-familiarity-contract.md): shared flag and table conventions.
- [Console](console.md): terminal and pipe-backed processes, attaching, and detaching.
- [Screens](screen.md): screen state, the control protocol, snapshots, and messages.
- [Shell and chat](shell.md): the attached shell and its chat window.
- [Launcher](launcher.md): sessions, process groups, and launch behavior.
- [Store](store.md): user-local and root-managed records and logs.
- [Remote machines](remote.md): processes started on other computers with `--host`, the shim, and its protocol.
- [Linked terminals](linked-workspaces.md): one map shared by a machine's terminals, linked machines, and MCP.
- [Secrets](secrets.md): encrypted vault bound to the machine and person, launch secrets, and streaming masking.
- [Process identity](identity.md): validation before sending signals.
- [CI parity](CI-PARITY.md): local checks and their CI counterparts.
- [Help maintenance](help.md): page organization, source evidence, and validation.

## Proposals, research notes & archive

- [Archive](archive/README.md): superseded and dated documents (historical only—do **not** treat as active specs).
- [Architecture research](architecture/README.md): historical code inventory at `a9ad0ec`.
- [View redesign note](view-redesign.md): historical design note referenced by C comments/tests (superseded by [map-spec.md](map-spec.md)).
- [Application interface](internal-api.md), [Events, not polling](events-not-polling.md), [Backmux interface plan](backmux-interface-plan.md), [Agents panel proposal](agents-panel-spec.md), [Web interface proposal](web-interface-spec.md), [SSH manager note](ssh-manager.md), [Editor pages](editor-pages.md), [Rex and Backmux](rex-comparison.md): subsystem proposals and notes (verify status in [SPEC-STATUS.md](SPEC-STATUS.md)).

## Find the implementation

[backmux-app](../crates/backmux-app/src/lib.rs) supplies the executable entry
point and owns the [compositor event loop](../crates/backmux-app/src/compositor.rs).
[app.h](../include/backmux/app.h) defines the application interface between Rust and C.
The C command parser dispatches commands. When plain attach needs the compositor,
it calls the Rust loop. Rust owns the session and wait buffers. The C console
owns the pane objects, terminal modes and renderer.

The C headers live under `include/backmux/`. The C layers under `src/` appear here in dependency order.

- `core/`: file I/O, JSON, SHA-256, IDs, names, and shared utilities
- `screen/`: the headless terminal, snapshots, and PNG rendering
- `platform/`: OS, account, path, and process information
- `store/`: durable process records and layout
- `term/`: terminal spawning and output handling
- `console/`: the per-process broker, control transport, attach, and chat display
- `access/`: invocation identity and user context
- `runtime/`: product commands and lifecycle behavior
- `cli/`: command definitions, parsing, help, and dispatch

`scripts/lint_layers.sh`, run by `make lint` and CI, checks that a layer
does not include headers from the layers below it in this list. See
[Contributing](../CONTRIBUTING.md) for build and test instructions.
