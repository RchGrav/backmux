# Backmux Todo

Run `backmux todo` or open `/todo` in the interface to see open work by priority,
who owns it, what needs a decision, and what changed in the last 24 hours.
`backmux issue` and `backmux todo` share the same private SQLite issue journal.
Linked Git worktrees share the project, including its dependencies and history.

## Try it without a model

When testing from a feature worktree, build with `make -j4 backmux` and run
`export PATH="$PWD:$PATH"` from the build directory before launching agents.
This keeps shell commands on the same version as the ACP broker.

From a trusted Git repository with at least one commit, record a reproducible problem.
Skip initialization when WORKFLOW.md already exists. Use your issue ID and revision.

```sh
backmux todo init
backmux todo create "Search jumps past the matching frame" --priority high
backmux todo investigate 1 "Search a recording with two matches and step back once."
backmux todo propose 1 "Add a replay test and make stepping back select the previous match."
backmux todo preview 1
backmux todo skills
backmux api todo.skills
```

Approval belongs to the local user. Review the proposal in a terminal outside any agent
process. These commands prepare the linked checkout and show the skill directories.

```sh
backmux todo approve 1 1
backmux todo deploy 1
backmux api todo.deploy '{"id":1}'
```

Deployment is optional. Launching a run also prepares the checkout. Repeating deployment
checks every existing file. Use `backmux todo block 2 1` to hold issue 2 until issue 1
is resolved. Use `backmux todo search "matching frame"` to find earlier reports.

## Run and review

Use the installed and authenticated harness IDs for your machine. The following example
assumes Codex implements the change and Gemini reviews it.

```sh
backmux api agent.harnesses
backmux todo run 1 --harness codex-acp --reviewer gemini
backmux todo runs 1
backmux api todo.runs '{"id":1}'
```

You can also use executable argument arrays with `--command` and `--review-command`.
For example, from the Backmux source tree you can substitute the local test adapter
with `--command "[\"python3\",\"$PWD/tests/fake_acp_agent.py\"]"`. It echoes a prompt.
The full disposable example is `make -j4 backmux-test && python3 tests/todo.py`.

- The supervisor runs in the foreground. Use `--all` for eligible work, `--jobs 2`
  for two concurrent checkouts, and `--watch` to stay available for later approvals.
  Run `backmux todo stop` from another terminal in the project to stop it.
- A project lock prevents competing supervisors. A change to eligibility stops the
  affected execution. Approval applies only to the specified proposal revision.
- Implementation and review use separate ACP brokers in the same detached checkout.
  The reviewer receives the implementation report. Review instructions ask for
  read-only work. They cannot enforce a filesystem sandbox. Use trusted adapters,
  projects and workflows. Provider charges and harness permission policies apply.
- The supervisor starts the issue before rendering the implementation prompt.
  The initial prompt shows `in-progress`. A preview before the claim shows the
  current tracker state.
- When the adapter supplies message IDs, Todo uses the final assistant message
  as the report. Earlier progress updates remain in the session transcript.
  Without IDs, Backmux treats the assistant text in a turn as one message.
- Start the report with `TODO_CONTINUE` to request another turn while budget
  remains. Start it with `TODO_BLOCKED` to report a blocker. A blocked attempt
  or exhausted turn budget leaves the issue open. Transport failures and
  deadlines use bounded exponential backoff starting at ten seconds.
- `handoff` means a report is ready for a person. Read the prompt, output, per-turn
  evidence, execution references and workspace in `todo.runs`. Inspect the checkout
  and run the tests yourself before recording `backmux todo verify 1 "evidence"`
  and `backmux todo close 1 "resolution"`. The supervisor never merges or publishes.
- Use `backmux todo retry 1` to queue another implementation attempt in the same
  checkout. The next supervisor recovers interrupted attempts by stopping recorded
  executions and marking the attempt interrupted. Inspect it before retrying.
  Worktrees are retained so unfinished edits survive crashes and handoffs.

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
| `todo.init` | Path to the newly created workflow |
| `todo.deploy` | Linked workspace and installed bundle |
| `todo.run`, `todo.stop`, `todo.retry` | Attempt counts, stop request or queue receipt |

Use `next` as `after` for more results. The status view accepts `since_ms` in Unix
milliseconds. It includes up to 20 recent events and a total count. For complete
issue history, page through `todo.show`. Check `failed` in the JSON run result.

Monty can read any of the six read methods directly.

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
Start a persistent watch directly. A one-time request can run a bounded sweep.

## Workflow and skill updates

Backmux adapts [OpenAI Symphony](../third_party/symphony/README.md) under Apache-2.0.
It uses the local tracker and ACP broker. The command does not open an HTTP listener.

Run `backmux todo init` once in the directory where you plan to start the supervisor.
It creates the adapted [WORKFLOW.md](../WORKFLOW.md) and refuses to overwrite a file.
The default workflow is `./WORKFLOW.md`. To select another Markdown file inside the
project, use `backmux todo run 1 workflows/local.md --harness codex-acp` or
`--workflow workflows/local.md`. Use `--workflow builtin` to select the compiled
template explicitly. A missing default or explicit file produces a typed error.

