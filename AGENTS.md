# Branches and clean worktrees

**Commit each task locally and leave its worktree clean before handing it off.**
Preserve other people's work throughout the task.

- Reserve `main` for releases.
- Use `dev` for integrated, verified changes. Local commits on `dev` may be ahead of `origin/dev`.
- Use a separate `feature/<topic>` branch for each independent task, including fixes, experiments and cleanup.

## Before editing

1. Run `git status --short --branch --untracked-files=all` and `git worktree list`.
   Check the branch, staged changes, unstaged changes and untracked files.
2. Resume the task's existing branch if one exists. Otherwise, run `git switch -c feature/<topic> dev` from a clean worktree.
   For concurrent work, use a separate worktree for each branch.
3. Leave unrelated changes in place. If the current worktree contains other work, use a separate clean worktree.
   Never discard, stash, hide or commit someone else's changes to obtain a clean status.
4. Before editing `crates/libth`, read its `AGENTS.md` and check its Git status separately.
   Create or resume a matching feature branch there, starting new work from the commit recorded by Backmux.
   Never commit on a detached HEAD.

## Before handing off

1. Run the relevant checks. Review the diff and stage only the task's files or hunks.
   Keep credentials, local harness state, caches and generated recordings out of commits.
2. Review `git diff --cached` and run `git diff --cached --check`. Commit related changes together with a descriptive message.
   If libth changed, commit it first. Then commit the updated submodule reference in Backmux.
3. Integrate verified work into `dev` when the task includes integration. Otherwise, leave the commits on the feature branch.
   Push or publish only with the user's authorization.
4. Follow the build and installation requirements below for changes to Backmux.
5. After all checks, run `git status --porcelain=v1 --untracked-files=all --ignore-submodules=none` in each worktree you changed.
   A clean worktree produces no output. Resolve any remaining task changes before reporting completion.
6. Report the branch, commit IDs, checks and final worktree status.
   If unrelated changes remain, identify them and report the worktree as dirty.

# Install the build

The user tests development builds through `~/.local/bin/backmux`.
**Install every development build that changes Backmux before reporting completion.**
This includes merges and release builds. Replace the installed executable
without asking for confirmation, even when older sessions are running.
Tests in a private directory or another worktree do not satisfy this requirement.

1. Build the production executable with `make backmux` and run the relevant checks.
2. Install the verified build with `make install PREFIX="$HOME/.local"`.
   Existing sessions can keep running with their previous executable.
3. In a fresh shell, run `command -v backmux` and `backmux --version`.
   Verify that `cmp ./backmux "$(command -v backmux)"` succeeds.
4. Check the affected behavior through the installed `backmux` command.
   Report the installed path, version and result. Identify any sessions
   that still need a restart to use the new build.

If installation or verification fails, fix the problem or report the blocker.
Do not report the build as installed until the checks pass.

# Product language

These rules apply to first-party help, interface labels, menus, CLI output,
errors, documentation, examples, tests, scripts, comments, and docstrings.

1. **Verify the behavior.** Trace each material claim to the parser, handler,
   data model, or an applicable test before writing it. Existing prose and
   comments are evidence to check, not proof. Record unresolved questions.
2. **Use the glossary.** Follow [docs/glossary.md](docs/glossary.md) for shared
   terms. Preserve command names, identifiers, protocol fields, environment
   variables, and required syntax. Update the glossary with related wording
   when an implemented concept changes.
3. **Write conventional technical English.** Name the operation and object:
   “Pane Navigation,” “Focus adjacent pane,” “Select recipient.” Use concise
   labels and direct descriptions. Remove conversational filler, jokes,
   metaphors, vague directions, and unsupported absolutes.
4. **Organize help by task.** Start with functional categories, then operations,
   usage, and details. Keep command topics and aliases discoverable. Use compact
   quick references for keyboard controls and mode-specific help; put workflows,
   examples, constraints, and related commands in the linked reference.
5. **Describe the actual effect.** Distinguish the program, process record,
   profile, pane, window, console, and inbox. Include prerequisites, scope,
   state changes, and side effects when they affect the user's decision.
   Distinguish an observed failure from a suspected cause.
