# Backmux Todo review and execution handoff

A reviewer can file a confirmed bug directly. An implementation worker can then
pick it up without a proposal. The reviewer and worker can use different models.

## Give Gemini a review

Open a fresh Gemini ACP session in the project through Backmux. Use the same
machine and project as the tracker you want to populate. Git does not transfer
the project journal. Check `backmux todo` first. With the supervisor inactive,
tickets accumulate until you start it. With it active, a new `Todo` ticket
can start work immediately. For capture only during an active run, ask the
reviewer to set `state` to `Backlog`.

Suggested prompt for one review pass

> Review this project end to end. Record confirmed defects directly in Backmux
> Todo. Test the behavior a user sees where possible. For each finding, search
> with `todo.list` first. Add evidence to an existing match or use `todo.create`
> with a short title and a note containing the affected file and location,
> reproduction, expected and observed results, impact and a verification check.
> Use state `Todo`. Skip preferences, speculative improvements and questions
> that need a design decision. Do not propose, implement, approve or merge
> changes or delegate the review. Return the ticket IDs, areas covered and
> anything you could not verify. Stop after the report.

The reviewer can use MCP `backmux_call` with target `backmux` and the same
actions as the JSON API. For example, the following call **creates a ticket**
in the current project. Use it only for a real finding with the relevant details.

```sh
backmux api todo.create '{"title":"Resize loses edits","note":"Editor resize handler. Type x, resize to 80x24. The buffer resets. Verify that x survives."}'
```

## Run the queue

1. In your local terminal, run `backmux todo` and `backmux api agent.harnesses`.
   Check the eligible work, including previously approved issues. Starting a
   supervisor covers **the whole project**. One job limits concurrency, not
   the total number of attempts or provider spending.
2. Review `WORKFLOW.md`. Use `backmux todo init` only in a project that lacks
   one. Check the checkout source, integration branch, credentials for GitHub
   CLI, hooks and dedicated workspace root. [Cleanup](todo.md) can delete
   terminal workspaces and close open PRs on their branches. This repository
   sets the integration branch to `dev`.
3. Inspect a ticket with `backmux todo show 12` and `backmux todo preview 12`,
   replacing 12 with its ID. For a deferred ticket, `backmux todo state 12 Todo`
   releases it. A finding created in `Todo` already qualifies if routing rules
   and dependencies permit.
4. Start `backmux todo run --harness codex-acp --jobs 1` in the foreground,
   substituting your chosen worker harness. The supervisor prepares the checkout,
   deploys the skills through Monty and starts ACP. Follow progress in another
   terminal with `backmux todo` and `backmux todo runs 12`.

The supplied workflow tells the worker to move to `In Progress`, maintain one
workpad, reproduce the problem, implement and verify the change, push a branch,
attach a PR, address feedback and move to `Human Review`. At that point
dispatch pauses for that ticket. Inspect the diff and verification evidence.

| Decision | Command | Expected next step |
| --- | --- | --- |
| Request changes | `backmux todo state 12 Rework` | The worker closes the prior PR, replaces the workpad and starts a fresh branch from the integration branch. |
| Approve landing | `backmux todo state 12 Merging` | The worker follows the land skill and sets `Done` after the PR merges. |
| Stop the supervisor | `backmux todo stop` | Stop active jobs too. Inspect work and state before restarting. |

Human selection of `Merging` is a workflow instruction. An unrestricted MCP
client can also set that state, as [the broker test](../tests/project_catalog.py)
demonstrates. A tracker state alone does not prove that a human reviewed the PR.

## If nothing happens

- **No run** — Check `backmux api todo.status` for supervisor activity, the
  ticket's `next_action`, dependencies, labels, assignee, capacity and workflow
  errors. Use `backmux todo show 12` for the event history. A new ticket uses
  `blockedBy` for a prerequisite ID. Read dependencies in `blocked_by`.
