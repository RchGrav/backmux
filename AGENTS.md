# Authority and workflow

The user sets project goals, scope, and policy. Agents implement changes, verify evidence against the code and tests, and present recommendations clearly labeled as proposals.

- Follow the user's current instructions. Do not turn an implementation choice, model preference, or review comment into standing policy.
- Do not modify `AGENTS.md`, `DESIGN.md`, `Makefile`, or `scripts/ci.sh` unless the user's current request explicitly asks to change them.
- Do not weaken, delete, or stub out existing test assertions to pass checks. If a requested behavior change invalidates an existing test, surface the assertion change explicitly.
- **Dogfood Backmux natively:** Coordinate tasks and multi-agent work through `backmux` and `backmux todo`—do not invent external locking scripts, wrapper harnesses, or manual `AGENTS.md` workarounds to compensate for product gaps. Report missing coordination primitives as Backmux defects.
- **Naming and attribution:** The native task and orchestration system is `backmux todo`, built on Backmux's own mechanisms. While external inspiration may credit Symphony in attribution docs, Backmux does not implement Symphony's spec or internals—do not refer to Backmux components as Symphony or assume Symphony behaviors.

# Backmux is a process manager first

The core process manager owns the lifetime of managed programs and services. The TUI, web interface, and CLI are clients of that manager. Panes and layouts are views of running programs.

- Use the existing launch, process record, supervision, logging, and stop/restart mechanisms for long-lived services, including Backmux's own web server. If a capability is missing, extend the core so every interface can use it. Avoid a second supervisor or a separate PID file as the authority for process identity.
- Keep process lifetime independent of the view. Changing layouts, detaching, or closing a client leaves running programs and services alone. Typing `exit` ends that shell. When the last shell in the session exits, return control to the caller without stopping unrelated work.
- Use the existing privilege and ownership model. Scope elevation to the operation that needs it, preserve the invoking user's identity, and keep the management interface unprivileged. Selecting a store does not grant privileges.
- Verify lifecycle changes through Backmux itself. Start a service, close the client, reconnect from a fresh client, confirm the same process is running, then stop it through the manager.

# Branches, submodules, and builds

- Reserve `main` for user-requested releases. Keep `/home/rich/backmux` clean on `dev` for integration and user testing; do task development in separate worktrees on `feature/<topic>` branches.
- Do not discard, stash, or overwrite uncommitted work you did not create. Do not push or delete remote branches unless requested or explicitly authorized for the workflow.
- Before editing `crates/libth`, read `crates/libth/AGENTS.md` and check its Git status separately. Do not commit on a detached `HEAD`; ensure any `libth` commit referenced by Backmux is reachable on its upstream branch before publishing Backmux.
- **Build and install:** Build with `make backmux` and run `make lint` plus the relevant checks (`make test-fast` / `scripts/ci.sh --fast` for quick iteration, `scripts/ci.sh` for full verification). When delivering an integrated build to `~/.local/bin/backmux`, install atomically via `make install PREFIX="$HOME/.local"`, confirm `cmp ./backmux "$HOME/.local/bin/backmux"` and `backmux --version` match `make -s print-version`, and note if running sessions are still using an older executable.

# Build and CI hygiene

Keep builds, local validation, and GitHub Actions fast, cached, and strictly tiered so routine PR iteration stays responsive without sacrificing release or nightly depth:

