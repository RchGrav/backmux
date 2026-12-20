# Build Backmux Todo for the web and the native mux

Design, implement and test two first-class views of the same project in Backmux. Build a responsive web
application and a movable, resizable floating **Todo** window in the existing Backmux terminal
multiplexer. Deliver working interfaces. A user should be able to review work in one, switch to the
other, and see the result immediately.

## Purpose

I use Backmux to supervise local and remote agents. I want to leave work running, come back tomorrow and
understand exactly what happened. I should be able to answer five questions without reading a log or
remembering a command.

1. What needs my decision?
2. Who is working on what, on which machine, and what did they just do?
3. What changed while I was away? What actually passed, failed or merged?
4. What is blocked, disconnected, retrying or consuming resources without apparent progress?
5. How do I inspect the evidence, talk to the agent and make the next decision without losing my place?

Call the product **Backmux Todo**. Use **Todo** in the mux bar. Keep the existing upstream attribution
and license notices in their proper places. Use Backmux names in controls, prompts, help and examples.

## Scope and source of truth

The server has a separate specification. Implement the web client and native mux window only. Leave the
server, protocols, enrollment, authentication, permissions, scheduling, tracker semantics, worker
instructions and model selection unchanged. Do not add a server, proxy, database, background supervisor
or independent approval system. Opening a view must never start work, claim control of an agent or send a
message.

Read the owner's current server and web contracts first. Inspect the current checkout, applicable project
instructions, TASTE.md, docs/todo.md, docs/todo-handoff.md, docs/issues.md, WORKFLOW.md,
docs/web-interface-spec.md, docs/agents-panel-spec.md, docs/backmux.md, docs/search/README.md and
crates/backmux/src/api/actions.json. Distinguish proposed features from implemented ones. Inspect the
actual Agents panel, Record Manager, chat, compositor, recording player, event handling and tests before
choosing components or shortcuts.

Use the supported browser transport from the supplied server contract and existing native Backmux
interfaces locally. A local action name does not imply a browser endpoint or remote permission. Never
read or edit SQLite directly, parse human CLI output, acquire external locks around operations, or pass
browser input to a shell. If a binding is missing, document the exact gap. Build the remaining interface
against a narrow adapter and realistic, visibly labeled test fixtures. Keep demo data out of live views.
Do not invent endpoints or silently change the backend to finish the UI.

## Design the first screen around decisions

Build a compact working application. Start in **Today**, with the most useful real item already open. If
there are decisions, select the first one. Otherwise show active work, then recent outcomes. Restore an
explicit deep link or a user's existing selection ahead of this default.

At desktop width, use a slim project and connection bar, a narrow navigation rail, a resizable work list
and a large reading area. Put secondary evidence beside or below the selected work. Keep the selected
title, status and primary action visible. Make the content readable without opening stacked dialogs. Let
users expand a diff, transcript or recording to fill the work area and return to the same selection.

Illustrative layout with fictional data

    Backmux Todo    backmux / dev       Supervisor running · 2 active       Search…   + Issue
    ───────────────────────────────────────────────────────────────────────────────────────
    Today          Needs you  3             BM-42  Resize drops unsaved edits
    Review  3      › BM-42  Review fix      Human Review     cedar · Codex · build-02
    Live    2        BM-18  Proposal        Overview   Changes   Checks   Activity   Replay
    Issues           BM-36  Review fix
    History                                 Reproduced at 80×24. Buffer now survives resize.
                   Working  2               3 files changed     8 checks passed     PR #104
                     BM-51  Running tests
                     BM-47  Reconnecting    [Open diff]    [Watch reproduction 00:41]
                                            ─────────────────────────────────────────────
                   Since last visit         Latest evidence and workpad
                     4 done · 1 failed      …
                                            [Request changes]       [Approve merge]

