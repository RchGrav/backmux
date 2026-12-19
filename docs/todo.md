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
Use the ID and revision printed by the commands in place of the example numbers.

```sh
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
- The default prompt asks for a workpad, evidence and outstanding risks. A response
  beginning with `TODO_CONTINUE` requests another turn in the same session.
  `TODO_BLOCKED` or exhausted turns leave the issue open. Transport failures and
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
The local tracker, filesystem notifications and ACP replace the Linear polling loop
and Codex-specific app server. There is no separate HTTP listener.

Backmux reads the project root's [WORKFLOW.md](../WORKFLOW.md) or falls back to the
compiled version. Select another project file with `--workflow WORKFLOW-local.md`.
The prompt uses strict Liquid variables `issue`, `role` and `attempt`. The optional
YAML front matter accepts `tracker.kind: backmux` and the agent settings shown in
the default file. Explicit CLI settings override the file. While watching, invalid
configuration pauses new claims and appears in `supervisor.workflow_error`.
Fix the file to resume. Existing turns keep their original limits.

Optional shell hooks require `--hooks`. Review the scripts and any changes made
while watching. Each is a managed job in the linked worktree, with an exit wait
and a default 60-second deadline. For example,

```yaml
---
hooks:
  after_create: git submodule update --init --recursive
  before_run: git status --short
  after_run: git diff --stat
  timeout_ms: 60000
---
Work on {{ issue.identifier }} as {{ role }}. {{ issue.description }}
```

The first run initializes a checkout even if `todo.deploy` prepared it earlier.
A failed setup or pre-run check prevents the agent from starting. Post-run failures
are recorded in the steps without repeating completed work.
There is no automatic checkout removal or `before_remove` hook. Inspect detached
commits, ignored files and local edits before retiring a checkout with Git.
The YAML subset uses literal values. Shell variables are available inside hooks.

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