- **Hard execution budgets:** The Tier-1 fast PR gate in `.github/workflows/ci.yml` must complete in **<= 5 minutes warm**, with **`make lint <= 2s`** and **`make test-fast <= 90s`**. Treat budget regressions as build defects.
- **Strict 2-tier CI separation:** Never add full-suite E2E runs, sanitizer suites, root/FIFO sweeps, or cross-platform matrices to every PR commit lane. Routine PRs run Tier-1 path-filtered gates only (`lint`, `rust-checks`, `web-checks`, `build-linux`, `fast-tests`, `static-analysis`; docs-only PRs run `lint` alone). Heavy lanes belong in Tier 2 (runs on `push` to `main`/`dev`, `workflow_dispatch`, or PR label `full-ci`) and `.github/workflows/nightly.yml`.
- **Zero duplicate test execution or redundant builds:** Never invoke one standalone test script from inside another, and never recompile Rust in downstream CI jobs when a prebuilt artifact can be reused (`BACKMUX_PREBUILT_TEST_BIN`, `BACKMUX_SKIP_BUILD=1`, `BACKMUX_SKIP_REBUILD=1`).
- **Cached, profile-aware builds (no unnecessary `make clean`):** Use `CARGO_PROFILE=dev-fast` for dev/CI/test builds, `RELEASE_SIZE=1` only for size-optimized release builds, and `SAN=1` isolated object directories (`obj-san`/`obj-test-san`) instead of destructive mid-pipeline `make clean` calls. Every CI build job must cache Rust (`Swatinem/rust-cache@v2`) and C (`ccache` / `actions/cache@v4`) artifacts. On macOS, cross-compile `x86_64` natively on Apple Silicon (`CC="clang -arch x86_64" TH_TARGET=x86_64-apple-darwin`) and use `arch -x86_64` only for runtime verification—never run `rustc`/LLVM inside Rosetta 2.
- **Fast, deterministic test authoring:** Prefer lightweight unit tests (`make test-unit`, `cargo test`) over spawning full shell/PTY harnesses. Never introduce literal `sleep` polling loops—synchronize with event-driven waits (`backmux wait`, FIFOs, or readiness channels). Every new test must isolate its own temp directory, store paths, and ephemeral ports so parallel execution (`make -j`, `BACKMUX_TEST_SHARD`) stays race-free.

# Application ownership & Blood stack discipline

- **Full-Stack Ownership in Safe Blood:** Implement core subsystems—VT parser (`blood/vt`), FluiTTY reversible recorder & player (`blood/fluitty`), screen/compositor adapters (`blood/screen`, `blood/console`, `blood/map`), receiver display modes & `$1/N$` sub-cell motion prediction (`blood/receiver`, `scrub_motion.blood`), vault/watermark/todo/store/shim (`blood/*`)—in 100% `unsafe`-free Blood, keeping pure logic (`caps: []`) separate from I/O capabilities. Do not blindly port C/Rust bloat; perform clean-room behavioral builds that preserve exact core algorithms and compression density.
- **Query Blood Tooling & Hygiene:** Always run `blood map --sig`, `blood show --sig`, and `blood guide style` before writing Blood code; annotate `mut` and `move` at call sites; use full namespace paths for external symbols; and verify every Blood change passes `blood check`, `blood test`, and `blood lint` with zero warnings.
- **Protected Core Mechanisms & Architecture Guardrails:**
  - **Live Scrollback Ownership (`blood/vt`):** Live viewport scrollback and selection/copy come strictly from `blood/vt`'s native unified `[Primary Scrollback + Primary Screen]` strip in RAM—one continuous document completely decoupled from disk persistence and never bottom-pinned by primary-buffer updates. The FluiTTY recorder (`blood/fluitty` + `FLTSB001`) is strictly a passive observer/persister and never owns or serves live scrollback for an active pane.
  - **Stationary Floating Windows:** Keep all floating tool panels (`Window Panel`, `Terminal zones`, `Layout Panel`, `Todo`, `Chat`, `Records`, `Server`, `Help`, `Ratio`, `3D Monitor Player`) 100% stationary where placed/resized (zero auto-dodging or jumping on pane focus).
  - **Thin Shim Law (`backmux-shim`) & User-Owned `todo` Policy:** Every managed terminal runs inside a minimal headless shim; TUI and Web/Tauri (`18×18` residency & band-divider engine + 3D CRT/LCD monitor housings) are pure clients—**never** launch or nest full `backmux` inside a client pane or active shim. In `backmux.todo`, preserve user-configured model/reasoning verbatim (`InheritUserConfig` default; never silently escalate to `xhigh`).
  - **Isolated Sub-Cell Kinematics (`scrub_motion.blood`) & Three Receiver Display Modes:** Preserve all 5 kinematic rules ($N=8$ horizontal / $N=2$ vertical) and Modes 1–3 (`Resize to Viewport`, `Lower-Left Pinning`, `Behavioral Resize`) under Deep Scrutiny.
