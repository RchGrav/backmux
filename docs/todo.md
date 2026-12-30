# Backmux Todo

Backmux Todo tracks project issues and supervises agents through the
Agent Client Protocol (ACP). Run `backmux todo` to see open work,
pending decisions and supervisor status.

The [bundled workflow](../WORKFLOW.md) directs each agent to update one
workpad, publish a pull request (PR) and address feedback.
A human moves the ticket to `Merging` to approve the merge.
See the [review and execution handoff](todo-handoff.md) for a complete walkthrough.

**Use a trusted repository and workflow.** The supervisor runs configured
hooks and ACP commands, including changes loaded while it runs. Agents can
spend provider credit and use the permissions of their harness and available
tools. The supplied workflow instructs them to push branches, respond to PR
reviews, and merge after human approval. The supplied cleanup hook closes open PRs for the workspace branch.
**Dedicate a workspace root to each project.** At startup, terminal ticket
cleanup can delete matching `BM-<id>` directories in a configured root, including
pre-existing checkouts, ignored files and unpublished commits. Backmux also
cleans registered checkouts from earlier roots and hosts. Keep other work
outside these directories.

## Give remote agents access to this project's tickets

Run `backmux todo share mac` from the project that owns the tickets.
Replace `mac` with a linked machine from `backmux remote ls`. This currently
requires a saved `ssh HOST` command, Python 3 and Backmux on the remote machine.
The command stays in the foreground. To keep it running after you disconnect,
use `backmux server --name studio-todo -w backmux todo share mac` and read
the workspace setting with `backmux logs studio-todo`.

On the remote machine, give the agent or its Backmux MCP server the
printed `BACKMUX_TODO_WORKSPACE` environment variable. Expand `$HOME` to
the remote account's home directory when entering a literal path.
Processes under that account can list and read tickets, comment, assign
work and move it into progress, review or rework. Changes are made as the
sharing account on the original project. The remote journal stays separate.
The connection does not grant access to launch jobs or approve merges.

Stop the foreground command or run `backmux end studio-todo` to revoke
live access. Clients with the setting fail when disconnected. Remove the
setting to return to the remote machine's own tickets.

## Try it

From a built feature checkout, use `export PATH="$PWD:$PATH"` before starting
Backmux so agent shell commands use the same version as the supervisor.
Run `backmux todo init` in a Git project with a commit if it has no
`WORKFLOW.md`. Inspect an existing workflow before running it. The built-in
workflow uses the GitHub CLI, PR label `symphony`, runtime validation and media
requirements. Check these settings in your repo.

Set `integration_branch = "dev"` in `.backmux/project.toml` for a project
that integrates on dev. The supplied checkout hook clones that branch. The
worker prompt and pull, push and land skills use it for synchronization and
pull requests. The release skill still uses main. Without an explicit branch,
Git clones the remote default and the supplied instructions assume main.
Existing custom workflows keep their literal branch names. Review older
copies of WORKFLOW.md before switching branches.

```sh
backmux todo create "Search skips the matching frame" --state Backlog \
  --note "Validation: search a recording with two matches and step back once."
backmux todo show 1
backmux todo preview 1
backmux todo skills
backmux api agent.harnesses
```

Substitute your issue number. `Backlog` keeps this example out of dispatch.
New tickets default to `Todo`. A reviewer can file a confirmed defect directly.

For proposals, `backmux issue approve <id> <revision>` makes the approved
issue eligible under the same routing rules as a new ticket. Starting the
supervisor also picks up previously approved issues. The supervisor enrolls
the issue when it claims the work. The worker receives the original report,
investigation, current proposal and any previous report for that revision.
A pending proposal alone cannot trigger dispatch.

The next example queues the Backlog ticket and starts the supervisor.

```sh
backmux todo state 1 Todo
backmux todo run --harness codex-acp
```

The supervisor runs in the foreground. From another terminal in the same
project, use `backmux todo`, `backmux todo runs 1`, or `backmux todo stop`.
Use `backmux todo deploy 1` to prepare a checkout without launching ACP.
Every run prepares its checkout and installs the skills automatically.