6. **Edit connected surfaces together.** Check help pages, command usage,
   interface hints, documentation, examples, and text asserted by tests for the
   same operation. Use consistent spelling, capitalization, key notation,
   argument notation, and punctuation within each surface.
7. **Keep comments useful.** Correct stale behavior claims. Explain interfaces,
   constraints, and non-obvious rationale; remove narration, duplication, and
   unsupported commentary. Add comments only when they clarify the code.
8. **Keep language changes in scope.** Preserve runtime behavior and established
   syntax. Report behavioral defects separately; implement a fix only when the
   requested work clearly includes it. Make the smallest coherent wording and
   help-presentation changes.
9. **Verify and report.** Recheck changed claims against implementation, inspect
   the diff for unintended behavior changes, and run relevant available checks.
   Inspect rendered help at the terminal sizes being supported. Report actual
   files/surfaces reviewed, exclusions, results, and remaining gaps; do not claim
   broader coverage than the review establishes.

The help-source organization is documented in [docs/help.md](docs/help.md).

# Application ownership

- Implement new application features, orchestration and long-lived state in
  Rust by default. Start in `crates/backmux-app` for application control flow.
  Keep reusable services in their owning Rust crate.
- Limit C changes to existing subsystem maintenance, platform operations
  and adapters. Explain any new C feature in the change description.
- Declare the application interface in `include/backmux/app.h`. Keep existing
  library interfaces separate. Pass batches of events and opaque handles.
  Document who owns each buffer and when each borrow ends.
- Give each piece of state one owner. When moving a responsibility to Rust,
  remove its C implementation and test its existing behavior across the boundary.
  Keep the executable entry point and compositor wait loop in Rust.

# File size

**Target 500 lines (hard upper limit 600).** Aim to keep every first-party
source, header, script, and test file around 500 lines with a ±20% buffer:
start looking to split a file by responsibility around 400 lines, and treat
600 lines as the hard upper limit when keeping a file together has clear
cohesion benefits or features necessitate it. Why: a file a person or an agent
can read whole is one they can change safely; past that, a file holds more
than one responsibility and its parts hide each other. Split by responsibility
(one concern per file, in its layer; `make lint` still checks the layer
direction), never mechanically at a line count.

- Not first-party, so not counted: generated files marked "Do not edit"
  (`src/screen/font_data.h`, `gen/`) and vendored code (`third_party/`).
- Files over the limit when the rule began are listed in
  `scripts/lint_lines.allow` with their size then as a ceiling. They may
  shrink, never grow, and leave the list once split. Nothing new joins it.
- `scripts/lint_lines.sh` enforces the 600-line hard limit in `make lint` and
  `scripts/ci.sh`.


# Terminology

- In addition to observing the project terms in the glossary any and all communication or writing related to this project must follow the guidelines in the TASTE.md document.

# Events, not polling

Code that waits for something blocks until an event reports it:

- a pipe or socket that the other side writes to or closes;
- a process exit (pidfd on Linux, `EVFILT_PROC` on macOS);
- a file change (inotify on Linux, `EVFILT_VNODE` on macOS);
- a message on the bus.

Code does not wake on a timer to check again, and does not sleep and
retry. Why: a timer adds its interval to every wait and uses CPU while
nothing changes. A 100 ms poll made every `backmux run` about 900 ms
slower. Where code polls today, the fix is an event for that wait; if
none exists, add one.

- Set up the watch before checking the current state, so a change between
  the check and the wait is not missed.
- Remove a race by ordering the steps (one side signals when its write is
  done), not by retrying.
- Poll only where the operating system gives no event for that wait, such
  as a filesystem that does not report changes. Name that case in a
  comment at the poll.
- A timeout that limits a wait (`--timeout`, a deadline for a remote host)
  is allowed. It limits the wait; it does not replace the event.

# Resuming the API consolidation

Read the [development handoff](reports/api-alignment-20261214.md) and its linked
verification log before repeating investigations. Check the current task and
changes since the recorded checkpoint. Update the handoff when a path changes.

# Terminal verification

Use the coordinate rulers for Backmux screenshots. Keep the default ruler
when running `backmux peek <target> --image <file>`. Use `--ruler` for a
text capture when checking pointer coordinates. Follow [DESIGN.md](DESIGN.md)
for pane controls, line weights, map colors and motion.