Use a graphite background, quiet raised surfaces, crisp hairline separators, off-white text and a
restrained cyan selection accent. Use amber for attention, red for failures and green for verified
success. Pair color with a short label and shape. Honor the user's terminal palette and existing web
theme where available. Use readable sans-serif for browser prose and aligned monospace for identifiers,
commands, diffs, counts and time. Use whitespace and typographic hierarchy before adding boxes. Avoid
gradients, giant metric tiles, decorative charts, animated backgrounds and endless rounded cards. Make
the selected row obvious at a glance. Reserve motion for meaningful state changes. Respect reduced
motion.

Use consistent names, ordering, actions, count definitions and state semantics on both surfaces. Adapt
geometry to the medium. Support mouse, keyboard and touch where applicable. At narrow widths, switch to
list → detail → evidence with a reliable Back action. Keep the decision controls reachable on a phone.
Never require hover, color perception or a memorized shortcut.

## Today and the morning handoff

- Give the operator a concise **Since you left** view. Show work completed, submitted for review, failed,
  reopened, retried and still running. Link each claim to evidence. Include a chronological view and
  project-local time with a timezone indicator.
- Establish a visible baseline such as last visit, a chosen time or a saved reading position. Explain
  whether this position is local to the client. Opening a window should not erase unseen work. Provide
  **Mark seen** and an explicit time range.
- Count unique issues separately from attempts. Group repeat failures under the affected issue.
  Distinguish checks passing, an agent saying it finished, entering review, and a confirmed merge. Show
  unknowns and gaps honestly.
- Keep new arrivals visible without moving the row under the pointer or changing a decision in progress.
  When the user is reading, show a small **N new updates** control.

## Review in one place

Give the operator one review inbox with clearly different decision types. Show actionable counts and
filters. Keep a keyboard-friendly list on the left and the complete selected item on the right. The
operator should never type an issue number, revision, state name or API command to review work.

**Review proposal** applies to an existing manual proposal. Present the original problem, reproduction,
investigation, proposed solution, effects, validation plan, author, revision and changes since the
previous revision. Preserve the full original text. Clearly label missing evidence. Offer **Approve
work**, **Request changes**, **Ask for details**, **Defer** and **Reject** where supported. Open an
inline reason editor for actions that need it. Approval may make work immediately eligible. State that
consequence beside the action.

**Review fix** applies to a ticket in Human Review. Lead with the reported problem, what changed and
verification evidence. Provide the PR, integration branch, revision or commit, per-file diff, checks,
command output, workpad, discussion and linked recordings when available. Separate an agent-reported
patch from a verified repository diff. Show what changed since my prior review if the data permits.
**Request changes** records feedback and requests Rework. **Approve merge** requests Merging. Explain
that a worker handles landing. Show the actual result only when observed. Never equate the state alone
with a verified human decision or a merged PR.

**Agent requests** appear separately if the contract supplies them. Keep tool permission requests
distinct from proposal approval and merge review. Show the requesting identity, operation, affected
resource and exact scope.

- Bind each action to the selected project, item and revision or available version. Revalidate stale
  selections and handle conflicts. Never silently approve a newer proposal. If another reviewer acts,
  preserve drafts and explain what changed.
- Show pending, acknowledged, rejected and outcome-unknown states. Prevent double submission. If feedback
  succeeds and the state change fails, preserve the feedback and offer only the remaining action. Never
  replay an uncertain write automatically.
- After a confirmed decision, select the next item when auto-advance is enabled. Keep focus on the item
  header. Held keys must never approve the next item. Provide visible keyboard hints, a way to skip
  without deciding and an easy route to the previous decision.
- Mirror actual permissions. An operator may be able to review locally while a web viewer can only read.
  Explain unavailable actions in plain language. Never present a workflow convention as an enforced
  authorization guarantee.

## Live work

Build a **Live** view with one row per active attempt and an expandable view of each worker. Show the
issue, agent name, harness or model if reported, host, current activity, elapsed time, last event,
attempt and connection status. Show the actual number of active workers and available capacity when
known. Allow pinning a few runs side by side on wider displays.