For a disposable test without a provider, run
`make -j4 backmux-test && python3 tests/todo.py` from the Backmux checkout.
The test ACP harness uses the real tracker in disposable workspaces and
simulates the GitHub side of the workflow.

## How a ticket moves

| State | What happens |
| --- | --- |
| Backlog | A human decides when to move the ticket to Todo. |
| Todo | The agent moves the ticket to In Progress before creating the workpad and planning. Open prerequisites prevent dispatch. |
| In Progress | The agent updates the same workpad, validates, pushes, links the PR and addresses feedback. |
| Agent Review | Autonomous peer review by a distinct `reviewer` harness. Flagged epic/arch tickets escalate to `review.escalation_state` (`Human Review` by default, or `Supervisor Review`). |
| Supervisor Review | Technical review lane for orchestrated/multi-machine runs. Opt `"supervisor review"` into `tracker.active_states` to dispatch an `orchestrator` pool harness (excluding `last_implementer`); otherwise pauses cleanly for an external supervisor without inflating Human Review counts. |
| Human Review | Work pauses for review. Use `backmux todo state 1 Rework` for changes or `backmux todo state 1 Merging` to approve landing. |
| Rework | The prompt calls for closing the previous PR, removing the workpad, and starting a fresh branch and plan. |
| Merging | The agent follows the land skill until the PR merges, then moves the ticket to Done. |
| Done, Closed, Cancelled, Canceled, Duplicate | The supervisor stops work and checks the checkout for retirement. |

The workflow defines the quality bar. The supervisor reads ticket state and
records attempts. It does not post separate summary comments or infer status
from the words in a report. `todo.show` exposes the current comments, including
each comment's ID, resolved flag and workpad marker. Editing preserves its ID.
The journal retains past edits even when the agent removes a comment for rework.

## API, MCP and Monty

`backmux api help '{"query":"todo"}'` lists methods. Use
`backmux api help '{"method":"todo.run"}'` for one schema. MCP clients discover the
same actions with `backmux_describe` and use `backmux_call` with target `backmux`.
The broker enforces local-user controls even if the caller supplies a script.

| JSON methods | Result |
| --- | --- |
| `todo.list`, `todo.show`, `todo.status` | Search, history, totals, recent changes and supervisor state |
| `todo.preview`, `todo.skills`, `todo.runs` | Rendered instructions, skill contents and execution evidence |
| `todo.create`, `todo.update` | Issue and event number |
| `todo.upload`, `todo.asset` | Store or read a chunk of a ticket attachment |
| `todo.init` | Path to the newly created workflow |
| `todo.deploy` | Workspace directory and installed bundle |
| `todo.run`, `todo.stop` | Attempt counts or stop request |

For a dependent ticket, pass the prerequisite’s numeric ID as `blockedBy`
to `todo.create` or use `backmux todo create "Follow-up" --blockedBy 1`.
Read the prerequisite IDs in the `blocked_by` list from `todo.show`.

Use `next` as `after` for more results. The status view accepts `since_ms` in Unix
milliseconds. It includes up to 12 recent events (single-line summaries) and a total count. For complete
issue history, page through `todo.show`. Check `todo.runs` for individual results.

Monty can call the read methods directly, including `todo.asset`. The deployed
`backmux-todo/media.py` helper uses `todo.upload` to store a video in the
private journal. Add the returned `backmux://todo/…` URL to a workpad. To
retrieve it, pass the ticket number and asset ID to `todo.asset`, decode each
base64 chunk and pass `next` as `offset` until it is null. These URLs are
project references. They require no web server.

```sh
backmux api script.run '{"source":"[i for i in todo.status()[\"issues\"] if i[\"next_action\"] == \"ready\"]"}'
```

For an effect, supply the exact method, arguments and a fresh `request.id` to
`script.run`. The host limits the script to those requests. For example, with jq installed,