- Implement remaining host orchestration in Rust (`crates/backmux-app` / `crates/backmux`), limit C changes to existing subsystem maintenance/platform adapters, declare the FFI boundary in `include/backmux/app.h`, and never cross the FFI boundary while holding Rust locks.
- Give each piece of state a single owner. When migrating a responsibility from C/Rust to Blood, delete the retired implementation and test behavior across the boundary.

## Event-driven execution and concurrency

- **Zero busy-waiting:** Never use `loop` with `sleep`, retry loops, or periodic polling timers to check for state changes, readiness, or external updates. Block on an event via `tokio::select!`, bounded channels, `Notify`, or OS event primitives:
  - Pipe or socket readiness / closure
  - Process exit (`pidfd` on Linux, `EVFILT_PROC` on macOS)
  - File or directory change (`inotify` on Linux, `EVFILT_VNODE` on macOS; watch the parent directory when files are replaced atomically)
  - A message on the Backmux bus
- **Eliminate races via ordering:** Always register the watch or subscribe to the channel *before* checking current state so transitions between check and wait are never missed. Poll only where the OS provides no event mechanism (such as filesystems without change notifications) and document why at the call site. Deadlines/timeouts (`--timeout`) that bound an event wait are permitted.
- **Commands vs. events:** Model imperative requests as **Commands** (sent over bounded `mpsc` or `oneshot` channels) and past-tense state facts as **Events** (published via bounded `broadcast` or `watch` channels). Always use bounded channels (`channel(capacity)`) with an explicit, justified capacity; never introduce unbounded channels.
- **Actor-style state ownership:** Keep mutable subsystem state owned exclusively by a single task or actor. Interact with state via message passing rather than sharing `Arc<Mutex<T>>` across crate or module boundaries.
- **Async and compositor hygiene:** Never block the compositor wait loop or hold a `std::sync::Mutex` across an `.await` point. Offload blocking I/O or CPU-heavy work to `tokio::task::spawn_blocking`.
- **Lifecycle and shutdown:** Every spawned background task must accept a cancellation mechanism (such as `CancellationToken` or channel closure) and drain/exit cleanly when triggered. Never leave detached tasks unmonitored.

## Computational efficiency and resource proportionality

Performance is a foundational design requirement throughout the entire system.

- Work must be proportional to the data requested, affected or changed.
- Before implementation, trace the complete execution path through underlying libraries and identify its computational, memory and I/O complexity.
- Eliminate unnecessary computation, traversal, decompression, allocation, copying, serialization and system calls.
- Exploit existing indexes, retained state, locality, incremental updates and reusable storage.
- Localized operations must never require processing unrelated historical data.
- Moving inefficient algorithms onto background threads does not constitute optimization.
- Persistent workers handle expensive computation and blocking operations. The compositor consumes ready results without blocking.
- Stationary and unchanged state incurs no recurring computational work.
- Verify efficiency through instrumentation. Hold the requested workload constant while increasing unrelated data volume to expose hidden scaling problems.
- Reviewers must examine algorithmic efficiency and resource amplification alongside functional correctness.

Apply flight-software-derived discipline across Rust, Blood, and C: bounded computational complexity and provable loop bounds, predictable execution latency, explicit resource ownership and lifetimes, preallocated and reusable memory on hot paths, deterministic concurrency, worst-case performance analysis, requirements-to-test traceability, independent verification, zero-warning strict compilation/static analysis, and built-in resource usage measurement (bytes read/decompressed/allocated/copied, records visited, CPU time, and blocking latency) with regression detection.

## Modularity and boundaries