A workflow contains optional YAML front matter and a strict Liquid prompt. The
variables are `issue`, `role` and `attempt`. The first attempt has a null attempt
number. Use `backmux api todo.preview '{"id":1}'` to inspect the prompt, normalized
issue, scheduling limits and hooks without launching an agent. A bad variable or
filter fails the affected attempt. Missing or malformed workflow files pause
new claims. The last valid settings remain in use for active work and
`supervisor.workflow_error` reports the problem. Fix the file to resume.

For example, the following workflow selects work labeled `terminal`.

```yaml
---
tracker:
  kind: backmux
  required_labels: [terminal]
  active_states: [approved, in-progress]
  terminal_states: [closed, duplicate, wont-fix]
polling:
  interval_ms: 30000
workspace:
  root: ~/.local/state/backmux/checkouts
agent:
  max_concurrent_agents: 2
  max_concurrent_agents_by_state:
    in-progress: 1
  max_turns: 3
  max_attempts: 2
  max_retry_backoff_ms: 300000
acp:
  harness: codex-acp
  reviewer: gemini
  read_timeout_ms: 5000
  turn_timeout_ms: 1800000
  stall_timeout_ms: 300000
hooks:
  after_create: git submodule update --init --recursive
  before_run: git status --short
  after_run: git diff --stat
  before_remove: git status --short
  timeout_ms: 60000
---
Work on {{ issue.identifier }} as {{ role }}. {{ issue.description }}
Report results and evidence. Never publish or close the issue.
```

- CLI options override workflow settings. The embedded workflow limits work to
  one broker and three turns by default. A bare Markdown workflow inherits
  Symphony's defaults of ten slots, twenty turns and a one-hour turn deadline.
  Backmux caps concurrent jobs at 16 and defaults to two attempts per role.
  A nonpositive stall timeout disables inactivity detection. A read deadline
  applies to each startup exchange with the broker.
- `workspace.root` accepts absolute paths, paths relative to the workflow,
  `~/...` or a single `$VARIABLE`. The default is private Backmux storage.
  Choose a directory owned by your account with mode 0700. Checkout keys
  combine the hashed project identity, numeric issue ID and approved revision.
- Use `acp.command` and `acp.review_command` for argument arrays in place of
  named adapters. Shell hooks and workflow-provided command arrays require
  `--hooks`. Inspect the file and trust changes made while watching. The
  broker applies its normal permission policy. An unresolved permission
  request requires operator intervention. The supervisor grants no extra
  adapter permissions.
- Each shell hook is a managed job in the checkout with an execution reference,
  exit wait and default 60-second deadline. Initialization runs only on creation,
  including explicit deployment. A failed initialization or pre-run check
  prevents agent launch. Post-run and pre-removal failures are recorded and
  do not replace the original outcome.
- Directory notifications wake the scheduler on changes. A reconciliation
  deadline backs them up. A clean report hands off to a reviewer or user.
  `TODO_CONTINUE` requests another turn and, at the turn limit, a new session
  after one second if attempts remain. This avoids repeatedly running completed
  work while the issue waits for a human decision.

### Local tracker profile

`tracker.kind` defaults to `backmux`. The current project determines scope.
No tracker credentials, endpoints or environment secrets are needed. Extra
`tracker.provider` keys are preserved as opaque configuration and grant no
access. Issue IDs are stable within the project. The normalized object in
`todo.show` and `todo.preview` uses string IDs, `BM-<id>` identifiers, UTC
timestamps and priorities from 1 (critical) through 4 (low). The numeric ID
and proposal revision remain in `native_ref`. Assignment is informational.

Approved work enters `in-progress` on claim. A configured state list can narrow
eligibility. It cannot bypass approval, manual ownership or unresolved blockers.
Set labels with `backmux todo labels 1 terminal regression`. Matching requires all
configured labels and ignores case and surrounding whitespace. An empty label
list clears the issue's labels. Local operations return `issue_not_found`,
`issue_store`, `review_required` or `invalid_transition` for the corresponding
problems. Tracker pagination is local. There are no network rate limits.

`todo.status` includes `running`, `retrying`, `agent_totals`, `rate_limits`,
and the latest 25 workspace and lifecycle records. Context occupancy is distinct
from token totals. Totals use absolute counters where the adapter supplies them.
Per-run counters remain null until reported or derived from input and output
counts. Neither missing usage nor zero totals establishes that a provider
charged nothing.
A project lock protects the supervisor. See `todo.runs` for the chronological
sequence of hook and turn executions.

### Checkout retirement

The supervisor checks for terminal issues at startup and when active attempts
have drained. Closing, marking duplicate or marking won't-fix can retire a
registered checkout. Defer and loss of eligibility stop work and retain the
checkout. Backmux checks identity, Git history, ignored files and local edits
before requesting ordinary Git worktree removal. It leaves uncertain checkouts
in place. Check `workspaces[].detail` in `todo.status` for retained work.
Only verified generated skill files are exempt from the untracked-file check.

### Updating the bundled skills

The binary embeds the original seven Symphony skill documents and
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
make -j4 backmux backmux-test
python3 tests/todo.py
./backmux api todo.skills
```

The build embeds the reviewed sources. No Python installation is needed to
adapt skills at runtime. The optional upstream land watcher requires Python
when separately invoked. The supervisor never invokes it.
