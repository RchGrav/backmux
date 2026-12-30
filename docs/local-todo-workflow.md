# Local Todo campaigns and persistent agents

Use a separate workflow file for a local campaign. The bundled `WORKFLOW.md`
retains its existing clone and pull-request workflow. The configuration below
uses local Git worktrees, limits dispatch to a campaign, and keeps every
checkout and persistent agent after an attempt ends.

Save this as `.backmux/local-workflow.md`, replacing repository paths, ticket
IDs, agent names, and provider models with values available on your machine:

```yaml
---
tracker:
  kind: backmux
  include_ids: [215, 216]
  required_labels: [backmux-next]
  active_states: [Todo, In Progress, Rework, Agent Review]
workspace:
  strategy: git-worktree
  local_only: true
  root: /Users/rich/backmux-campaign-worktrees
  repo: /Users/rich/backmux
  integration_ref: dev
  companions:
    - name: fluitty
      repo: /Users/rich/fluitty
      integration_ref: dev
      path: companion/fluitty
    - name: libth
      repo: /Users/rich/backmux/crates/libth
      integration_ref: dev
      path: crates/libth
    - name: blood
      repo: /Users/rich/blood
      integration_ref: dev
      path: companion/blood
agent:
  max_concurrent_agents: 2
pool:
  - name: systems-worker
    mode: interactive
    existing_agent: amber_sentinel
    provider: openai
    model: gpt-6-astra
    reasoning_effort: high
    quota_pool: openai-local
    roles: [worker]
    max_concurrent: 1
  - name: systems-reviewer
    mode: interactive
    existing_agent: reviewer_persona
    provider: google
    model: gemini-4-neon
    reasoning_effort: high
    quota_pool: google-local
    roles: [reviewer]
    max_concurrent: 1
  - name: small-changes
    mode: native
    harness: agy
    provider: google
    model: gemini-helium-high
    reasoning_effort: low
    roles: [worker]
    max_concurrent: 1
---
Implement ticket {{ issue.identifier }}: {{ issue.title }}.
Use the supplied workspace and its companion worktrees. Preserve local commits.
Record verification evidence and move the ticket to Agent Review when ready.
```

Only list companions needed by this campaign. All repositories and integration
refs must already exist locally. The example's `dev` refs are configuration
examples, not a requirement that every repository use that branch name.
An initialized local submodule repository can supply a companion worktree;
Backmux does not initialize or fetch submodules automatically.

```sh
backmux todo run --workflow .backmux/local-workflow.md --tickets 215,216
backmux todo run --workflow .backmux/local-workflow.md --labels 'backmux-next,!hold'
```

## Scope is an intersection

`tracker.include_ids` selects numeric ticket IDs. `tracker.parent_id` (also
`epic_id` or `parent`) selects that parent and all descendants through Todo's
parent relationship. `tracker.required_labels` requires every listed clause.
Within a clause, `rust|web` accepts either label and `!hold` excludes a label.
Labels are case-insensitive. Quote expressions containing `!` in YAML or a shell.

CLI `--tickets` and `--labels` narrow the workflow selection. They cannot widen
an existing `include_ids`, parent, or label scope. For example, selecting
`--tickets 216,999` with the example workflow can only dispatch #216, and only
if it carries `backmux-next`. Empty or malformed CLI selections fail validation.
Ticket state, dependencies, and review eligibility still apply after scoping.
The same selection also bounds automatic workspace cleanup.

## Worktree ownership and retention

The primary checkout is `<workspace.root>/BM-<id>`. Each new local branch is
`feature/backmux-<project-scope-prefix>-<id>`; companion branches append their
configured name. Repository paths resolve relative to the workflow file;
companion checkout paths resolve relative to the primary checkout. Companion
paths cannot overlap, escape the primary checkout, or enter `.git`.

Provisioning uses local `git worktree add` with checkout hooks disabled. It
never clones, fetches, pushes, or creates a pull request. An existing worktree
is reused only when its repository and branch match, preserving uncommitted
changes and unpublished commits. Partial companion provisioning is retained
so a later attempt can resume. Unrelated existing directories are rejected.