- **Domain-driven layout:** Organize modules by vertical domain feature, keeping each domain's events, state transitions, and handlers cohesive.
- **Strict visibility:** Default to private items and `pub(crate)`. Expose `pub` interfaces only at clean module and crate boundaries.
- **Pure core, imperative shell:** Keep state transition logic in synchronous, deterministic functions (`(State, Event) -> (State, Vec<Action>)`) separated from async and OS I/O loops so domain logic remains unit-testable without a runtime.

# File size

- **Blood files (`.blood`): Soft ceiling of ~1,000 lines per file.** Keep `.blood` files cohesive and under ~1,000 lines; fold 3+ prefix-grouped files (`x_*`) into an `x/` subdirectory; keep pure logic (`caps: []`) separate from I/O capabilities.
- **C, Rust, shell, and Python files (`.c`, `.h`, `.rs`, `.sh`, `.py`, `Makefile`): Target ~500 lines (hard ceiling: 600 lines, enforced by `scripts/lint_lines.sh` in `make lint` and `scripts/ci.sh`).**
  - Start looking to split by responsibility around 400 lines (for example, separating pure state transition logic from async/OS I/O loops) so every first-party C/Rust/script file stays readable as a unit and holds a single concern in its layer.
  - Split by responsibility—not mechanically at a line number—and do not delete test coverage or needed comments just to fit under 600 lines (move growing unit test suites into dedicated test modules/files instead).
  - Generated files marked `"Do not edit"` (`src/screen/font_data.h`, `gen/`) and vendored code (`third_party/`) are excluded. Legacy exceptions in `scripts/lint_lines.allow` may only shrink or be removed, not grow or gain new entries.

# Product language

Follow [docs/glossary.md](docs/glossary.md) for project terminology and [docs/help.md](docs/help.md) for help-source structure across help pages, UI labels, menus, CLI output, errors, docs, comments, and tests:

1. **Verify against code:** Trace behavioral claims to the parser, handler, data model, or test. Existing comments and prose are claims to verify, not proof.
2. **Stick to the glossary and plain English:** Use established terms from `docs/glossary.md`—distinguishing program, process record, profile, pane, window, console, inbox, and `backmux todo` items—and plain, conventional words elsewhere without inventing custom jargon. Update `docs/glossary.md` when an implemented concept changes.
3. **Describe actual effects and update connected surfaces together:** Name the operation and object clearly (`Pane Navigation`, `Focus adjacent pane`, `Select recipient`), and state prerequisites, scope, and side effects that affect user decisions. Keep help pages, CLI usage, UI hints, docs, and test assertions synchronized in spelling, key notation, and argument syntax.
4. **Keep comments high-signal:** Explain interfaces, invariants, and non-obvious rationale; remove stale claims and redundant narration. Keep wording tasks scoped without altering runtime behavior unless requested.

# Terminal verification

Verify rendered help and UI changes at supported terminal sizes inside an isolated test session (or a nested `backmux` instance) rather than disturbing active user panes. Exercise TUI changes directly through Backmux's own terminal control (`backmux send`, `backmux wait`, `backmux screenshot`, `backmux open`), so verification dogfoods both the new UI feature and Backmux's terminal-control path at the same time—and report any control or rendering friction you hit as a Backmux defect. Keep the default coordinate ruler for `backmux screenshot <target> --image <file>`, use `--ruler` on text captures when checking pointer coordinates, and follow [DESIGN.md](DESIGN.md) for pane controls, line weights, map colors, and motion.

# Authoritative specifications

Read and follow the applicable repository specification before modifying the subsystem it governs. **Never treat files under `docs/archive/` as active specs, never alter user-chosen colors/visuals/layout semantics without explicit sign-off, and keep [docs/SPEC-STATUS.md](docs/SPEC-STATUS.md) synchronized with verified code reality:**