```sh
id=$(backmux api request.id | jq -r .data.id)
backmux api script.run "$(jq -nc --arg id "$id" '{
  source:"request.submit(id=inputs[\"id\"])",inputs:{id:$id},allow:["request.submit"],
  requests:[{id:$id,method:"todo.create",arguments:{title:"Inspect replay regression"}}]
}')"
```

Recover a receipt with `request.read`. Reusing an ID cannot repeat the effect.
Start the supervisor directly with `backmux todo run`.

## Portable ticket snapshots (`.backmux/tickets.json`)

Backmux stores each project's live journal in a private per-machine SQLite
database keyed to the local Git directory. To share tickets, states, labels,
dependencies, comments, and event history across machines without sharing
machine-local execution handles or secrets, export a Git-tracked snapshot:

```sh
backmux todo export [<file>]                # default: .backmux/tickets.json
backmux todo import [<file>] [--replace]    # requires a local user
```

Exports pass through the vault masker and strip local `execution` and `process`
handles.

### Peer-agent sync and `issue_reviewer` boundary

- `backmux todo export` (`todo.export`) is safe for agents inside panes.
- `backmux todo import` (`todo.import`) requires a local user (`issue_reviewer`)
  and is refused inside agent-tagged panes so agents cannot bypass proposal
  approval or inject state transitions directly into the journal.
- **Cross-machine convention:** designate one host's SQLite store as
  authoritative. After creating or updating tickets, run `backmux todo export`
  and commit `.backmux/tickets.json` (on your feature branch or as a single-file
  commit on clean `dev`). On secondary machines, a local user (outside an
  agent-tagged pane) pulls and runs `backmux todo import`.

## Web interface and floating Todo window

Open the floating, movable, resizable **Todo** window inside any Backmux
terminal session with `Ctrl-Space o` (configurable via
`backmux config set todo-key <char>`) or by clicking **Todo** on the bottom bar.
It stays visible while you click into exposed panes, preserves selection, scroll
and unsent drafts when hidden, supports compact pinned-run mode (`Ctrl-P`),
expand/restore (`Ctrl-E`), keyboard move/resize (`Alt-arrows` /
`Alt-Shift-arrows`), and bracketed paste protection.

Serve the responsive Backmux Todo HTTPS, HTTP/2 and WebSocket web interface
with automatic Let's Encrypt certificates (RFC 8738 `shortlived` IP certs and
standard FQDN certs) using `backmux web` or `backmux todo web`. Run
`backmux help web` for listener, ACME, reverse-proxy (`--http-only`),
`--proxy-protocol`, `--self-signed`, and token options.

## Workflow and scheduler

Backmux Todo reads issue state from the local project journal. The supervisor
prepares a directory for each ticket and launches ACP agents. See
[workflow sources and attribution](../third_party/symphony/README.md).

The supplied creation hook shallow-clones the project origin
(or the local project when it has no origin) and initializes its submodules.
The supplied `acp.codex_config` sets GPT-5.5, xhigh effort, inherited environment,
approval policy `never`, workspace-write and network access through the Codex ACP
adapter. Other harnesses use their own settings. The supervisor
does not open an HTTP listener.

The default workflow is `./WORKFLOW.md`. Use `--workflow builtin` for the
compiled copy, or pass another workflow path. `init` refuses
to overwrite files. If you previously generated a workflow, compare it with
the new version before running. The former proposal and separate reviewer
workflow used different state names and instructions.

The strict Liquid template receives `issue`, `attempt` and `integration_branch`. The initial attempt
is null. A retry or continuation receives a positive number. Unknown variables
and filters fail the affected attempt. The supervisor reloads the workflow on
changes. Invalid settings set `supervisor.workflow_error`. The supervisor keeps using
the last valid settings for active work and new claims.

- Backmux reconciles on journal changes, workflow edits and worker exits.
  It accepts `polling.interval_ms` for compatibility. No timer scans
  the local queue. The workflow allows ten agents and twenty turns per session. `agent.max_concurrent_agents_by_state` limits each current state
  independently. `tracker.required_labels` requires every listed label.
  Comparisons ignore case and surrounding whitespace.
