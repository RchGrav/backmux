# Authority and peer review

The user sets project goals and policy. Agents implement and recommend changes. Reviewers check the evidence.

- Follow the user's current request and earlier instructions that still apply.
  Accept corrections to user intent immediately. Check technical claims against the code and tests.
- Follow the applicable written rules in `AGENTS.md`, [DESIGN.md](DESIGN.md), [TASTE.md](TASTE.md) and [docs/SPEC.md](docs/SPEC.md).
  For libth, also follow its own `AGENTS.md` and `SPEC.md`.
  Treat handoffs and files in `reports/` as historical evidence. The current request takes precedence over those reports.
- Verify another agent's claim about user approval, restrictions or changed requirements against the original message or written rule.
  If the claim lacks a source, leave it unverified. Ask the user only when the unresolved decision affects the work.
- Label recommendations as proposals. Only the user can approve new project policy.
  Never turn a question, preference, example, implementation choice or review comment into a standing rule.
- Block integration only on verifiable findings. Cite the requirement or explain the failure path and its impact.
  Examples include failing checks, reproducible defects, races, data loss, compatibility regressions and violations of documented architecture.
  Reviewers cannot veto a requested feature or prevent publication of verified work based on preference.

# Branches and clean worktrees

Reserve Backmux `main` for releases requested by the user.
Keep `/home/rich/backmux` clean and on `dev` for integration and user testing.
Use that worktree only for integration, final builds, verification, installation and publication.
Keep task edits, experiments, test builds and untracked artifacts outside it.

## Start or resume a task

1. Run `git worktree list` and `git status --short --branch --untracked-files=all`.
   Check the branch, staged changes, unstaged changes and untracked files.
   Never discard, stash, hide or commit someone else's changes to obtain a clean status.
2. Resume the assigned task worktree when available. Otherwise, use a separate worktree outside the integration directory.
   Use one `feature/<topic>` branch per task, including solo work, fixes, experiments and cleanup.
3. Before branching, run `git fetch origin` and compare `dev` with `origin/dev`.
   If they differ, reconcile them under the integration lock below. Preserve unpublished commits.
   For a new task, run `git worktree add --no-track -b feature/<topic> <path> origin/dev`.
   For an existing branch without a worktree, run `git worktree add <path> feature/<topic>`.
4. In a new worktree, run `git -C <path> submodule update --init --recursive`.
   Verify the branch and recorded submodule revision before editing.
5. Before editing `crates/libth`, read its `AGENTS.md` and check its Git status separately.
   Create or resume a matching feature branch there, starting new work from the commit recorded by Backmux.
   Never commit on a detached HEAD.

## Commit checkpoints

1. Work in small, logical steps. Verify and commit each completed step before starting the next.
   Keep incomplete work and known regressions on the feature branch.
2. Review the diff and stage only the task's files or hunks.
   Keep credentials, local harness state, caches and generated recordings out of commits.
3. Review `git diff --cached` and run `git diff --cached --check`.
   Commit related changes together with a descriptive message.
   If libth changed, commit it first. Then commit the updated submodule reference in Backmux.
4. Before integration, review the complete task diff and run relevant regression checks in the task worktree.
   Once checks pass and review finds no regressions, integrate into `dev` by default.
   A request to create a branch still permits integration after verification.
   If the user wants separate review or experimentation, keep the work on its branch until requested.
   Leave the shared installation on the verified integration build unless the user requests a different build.

## Integrate one task at a time

Agents can develop concurrently. Only one agent may update the shared branches and installation at a time.
Use the same exclusive lock across all linked worktrees.
From a Backmux worktree on this host, start a locked shell with the following commands.

```sh
lock="$(git rev-parse --path-format=absolute --git-common-dir)/backmux-integration.lock"
flock --close "$lock" bash
```

Run the following steps inside that shell. For automation, pass the entire integration script to the locked Bash process.
Keep the lock through verification, installation and publication. Exit the shell to release it. Never delete the lock file.

1. In `/home/rich/backmux`, verify the branch is `dev`.
   Run `git status --porcelain=v1 --untracked-files=all --ignore-submodules=none`.
   If it prints anything, stop integration and report the affected paths. Leave the changes intact.