- **[docs/SPEC-STATUS.md](docs/SPEC-STATUS.md):** Ground-truth subsystem status (`Verified Live` / `Partial / Broken` / `Not Implemented`) and the **9 Non-Negotiable Product Invariants** (never hijack or morph an open window—Window Panel ≠ Layout Panel, Help stays latched to its opened topic; nothing silently vanishes/teleports; zero unauthorized visual overrides; process manager first; unified tiny Rust holder/shim + owned Rust VT + SSH→WSS shift; Bluetooth-simple LAN pairing; FluiTTY primitive composition; universal `--mux` control + synced help; honest status reporting).
- **[docs/general-spec.md](docs/general-spec.md):** Overall Backmux architecture, process-first holder model, `9×9×4` Homes, 4 binary personalities (`backmux-shim`, `pinotcord`, `slim`/`mux`, `full`), 3-tier verified TLS, Bluetooth-simple LAN pairing, SSH-pushed shims with WSS shift-over, `SPAKE2+` + `BMV1` vault + streaming Aho-Corasick masking, and compositor-isolated NWS weather physics (`0 B` recording impact; never overwrite or shift foreground glyphs or clipboard selection).
- **[docs/map-spec.md](docs/map-spec.md) & [DESIGN.md](DESIGN.md):** `9×9×4` Homes, Window Panel (Layout `0`), separate Layout Panel (`1–9`), pane controls, smooth eased motion, and non-negotiable UX invariants.
- **[blood/fluitty/SPEC.md](blood/fluitty/SPEC.md)** (redirected from [docs/pinotcord-spec.md](docs/pinotcord-spec.md) & [crates/libth/PINOT5.md](crates/libth/PINOT5.md)): Authoritative FluiTTY reversible terminal transport, recording, and playback specification (`FLTCHK01` chunks + separate zero-timecode `FLTSB001` master scrollback + `FLTIDX01` search bitmap + 3-byte signed `i24` 1-second monotonic differential + compositor-only borderless floating `Ratio` / Zero-Center Bipolar Rate-of-Change Delta Gauge). Enforces `16 Hz`-only capture (`3,840` beats/4m; zero subbeat indexing or floating-point math), two-cursor orthogonal relative moves (`0xF2`, zero `\r`/`\r\n`), self-inverse cell XOR + `NUL` whiteout tape, `0 B` silence and `0 B` false damage, inline `?2026h/l` presentation holds + single-opcode screen/scrollback buffer swaps, 1D `(glyphs, interticks)` per-cell spinners, self-contained Full-Keyframe chunk starts (intra-file KF only when `run_bytes > new_kf_bytes`), complete independence of primary-buffer updates from user scrollback position, and **never mutating or reinterpreting PTY output emitted to the live terminal**. **Permanently banned legacy `PINOT002`/`PNCH008` rules:** never reintroduce `0x13 SubBeat` containers, Three-Zone / `chatline_floor` / `upward_reach` primary-buffer slicing, `PINNED_BOTTOM`, `50%` two-buffer cascade promotion, `Spare Keyframe M.1`, or `1D Carry-EOL` (`PNLG`/`PNUN`). Follow the mandatory change gate in [blood/fluitty/SPEC.md](blood/fluitty/SPEC.md#9-mandatory-recorder--renderer-change-gate-rule) and [blood/fluitty/AUDIT-AND-FEATURES.md](blood/fluitty/AUDIT-AND-FEATURES.md) before modifying any recorder or player code.
- **[docs/harness-intelligence-spec.md](docs/harness-intelligence-spec.md):** Ingest the 47-harness registry strictly for discovery, zero-install/install distribution, and SVG-derived console watermarks; execute full native harness CLIs/TUIs directly (do not build new ACP runtime wrappers), relay remote `$BROWSER` launches and localhost OAuth callbacks, stream structured full logs into `.traj.zst`, intercept `detail_toggle_key` (e.g. `Ctrl-O`) into the filtered trajectory viewer, and expose uniform Monty Python bindings. Use [docs/harness-deep-research-prompt.md](docs/harness-deep-research-prompt.md) when populating or verifying `HarnessIntelligenceRecord` entries.