For the selected run, synchronize these views around one time position.

- **Activity** — Show timestamped state transitions, agent messages, tool calls, command starts and
  exits, file edits, checks, feedback, retries and failures. Collapse repetitive output with a count and
  allow expansion. Keep the final response separate from progress messages.
- **Changes** — Show reported edits as they arrive. Group by file and originating agent. Offer original,
  diff and result when available. Preserve scroll and expansion as new edits arrive. Mark unavailable
  patch data explicitly.
- **Terminal and replay** — Use the existing Backmux player or rendering component and libth
  capabilities. Display the live screen where authorized. Let the operator scrub backwards while work
  continues. Show **Viewing history** and **Jump to live**. Selecting a recorded occurrence should open
  the exact retained screen. When only an approximate time correlation exists, label it. Keep raw logs
  distinct from playable recordings.
- **Search** — Preserve Backmux's progressive, position-centered search. Refine as the user types.
  Backspace should broaden the query using the existing search session. Show earlier and later results as
  they arrive without shifting the selection. Offer region search, **Hide similar lines**, undo and
  clear. Keep search text separate from terminal input. Use the backend's matching and exclusion logic.
- **Conversation** — Open the correct agent and session without interrupting it. Keep target, machine and
  controller visible. Use existing messaging and steering capabilities only where supported. Distinguish
  a draft, queued delivery, accepted message and reply. Keep taking control, sending input, cancelling a
  turn, stopping the supervisor and ending a process distinct.
- **Usage** — Show reported input, output, total tokens, context occupancy, rate limits and retry times
  as available. Separate per-run, per-session and aggregate values. Missing usage means unknown. Do not
  infer cost from missing data. Surface repeated failures, repeated attempts and prolonged quiet with the
  supporting times and counts. Never manufacture a progress percentage or automatically stop a run.

Following the live stream is optional. Scrolling back or selecting a historical event pauses the viewport
while ingestion continues. New output must never steal focus. Correlate events using the actual project,
ticket, task, attempt, execution, broker, session and recording references. A reused process name is
insufficient.
## Native mux window

Make Todo a real floating window inside the existing Backmux compositor. Use the native Rust UI and
existing compositor integration. Inspect the current Agents panel in `crates/backmux/src/agents_panel/`
and the chat window's move, resize and focus behavior. Reuse the existing drawing, clipping, input
routing, event wakeups, themes and window controls. A separate terminal program, split pane, browser
wrapper or full-screen takeover does not satisfy this requirement.

- Provide a discoverable **Todo** bar entry with a count of items awaiting attention. Keep it accessible
  even when no agent is running. Pick an unused configurable prefix binding after checking existing
  shortcuts. Include it in keyboard help. Preserve the bar's existing priority rules on narrow screens.
- Drag the title bar to move. Drag the native resize handle to resize. Offer a keyboard equivalent and an
  expand/restore action. Show focus, close control, project and connection state. Remember geometry per
  compositor session and clamp it when the terminal shrinks. Keep the title bar reachable.
- Keep the window visible when the operator clicks a pane to work. Return input focus when the operator
  clicks inside Todo. Respect the existing stacking rules for Chat, Agents and Record Manager. Restore
  Todo's selection, scroll and unsent draft after a round trip to another panel. Closing Todo leaves the
  supervisor, agent sessions, playback sources and pane layout intact.
- At wide sizes, place the queue beside the selected ticket. At smaller sizes, use one view at a time
  with a breadcrumb and Back. At the smallest supported size, keep the title, primary state, decision and
  keyboard help reachable. Offer a compact pinned view of a running job while the user works in another
  pane. Never resize an underlying process terminal just because the floating window changed size.
- Support arrows, Page Up/Down, Enter, Tab, Shift-Tab, Escape, wheel, pointer selection and search. Reuse
  existing conventions. Route keys only to the focused control. Pasting feedback must never trigger an
  action or reach a shell. Keep Unicode widths, wrapped text, cursor visibility and mouse hit targets
  correct through resizes.