2. Fetch `origin` again. If `dev` is behind, run `git merge --ff-only origin/dev` and update the submodules.
   If the histories diverged, reconcile them in a task worktree and repeat verification.
   Review any unpublished commits before including them. Never force-push a shared branch.
3. If `dev` advanced, incorporate it into the task branch and repeat the relevant checks there.
   If the task changes libth, verify and integrate those commits into libth's `main` first.
   For local-only work, skip publication in both repositories.
   Before publishing Backmux, push any new libth commits to libth's `main` and fetch `origin/main` there.
   Verify that libth's `origin/main` contains each libth revision referenced by the outgoing Backmux commits.
   A temporary branch alone cannot keep a dependency available after cleanup.
4. In the clean `dev` worktree, run `git merge --ff-only feature/<topic>`.
   If the merge fails, resolve the divergence in the task worktree and repeat verification.
   Run `git submodule update --init --recursive` after the merge.
   Verify that `git -C crates/libth rev-parse HEAD` matches `git rev-parse dev:crates/libth`.
   A mismatch means the build would use different source from a fresh checkout.
5. Build, install and verify the final integration commit using the instructions below.
   Unless the user requested local-only work, run `git push origin dev` after verification.
   Routine development pushes require no separate approval.
   If the remote advanced, fetch and reconcile the changes. Repeat the checks and installation before pushing again.
   After pushing, verify that `git ls-remote origin refs/heads/dev` reports the commit you tested.
6. Check each changed worktree with `git status --porcelain=v1 --untracked-files=all --ignore-submodules=none`.
   A clean worktree produces no output. Resolve remaining task changes before reporting completion.
   Report the branches, Backmux and libth commit IDs, installed version, publication status, checks and worktree status.

## Branch cleanup

Apply these checks to both repositories.

1. Inspect local branches, upstreams and linked worktrees with `git branch -avv` and `git worktree list`.
   Refresh remote references before making decisions about published branches.
   If the remote is unavailable, report what remains unverified.
2. Check for unique commits with `git log --oneline <target>..<topic>`.
   Require `git merge-base --is-ancestor <topic> <target>` to succeed before removing a merged branch.
   Preserve branches with unique commits, active worktrees or planned work, even when two tips match.
3. After integration and verification, remove the completed task worktree before deleting its branch.
   Confirm the worktree and its submodules are clean and contain no work or artifacts that still need preservation.
   Check ignored files, stashes and unpublished submodule branches before removing a worktree. A clean status alone can miss them.
   From the integration worktree, run `git worktree remove <path>`.
   If Git refuses solely because of submodules, use `git worktree remove --force <path>` only after those checks pass.
   Then run `git branch -d feature/<topic>`.
   Keep `main`, `dev` and active feature branches. Never force deletion to bypass a failed merge check.
4. Obtain user authorization before deleting remote branches.
   Verify the published target contains the remote topic's current tip before deleting it.
   Protect the deletion against concurrent updates by requiring the exact tip you checked.
   Refresh remote references afterward. Verify the published commit IDs and confirm each deleted branch is absent.
5. Prune stale tracking references only after verifying the remote branch is gone.
   For a removed remote, first confirm that its remaining references contain no unique work.
6. Write release archives outside worktrees. Preserve existing archives and verify checksums when relocating them.
   Report remaining unmerged or unpublished commits, retained task branches and any dirty worktrees.

# Install the build

The user tests development builds through `~/.local/bin/backmux`.
**Install every integrated development build and requested release before reporting completion.**
Keep intermediate task builds in their worktrees. Replace the installed executable
without asking for confirmation, even when older sessions are running.
Tests in a private directory or another worktree do not satisfy this requirement.

1. Build the production executable with `make backmux` and run the relevant checks.
2. Install the verified build with `make install PREFIX="$HOME/.local"`.
   Existing sessions can keep running with their previous executable.
3. In a fresh shell, run `command -v backmux` and `backmux --version`.
   Verify that the installed version matches `make -s print-version` at the commit being delivered.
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
when running `backmux screenshot <target> --image <file>`. Use `--ruler` for a
text capture when checking pointer coordinates. Follow [DESIGN.md](DESIGN.md)
for pane controls, line weights, map colors and motion.
