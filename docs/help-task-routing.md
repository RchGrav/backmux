# Help routing analysis and proposal

Status: draft for review, 2026-12-18. Nothing here is implemented except the
existing reader detection described below. The keys/api-key collision fix on
`feature/help-keys-collision` is a separate, unverified change.

## Thesis

Help should open on the reader's situation and intent, not on an inventory of
commands. The command index is a reference appendix. Two readers exist today
(person, agent) and the codebase already proves the intent-first form works
for agents: the task pages (`tasks/look.txt`, `drive.txt`, `job.txt`, ...) are
complete workflows with prerequisites, copyable sequences, failure modes and
a next step. The person-facing surfaces have no equivalent coverage, and no
reader is routed by the task they were started for.

## What exists (verified against dev 93f3a143)

| Mechanism | Where | Behavior |
| --- | --- | --- |
| Reader detection | `src/runtime/help_reader.c` | inside/outside from `BACKMUX_ID`/`BACKMUX_NAME`; operator from `BACKMUX_ROLE`; agent from harness ancestry (registry + configured `agents`, matched by comm, argv or executable path via `AgentMatcher`) |
| Reader-tagged pages | `crates/backmux-app/src/help.rs` | `[agent]`, `[person]`, `[inside]`, `[outside]`, `[all]` blocks; `{name}`, `{parent}`, `{last_from}`, `{inbox}` placeholders filled from the store |
| Operator front page | `src/cli/help/operator.txt` | identity, report-back command, four links |
| Worker task index | `src/cli/help/tasks/index.txt` | intent groups: look/drive/test/assist, delegate/reply/replies, job/serve/check/cleanup |
| Task pages | `src/cli/help/tasks/*.txt` | one workflow per intent, ~20 lines each |
| Person front page | `src/cli/help/overview.txt` | already task-shaped: launch, drive, manage, find help |
| Command index | `src/cli/help/index.txt`, `topics.txt` | ~50 verbs grouped by command category |
| Search | `crates/backmux-app/src/help/search.rs` | word ranking, synonym boosts, typo tolerance; query-driven only |
| Agent system prompt | `crates/backmux/src/acp/system_prompt.rs`, `operator.rs` | ACP brokers prepend tool preference, history guidance and an operator context block to turn 1 |

### Observed from inside Cline (operator role)

`backmux help` returns nine lines: agent name, parent, the exact `msg`
command to report back, and four links. This is the model to extend, not
replace. Its escape hatch (`help <words>`) drops the reader into word
guessing when the links do not cover the need.

## Defects this analysis must catch

1. **Topic collisions.** `help keys` meant the keyboard reference before
   a643c099 and credential setup after it. A reader searching for either
   intent can land on the other. (Fix drafted on the feature branch.)
2. **Intent with no landing page.** "Add a key to the vault" resolves to
   `secret set <name>`, but no person-facing task page states that intent;
   the index scatters `secret`, `provider`, `connect`, `keys` across three
   sections. A 20-minute search was observed.
3. **Command-first index as front door.** A lost reader eventually reaches
   `help all` and must map intent to verb unaided.
4. **No task binding.** The task store knows the caller's selected task
   (`task.current`), and delegation records the handoff, but help never
   consults it. An agent delegated "verify terminal search" receives the
   same generic index as one configuring providers.

## Proposal A: agent help reads as a prompt

The user's sketch (2026-12-18) illustrates the register only; it is not
candidate text. The shipped page follows the product-language rules and is
written fresh against observed behavior.

The agent front page becomes a situational briefing in direct prose, in the
register of the ACP system prompt, stating facts the reader can rely on:

- Identity and position: name, parent, how to report back (already present).
- What Backmux is for them: managed host processes (not containers) with
  Docker-style commands; terminal apps driven by virtual keyboard and mouse;
  agents on remote hosts; messaging and orchestration across harnesses.
- Verified environment facts, each stated only when observed: whether an
  ACP broker controls this harness, whether the Backmux MCP server was
  autoconfigured (the broker injects it; `system_prompt.rs` already asserts
  tool preference), CLI availability as the alternative.
- One route per capability, named by subject: `backmux help run`, `peek`,
  `msg`, `remote`, `job`. No shadow of a doubt about where to turn.

Constraints from the product-language rules: every claim traceable to the
parser, handler or data model; conventional technical English; distinguish
observed facts from suspected ones. The existing `[agent]` tag machinery
carries the prose; the environment facts need new placeholder variables fed
by `help_reader.c` (broker presence and MCP configuration are already
knowable from the process record and broker state).

## Proposal B: person help gets task pages

Inventory person intents (launch something, watch output, get back in,
add a provider key, choose a model, share a terminal, arrange panes, play a
recording, clean up) and give each a curated page in the task-page form:
when it is useful, the short sequence, the failure modes, the next step.
The overview keeps its shape and links to these pages. The command index
stays as the appendix it is.

## Proposal C: route by assigned task

- `help_reader.c` resolves the caller's current task from the task store
  through the existing process identity, the way it already resolves name
  and last message. No new environment variable is required for managed
  callers.
- An explicit override (`BACKMUX_HELP_TOPIC` or similar, name undecided)
  serves outside agents and deliberate redirection.
- Tasks and delegations may carry an optional help hint (a topic or task
  page) set by the creator, who knows the job. Default: derive a suggestion
  from the title through the existing search index.
- Bare `help` for a task-bound reader prepends the routed page to the
  identity block. The identity block is preserved in all cases.

## Verification plan

For each intent in the inventory: run the reader's actual command path
(person shell, worker agent, operator agent, task-bound agent), record the
landing page, and check that it answers the intent without further
guessing. Extend `tests/test_help.sh` to assert intent-to-page routes the
way it already asserts alias-to-page routes. Render at 80 columns and the
narrow widths the layout code supports.

## Open decisions (user)

1. Name and shape of the override channel (env var vs. task field vs. both).
2. Whether the agent briefing replaces `operator.txt`/`tasks/index.txt` or
   wraps them.
3. Scope of the first implementation slice: the collision fix, the agent
   briefing, or the person task pages.