Example at a compact size

    ┌─ Todo · backmux ────────────── 2 working · 3 reviews ─ × ┐
    │ Today    Review 3    Live 2    Issues    History         │
    ├────────────────────┬─────────────────────────────────────┤
    │ › BM-42  Review    │ Resize drops unsaved edits          │
    │   BM-18  Proposal  │ Human Review · cedar · build-02     │
    │   BM-36  Review    │ 3 files · 8 checks passed · PR #104 │
    │                    │ Changes   Checks   Replay   Activity│
    │                    │                                     │
    │                    │ [Request changes]   [Approve merge] │
    ├────────────────────┴─────────────────────────────────────┤
    │ ↑↓ Select    Tab Focus    / Find    Esc Back    ? Help ◢ │
    └──────────────────────────────────────────────────────────┘

## Issues, history and operations

- Make the searchable issue list the primary tracker. Support filters by state, priority, labels,
  assignee, dependency and time where the data allows. Preserve filters and scroll across navigation.
  Indicate when results cover a partial page. Offer saved views and a compact dependency view with direct
  links to blockers and affected work.
- Make reporting a confirmed defect quick. Use a title and evidence, with optional priority, labels,
  related issue and prerequisite. Search for duplicates as the user types. Offer **Add evidence** on an
  existing match. Make **Queue for work** and **Save to backlog** explicit. Explain that a running
  supervisor can claim queued work immediately. Keep manual proposals available for decisions. Never
  require one for every defect.
- Preserve distinct concepts. Display ticket state, eligibility, execution state, connection health and
  review status separately. Show why eligible work has not started when known. Show a running agent that
  lost contact as disconnected with its last known activity. Silence does not establish failure.
  Reconnecting to an existing run must never start a second worker.
- Provide a chronological history of the report, state changes, revisions, workpad edits, comments,
  linked tasks, attempts, checks, recordings, PRs and outcomes. Show known actors and timestamps. Keep
  historical attempts accessible after rework. Link directly to a ticket, run, event or recording
  position using safe stable identifiers.
- Show supervisor health, workflow errors, configured worker limits, retry deadlines and selected
  integration branch. Where the contract permits, preview the actual worker prompt and deployed skills.
  Label sensitive evidence and respect existing masking. Before starting a supervisor, show the eligible
  queue and scope. Explain that concurrency limits do not cap total attempts or cost. Before stopping,
  state the impact on active jobs. Keep controls unavailable where the caller lacks authority.

## Data and live updates

Verify these existing action families against the current schemas. Use them as a map of available
behavior, subject to the server's actual browser exposure.

| Surface | Existing Backmux actions |
| --- | --- |
| Project and queue | `todo.status`, `todo.list`, `todo.show`, `todo.create`, `todo.update` |
| Decisions and history | `issue.list`, `issue.show`, `issue.create`, `issue.update` |
| Execution and evidence | `todo.runs`, `todo.preview`, `todo.skills`, `todo.asset`, `task.activity` |
| Agents | `agent.list`, `agent.status`, `agent.events`, `agent.changes`, `agent.history` |
| Conversations and search | `history.list`, `history.search`, `history.read`, `history.context` |
| Playback | `recording.search.open`, `recording.search.edit`, `recording.search.read`, `recording.search.close`, `recording.reconstruct`, `recording.screenshot` |
| Operator controls | `todo.run`, `todo.stop`, authorized agent actions and the supplied messaging contract |

Use `blockedBy` for the prerequisite on creation and read `blocked_by` in ticket results where the schema
specifies it. Retain exact action names and proposal revisions internally. Never expose this plumbing as
required user input.

1. Use an initial snapshot and event-driven updates. Follow the server contract for ordering,
   subscriptions, replay and reconnect. Use the native event machinery in the mux. Do not poll,
   periodically reload the page or spawn a command per row. Timers may update visible elapsed time
   without making network requests.