- Each successful turn refreshes the ticket. While the ticket remains active
  and routable, the next turn uses the original continuation guidance on the
  same ACP session. One second after a normal worker exit, the supervisor
  checks eligibility again before starting another session. Failure retries start at ten seconds and double up to
  `agent.max_retry_backoff_ms` (300000 by default). Attempts have no fixed cap.
  Each retry refreshes its ticket independently. A failed refresh or a full
  slot requeues that ticket with backoff. The supervisor owns running claims,
  retry deadlines and host preference in memory. The journal records outcomes
  and estimated due times for inspection. Restart builds a fresh schedule
  from current tracker state. A worker that moves its own ticket out of scope
  can be stopped before its final message arrives. In that case the ticket
  keeps the transition and the run reports `stopped` with a reason.
- Set `acp.harness` or an `acp.command` argument array. CLI options override
  the workflow. The defaults for `read_timeout_ms`, `turn_timeout_ms` and
  `stall_timeout_ms` are 5000, 3600000 and 300000 respectively. For local
  workers, each ACP stream update resets the turn silence deadline. The
  supervisor also checks local ACP activity against the stall timeout. A nonpositive stall timeout
  disables that check. Hook timeouts bound the whole hook. A broker permission request
  requiring operator input blocks redispatch for the current supervisor.
- `workspace.root` accepts absolute paths, paths relative to the workflow,
  `~/...` or a single `$VARIABLE`. The supplied root is `~/code/symphony-workspaces`.
  Without a configured root, Backmux uses `symphony_workspaces` under the
  system temporary directory. Use a separate root per project to avoid
  collisions between identical ticket numbers. The root must belong to
  your account and disallow group and other writes. Each ticket keeps
  its own `BM-<id>` checkout across sessions. Existing checkouts can be
  registered without running `after_create` again. Backmux checks the owner,
  canonical path and any recorded project binding before reuse. Startup
  skips unbound directories in the shared default temporary root during cleanup.
  A project lock prevents competing
  supervisors. Restart stops any recorded orphan executions, marks attempts
  interrupted and reconciles active tickets with the tracker.
- `hooks.after_create` runs once at creation. `before_run` runs before ACP
  starts. Failure prevents launch. A failed creation removes the partial workspace. `after_run` and `before_remove` are best
  effort. Each hook runs as a Backmux job in the checkout. Default
  `hooks.timeout_ms` is 60000.
- The supervisor checks terminal workspaces at startup and during operation.
  It verifies the directory identity before and after the cleanup hook. Inspect `workspaces[].detail` for
  retained work. Nonterminal states such as Human Review keep the checkout.

### SSH workers

Omit `worker` to run locally. To run agents over SSH, add the
following to the workflow front matter.

```yaml
worker:
  ssh_hosts: [copper, iron]
  max_concurrent_agents_per_host: 1
```

Use trusted SSH destinations or saved Backmux transports. Each host needs
Python 3, a matching Backmux executable, the ACP harness, repository access
and the tools used by the hooks. Use a noninteractive SSH configuration.
Set `workspace.root` to an absolute remote path, `~/...` or a remote
`$VARIABLE`. The default root on a remote worker is `/tmp/symphony_workspaces`.

The supervisor assigns each attempt to one host. It waits when the pool
is full and prefers the previous host on retry. Skills and hooks run in
the assigned directory. The supervisor forwards ticket operations over
a separate SSH stream using a private, temporary Unix socket. Each host
keeps its own workspace. Inspect `worker_host` and `workspace` in
`todo.runs`. Keep a host configured until cleanup has finished there.