- **Existing proposals** — A pending proposal stays pending. If you choose to
  approve one, inspect `backmux issue show 12` and use the exact revision shown
  by `backmux todo`, for example `backmux issue approve 12 2`. The supervisor
  claims the approved revision once and enrolls it as `Todo`. The worker gets
  the report, latest investigation, current proposal and previous run report
  for that revision when available. This [manual decision path](issues.md)
  is separate from filing a confirmed bug.
- **Repeated attempts** — Check `backmux api todo.runs '{"id":12}'` for the actual
  prompt, failure, execution and ACP session. Correlate the task with
  `task.activity`. A successful response alone cannot close a ticket. Active
  work can continue across sessions. Failure backoff starts at ten seconds and
  defaults to a five-minute cap. There is no fixed attempt limit.
- **Disconnected worker** — A live remote holder keeps the ACP session and
  slot during SSH loss. A quiet remote turn can retain that slot indefinitely.
  Check [remote recovery limits](todo.md#ssh-workers) before starting another job.

## Verification record

I reproduced the approval regression in disposable projects. At `5dd3d0a5`,
approval produced one run containing the report, investigation and proposal.
At `71153876`, the same approval produced zero runs. Explicit enrollment
started a worker with only the report. The investigation and proposal were
still in the journal. With the repair at `2e60d445`, approval again produced
one run containing all three fields without a second state command.

**Verified scope** — The local Backmux flow passed with scripted ACP participants.
The tracker, broker, MCP calls, supervisor, workspaces, checks, commits, pushes
and merge into a disposable Git remote were real. The test selected review
states, simulated PR links and used a local fast-forward to represent landing.
The production executable passed capture through ACP and MCP. The full test
uses the test executable to represent a local operator. A recognized agent
cannot initialize or start the production supervisor.

The [source record](../third_party/symphony/README.md) identifies the supplied
0.0.3 archive. All 15 retained upstream files matched that archive byte for
byte. The generated workflow body and continuation matched after reversing the
documented bindings. This comparison covers the prompt text, not its execution.

| Reference checks in the supplied archive | Backmux evidence |
| --- | --- |
| [Specification](../third_party/symphony/SPEC.md) §§17.1–17.2, invalid reload, failed creation and cleanup in `core_test.exs:297` and `workspace_and_config_test.exs:303,903` | `tests/todo.py` exercises reload, hooks, failed checkout recovery and cleanup. `tests/todo_branch.py` checks branch selection. |
| §§17.3–17.4, reconciliation, label changes, continuation and retries in `core_test.exs:478,541,850,1022,1062,1102` | `tests/todo.py` and `tests/todo_service.py` exercise routing, retry limits on delay, workspace retention, cancellation and recovery. `tests/todo_intake.py` covers direct intake, fresh rework, approval, blockers and startup. |
| §§17.5–17.7, retries and stalls in `orchestrator_status_test.exs:717,903` | ACP session tests, task activity, operator context and reconnect tests cover Backmux behavior. A separate loopback SSH disconnect resumed the same PID and session with one dispatch and one tracker mutation. |
| §17.8, live integration | Skipped real providers, Linear, hosted GitHub PR review, CI and landing. No paid review was started. |

**Certification limit** — The reference Elixir suite was inspected, not executed.
The local tests establish the behaviors above. They cannot certify identical
operation or full §18.1 conformance. Backmux uses journal events instead of
periodic polling, ACP instead of the Codex app-server protocol, a project
journal in place of Linear, a configurable integration branch and its own
remote recovery. Approved manual issues are a Backmux extension. These differences
can affect timing, who can change state, what a worker receives and how it resumes.

Reproduce the local checks from a built Backmux source tree with a temporary
directory outside any Git project. The tests use disposable stores.

```sh
make -j4 backmux backmux-test
python3 scripts/symphony_prompts.py --check
python3 tests/symphony_parity.py
BACKMUX_TEST_BIN=./backmux python3 tests/todo_intake.py --capture-only
bash tests/test_project_history.sh
BACKMUX_TEST_BIN=./backmux-test bash tests/test_operator_context.sh
cargo test --locked -p backmux --lib api::tasks::issues
```