2. Close the gap between snapshot and subscription. Deduplicate by stable source identity and sequence.
   Keep each cursor in its own scope. Use task sequence numbers, session references and recording
   occurrences correctly. Normalize time units for display. Do not join unrelated streams by timestamp
   alone.
3. Use paginated history for completeness. The recent events in `todo.status` are a bounded summary. If
   coverage is incomplete, show the gap. On reconnect, reconcile current state and resume the same run.
   Ignore late events from a previous selection or project.
4. Show **Live**, **Reconnecting**, **Last known** or **Offline** truthfully. Separate the browser's
   connection to Backmux from the remote worker's connection. If the contract lacks an event source,
   provide an explicit refresh and document the missing capability. Never fabricate liveness.
5. Keep the interface responsive during large diffs and fast output. Render only visible rows, coalesce
   redraws, bound retained UI buffers and release unused subscriptions and search handles. Keep
   authoritative history accessible. Prevent a busy worker from starving input or other workers.
6. Treat terminal output, agent text, Markdown, diffs and links as untrusted display content. Honor
   existing access boundaries and redaction. Never place secrets in URLs, logs or persistent browser
   storage. Keep temporary terminal sharing separate from operator access. A viewer must see only what
   the current grant permits.

## Acceptance and handoff

Implement one complete workflow on both surfaces first. Open a real ticket, inspect its evidence, make
one permitted decision and observe the same result in both views. Then complete the remaining workflows.
Preserve the existing frontend stack and shared components where possible. Share action semantics,
fixtures and behavioral tests across renderers. Avoid duplicating tracker policy in either UI.

Use a disposable project and scripted Agent Client Protocol (ACP) participants for repeatable testing.
Keep real user issues, paid agents and external PRs untouched during demonstrations. Exercise the running
interfaces in addition to unit tests.

| Scenario | Evidence required |
| --- | --- |
| Return after a night of work | Show completed, failed, retrying and review items. Open supporting evidence in one selection. Verify the unread baseline survives navigation. |
| Review a proposal | Read the latest revision and approve it without typing identifiers. Change the revision from the other surface before approval. Verify the stale action cannot approve the replacement. |
| Follow a fix | File a confirmed finding, see one worker begin, follow its real output, inspect a failing check and subsequent pass, request rework, review the new attempt and observe landing in a disposable repository. |
| Switch surfaces | Select an issue on the web. Update it from the mux. Confirm one update arrives without refresh. Reverse the direction. Verify a draft survives a concurrent change. |
| Watch a remote run | Disconnect and reconnect during work. Show last known state, preserve identity and confirm one dispatch. Close a viewer and verify the worker continues. |
| Investigate a recording | Scrub back during live output, search, hide similar lines, undo, open a precise occurrence and jump back to live without losing the selection. |
| Operate the mux | Move, resize, expand, restore and close Todo. Type in an exposed pane while Todo remains visible. Verify focus, paste routing, clipping and geometry after shrinking and enlarging the terminal. |
| Stress and accessibility | Test a large queue, rapid output, a long diff, high latency, duplicate events, a missing event range, rejected actions, no permissions, no agents, empty history and an unavailable recording. |

Verify wide and narrow browsers, a phone viewport, keyboard-only use, screen reader labels, focus order,
contrast and reduced motion. Exercise the native compositor at 80×24, 120×40 and a larger size. Use
Backmux's own screenshot, recording, input and wait tools to inspect the real window. Check
`tests/test_agents_panel.sh` for a local testing pattern.

Deliver the working clients, focused regression tests and concise usage documentation. Include
screenshots of both surfaces showing the same sample issue, plus a short recording of a live update,
review and reconnect. Report which paths ran against real services, which used fixtures and which require
missing server capabilities. Do not claim a simulated path passed live integration. Finish when the
agreed acceptance scenarios have evidence or a clearly identified dependency. Do not begin a general
repository review.