Backmux uses its [remote shim](remote.md#protocol-streams) for the ACP
harness and the tracker connection. The worker must support that shim.
If SSH drops during a turn, the remote holders keep both processes alive.
The relays reconnect to those holders and resume delivery. Todo keeps
the same run, ACP session and slot. A quiet remote turn has no local
`turn_timeout_ms` or `stall_timeout_ms` deadline. Startup and hook
deadlines still apply.

A silent or unreachable worker can hold a slot indefinitely. The supervisor
can act on a reported exit, a tracker change or an explicit stop. Delivering
a stop to an unreachable host can take until the connection returns.
Restarting the supervisor or losing the holder falls outside SSH recovery.

### Tracker and activity records

Set `tracker.kind` to `backmux`. The current project determines scope.
No external tracker credentials are needed. Unknown `tracker.provider` keys
are opaque. Normalized tickets use string IDs, `BM-<id>` identifiers, UTC
timestamps and priorities from 1 (critical) through 4 (low). The numeric ID
is in `native_ref`. Set `tracker.provider.assignee` to restrict dispatch to one assignee. Use
`backmux todo labels 1 terminal regression` to replace ticket labels.

`todo.status` includes running, retrying and blocked work, token totals and rate limits for
the current or most recent supervisor, and the latest 25 workspace and lifecycle records. Per-run token
counts stay null until the harness reports usage. Context occupancy is a
separate gauge. A zero aggregate does not establish that a run was free.

`todo.runs` includes the rendered prompt, individual steps, final ACP message,
execution, session and task ID. Use the task ID to correlate activity.

```sh
backmux api todo.runs '{"id":1}'
backmux api task.activity '{"task":"<task-id>"}'
```

The `todo.run` event records the claim. `todo.execution` and `todo.session`
record the execution reference and ACP session as they become available.
`todo.result` records the outcome and a concise reason for failure or interruption.
The activity reader fills missing context on older records from the matching
run. Use the ACP transcript for progress messages and tool output.
Todo timestamps use Unix milliseconds. The ACP recorder converts its own
event times to Unix nanoseconds for libth. Match the execution and session
before comparing timestamps. A supervisor event can occur between frames.

### Persona continuity, usage and routing

A persona is a persistent identity, separate from its harness, provider and
model. `backmux agents dossier <id_or_name>` shows its accomplishments and
project-scoped notes. Supervisor bindings accept a Backmux process ID or its
recorded display name; authorization resolves that identity before comparing
it with the caller. Completion awards deduplicate by project, ticket, persona
and award kind. Replaying the same award does not mint another copy.

Use the performance report to inspect observations before choosing a model:

```sh
backmux agents performance --by model --family implementation --json
backmux agents performance --by persona --persona amber_sentinel --json
backmux api todo.performance '{"by":"assignment","issue_id":203}'
backmux agents economy --json
```

`todo.attribute` records an attempt's persona, role, provider, resolved model,
reasoning effort, task family, complexity, timestamps, review findings, rework
and outcome. Use `attempt_id` to update the same attempt, or a stable
`external_key` when importing it. Actual reported model changes retain model
intervals. Implementer and reviewer contributions remain separate. Performance
reports show sample sizes and missing observations; insufficient evidence
leaves a winner undetermined. A requested model is not evidence of which model
actually ran. Provide resolved model/version information from the harness or
provider response, and leave unavailable fields unknown.

The economy report reads global issuance, circulating balances, spending,
transfers, existing reward prices and affordability; open bounty totals are
scoped to the selected project. Historical awards and lifetime earnings remain
intact. It neither establishes an exchange rate between coins, tokens and
provider percentages nor changes prices automatically.

An operator or bound ticket supervisor can choose a returning persona with
`backmux agents resurrect --persona <id_or_name> --run <process_id>
--issue <ticket_id>` (the positional persona form is also accepted).
A conflicting live lease is rejected. The existing weighted lottery remains
available for launches without an explicit persona selection. Reentry spends
10 coins when funded; an explicit selection can restore an unfunded persona
without making its balance negative. Restoration preserves accomplishments,
project notes and lifetime earnings. Local `process.launch` calls accept an
authorized `BACKMUX_PERSONA_ID` with ticket context and reject invalid or busy
selections before launch. Remote native launches through SSH still bypass
persona reservation; their environment alone does not prove a restored lease.

`todo.status` includes a rolling `burn` report, also available through
`todo.burn`, MCP and the Todo usage detail view:

```sh
backmux api todo.burn '{"window_sec":300}'
backmux api todo.route '{"issue_id":203}'
```

Token rates sum observed increments over one common wall-time window, including
completed runs that contributed during that window. Reports group by run,
persona, provider, model and supervisor. Input, output, cached and reasoning
counts remain separate; cached/reasoning subsets are not added twice to a
reported total. Provider quota windows and their reset times are separate from
token totals and context occupancy. Agents using the same account window must
share a `quota_pool`; their remaining capacity is counted once. Percentage-point
burn requires successive observations within the same reset epoch; one sample
only establishes a remaining budget. A reset deadline passing leaves capacity
unknown until another observation arrives. Sample ages, missing reporters and
unmeasured initial or completion-only observations expose coverage limits.

Collection depends on reported evidence. ACP usage notifications feed the
collector; native runners can import `.backmux-quota.json` when a run completes.
External reporters can send cumulative counters and quota samples through
`todo.observe_usage`. Use a stable `counter_key`, or `session_id` plus
`counter_id`, across reconnects and host changes. Independent counters need
distinct IDs. Preserve the original `ts_ms` when replaying a sample so a retry
does not become a new observation. Mark a known zero start with `has_start_baseline`, a genuine reset
with `explicit_reset`, and completion-only reporting with `completion_only`.
Without a baseline, the first cumulative reading is unmeasured prior work.
Backmux does not discover every native provider's live usage automatically.
Zero totals or empty tables do not establish zero spend or a working telemetry
pipeline.

Configure the workflow `pool` with each entry's `harness`, `provider`, `model`,
`reasoning_effort`, `cost_tier`, `quota_pool`, roles and concurrency limits.
Use installed, authenticated harnesses and models available to those accounts.
Routing favors economical settings for routine work and higher effort for
architecture, concurrency and difficult reviews; failures and rework can
escalate the next attempt. Depleted or rapidly burning shared quota pools can
shift eligible work to another configured provider, including OpenAI/Codex.
Unknown capacity is not an unlimited quota. Inspect `todo.route` for the
selected candidate, task demands and rationale before applying an override.

`todo.route` accepts `override_agent`, `override_provider`, `override_model`,
`override_reasoning_effort` and `override_persona`. Without `apply`, these are
preview-only. A human operator or the bound supervisor may persist them with
`apply: true`, or remove them with `clear_override: true`. Explicit selections
constrain routing; an exhausted or otherwise ineligible selection can leave no
candidate. Check the recorded outcome and resolved model after execution.

### Updating the bundled skills

The binary embeds the original seven source skill documents and
[the Monty mapping](../scripts/symphony_skills.py). It calls `script.run` with no
application grants. The host validates the plan and writes only inside the checkout,
before ACP session initialization. The default locations are
`.agents/skills/backmux-*/SKILL.md` and `.claude/skills/backmux-*/SKILL.md`.
Use `--skills-dir .example/skills` for another workspace discovery convention.
Skill discovery depends on the harness. The prompt also names the local files.
Backmux refuses symlinked directories and conflicting files. Compare a changed
bundle with `todo.skills` and preserve any edits before moving older files aside.

To refresh the upstream version, replace the matching files in
`third_party/symphony`, update its source revision and review both mapping scripts.
Run the following from the source tree.

```sh
python3 scripts/symphony_prompts.py
git diff -- WORKFLOW.md scripts/symphony_continuation.txt
python3 scripts/symphony_prompts.py --check
python3 tests/symphony_parity.py
make -j4 backmux backmux-test
python3 tests/todo.py
./backmux api todo.skills
```

The build embeds the reviewed sources. No Python installation is needed to
adapt skills at runtime. The media helper, PR validator and upstream land watcher require Python
when separately invoked. The SSH workspace helper also needs Python 3.9 or newer.