`local_only: true` rejects shell lifecycle hooks and remote worker settings,
and adds local-only instructions to every worker prompt. It is an orchestration
policy, not an operating-system network sandbox for a trusted worker harness.
Git worktree and local-only workflows skip automatic workspace deletion. A
linked Git worktree remains protected if a later workflow uses directory mode.
Remove or merge retained worktrees explicitly through your normal Git workflow.

## Reuse native agents

`mode: interactive` with `existing_agent` targets an already-running Backmux
agent. The agent keeps its terminal process and persona across assignments.
Its ticket attempt has a separate run, recording interval, workspace and usage
binding. Messages and mid-task steering continue through `backmux msg`. Native
dispatch leases exclude concurrent use across project journals sharing one
originating Backmux store and release when the supervisor exits or crashes.
Independent originating stores still require receiver-side lease coordination;
assign a persistent process to one originating store until that exists.

Local LOC measurement compares the primary repository's start and finish
snapshots, including commits and remaining staged or unstaged changes while
excluding edits already present at the start. Ignored files and companion or
submodule contents are outside this count. Missing baselines and unavailable
remote measurements remain unknown; explicit imported LOC values take priority.

To work in an existing checkout with an arbitrary name, add a pool entry's
`workspace: /absolute/path/to/worktree`. Without it, the local Git worktree
strategy provisions the ticket's workspace before delivery. Remote interactive
agents use `existing_agent: name@peer` and an explicit remote workspace; these
require a workflow without `local_only: true`. A remote existing agent does not
turn local worktree provisioning into a remote clone operation.

Routing intent is recorded in attempt metrics as `target_provider`,
`target_model` and `target_effort`. It never populates the observed `provider`,
`resolved_model` or `reasoning_effort`: those require reported runtime evidence.
A tokens-only report leaves all three unknown, and performance reports count
these missing observations. Later explicit reports can differ from the target
without rewriting it. Harness names and configured quota pools do not establish
runtime identity.

Provider/model configuration is explicit; a model string does not install or
authorize its harness. Pool routing applies the configured role, observed
capacity, task complexity and quality-first rules. Helium is restricted to
low/easy work. Complex systems work requires a suitable higher-capability
entry. Shared quota pools preserve provider units and let routing avoid
high-burn pools without treating unknown usage as zero.

## Bind and inspect an attempt

A supervisor binds interactive dispatch automatically. For manual assignments or
recovered evidence, use `todo bind-run` (API `todo.bind_run`):

```sh
backmux todo bind-run 215 --proc-id a8097c785906 --start-ns 1798588800000000000 \
  --workspace /absolute/local/worktree --persona amber_sentinel \
  --provider openai --model gpt-6-astra --reasoning-effort high
backmux todo bind-run --run 42 --input-tokens 100 --cache-read-tokens 200 \
  --output-tokens 30 --end-ns 1798588860000000000
backmux todo runs 215
```

Use actual measured boundaries, not the example timestamps. Format 6 intervals
use absolute nanosecond timestamps, stored as
`recording:<proc_id>@<start_ns>..<end_ns>`; the end remains empty while open.
Replay still accepts whole-session `recording:<proc_id>` references. A bound
process cannot have overlapping attempts within the same project journal.
Reassignment, handoff, supervisor stop and recovery close the borrowed attempt
without terminating the persistent process. Native launched workers retain
their existing manager-owned launch and shutdown behavior.

Token counters are cumulative **within one attempt**, including cache reads;
repeated reports do not add the same usage twice. `--review-outcome pass|rework`
and `--findings-count` record evidence, without changing ticket state or minting
coins. Coin attribution continues through the existing supervisor award path.
`--external-key` makes recovered imports idempotent. Use `--recording-missing`
with a reason when there was no recording; do not invent one or divide bundled
usage into unsupported per-ticket figures.

Local explicit workspace paths are checked as Git worktrees. A remote absolute
path is retained for its peer; it is not validated against the local filesystem.
Remote recording playback currently reports the owning peer and unavailable
status; recording archive rendering remains local. Provider usage must be
reported by the harness or imported; missing counts and unknown actual models
are not inferred from a configured model target. The recovered #214 Comment
1355 tests preserve these limits for the Rust and Blood baselines.
