# Authority and workflow

The user sets project goals, scope, and policy. Agents implement changes, verify evidence against the code and tests, and present recommendations clearly labeled as proposals.

- Follow the user's current instructions. Do not turn an implementation choice, model preference, or review comment into standing policy.
- Do not modify `AGENTS.md`, `DESIGN.md`, `Makefile`, or `scripts/ci.sh` unless the user's current request explicitly asks to change them.
- Do not weaken, delete, or stub out existing test assertions to pass checks. If a requested behavior change invalidates an existing test, surface the assertion change explicitly.
- **Dogfood Backmux natively:** Coordinate tasks and multi-agent work through `backmux` and `backmux todo`—do not invent external locking scripts, wrapper harnesses, or manual `AGENTS.md` workarounds to compensate for product gaps. Report missing coordination primitives as Backmux defects.
- **Naming and attribution:** The native task and orchestration system is `backmux todo`, built on Backmux's own mechanisms. While external inspiration may credit Symphony in attribution docs, Backmux does not implement Symphony's spec or internals—do not refer to Backmux components as Symphony or assume Symphony behaviors.

# Branches, submodules, and builds

- Reserve `main` for user-requested releases. Keep `/home/rich/backmux` clean on `dev` for integration and user testing; do task development in separate worktrees on `feature/<topic>` branches.
- Do not discard, stash, or overwrite uncommitted work you did not create. Do not push or delete remote branches unless requested or explicitly authorized for the workflow.
- Before editing `crates/libth`, read `crates/libth/AGENTS.md` and check its Git status separately. Do not commit on a detached `HEAD`; ensure any `libth` commit referenced by Backmux is reachable on its upstream branch before publishing Backmux.
- **Build and install:** Build with `make backmux` and run `make lint` plus the relevant checks (`scripts/ci.sh` for full verification). When delivering an integrated build to `~/.local/bin/backmux`, install atomically via `make install PREFIX="$HOME/.local"`, confirm `cmp ./backmux "$HOME/.local/bin/backmux"` and `backmux --version` match `make -s print-version`, and note if running sessions are still using an older executable.

# Application ownership

- Implement new application features, orchestration, and long-lived state in Rust by default, starting in `crates/backmux-app` for control flow and keeping reusable services in their owning Rust crates.
- Limit C changes to existing subsystem maintenance, platform operations, and adapters. Explain any new C code in the change description.
- Declare the application boundary in `include/backmux/app.h`, separate from library interfaces. Pass batches of events and opaque handles, and document buffer ownership and borrow lifetimes.
- Give each piece of state a single owner. When migrating a responsibility from C to Rust, delete the C implementation and test behavior across the boundary. Keep the executable entry point and compositor wait loop in Rust.

# Events, not polling

Code that waits for a state change must block on an event rather than sleeping and retrying or waking on a periodic polling timer:

- Pipe or socket readiness / closure
- Process exit (`pidfd` on Linux, `EVFILT_PROC` on macOS)
- File or directory change (`inotify` on Linux, `EVFILT_VNODE` on macOS; watch the parent directory when files are replaced atomically)
- A message on the Backmux bus

Register the watch *before* checking current state so transitions between check and wait are not missed, and eliminate races through step ordering rather than retries. Poll only where the OS provides no event mechanism (for example, filesystems without change notifications) and document why at the call site. Deadlines/timeouts (`--timeout`) that bound an event wait are fine.

# File size

**Target ~500 lines (hard ceiling: 600 lines, enforced by `scripts/lint_lines.sh` in `make lint` and `scripts/ci.sh`).**

- Start looking to split by responsibility around 400 lines so every first-party source, header, script, and test file stays readable as a unit and holds a single concern in its layer.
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
