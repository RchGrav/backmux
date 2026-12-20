# Project issues

Run `backmux issue` in the project or enter `/issue` in the Backmux interface.
Both list open issues. Use `backmux help issue` for the command reference.

An issue records the work, the reason for doing it and the evidence that it is complete.
Each change adds a history entry with a sequence number, time, participant, action,
state and proposal revision. If the participant has selected a project task,
the entry also records the task ID. No task selection is required.

## Record a finding

Search first. Add a comment to a matching issue, or create an issue for new work.
Record a problem even if you found it while working on something else.

```sh
backmux issue search "unsaved edits"
backmux issue create "Unsaved edits disappear on resize" --priority high \
    --note "Reproduced at 80 by 24 with two panes."
backmux issue comment 1 "Also reproduced with one pane."
backmux issue investigate 1 "Resize reconstructs the editor from the saved file."
backmux issue propose 1 "Keep the current buffer on resize. Test both pane layouts."
```

The example assumes the new issue is number 1. Use the number returned by
`create`. Priority is a single field with values `critical`, `high`, `normal`
(the default) and `low`.

## Review a proposal

A proposal awaits the user's decision. Every new proposal increments its
revision and requires fresh approval. A decision naming an older revision fails.

```sh
backmux issue list --state proposed
backmux issue show 1
backmux issue needs-info 1 1 "What happens when the buffer is read-only?"
backmux issue investigate 1 "Read-only buffers also reload when resized."
backmux issue propose 1 "Keep both kinds of buffer. Test contents and read-only state."
backmux issue approve 1 2
```

Use the same arguments after `/issue` to review from the interface.
The local CLI and interface accept user decisions. MCP callers, managed ACP
processes and recognized harnesses cannot record those decisions. These
checks rely on the caller identity available to Backmux. An unrecognized
shell under the same account can act as the user.

| User action | Effect |
| --- | --- |
| `needs-info 1 1 "Question"` | Require more investigation before the next proposal. |
| `revise 1 1 "Reason"` | Request a revised proposal. |
| `reject 1 1 "Reason"` | Reject that revision. Keep the issue open. |
| `defer 1 "Reason"` | Leave the work open for later investigation. |
| `wont-fix 1 "Reason"` | Close without claiming a fix. |
| `duplicate 1 2` | Close issue 1 as a duplicate of issue 2. |

A running [Backmux Todo](todo.md) supervisor can claim an approved issue
immediately. It also checks for approved work at startup. Run `backmux todo`
to see whether a supervisor is active. After it claims an issue, use
`backmux todo show <id>` to follow the ticket and `backmux todo runs <id>`
to see attempts.

## Verify the result manually

Use this path when the supervisor has not claimed the issue.

```sh
backmux issue start 1
backmux issue fail 1 "The single-pane case still loses text."
backmux issue verify 1 "Both layouts retained the draft and read-only state at 80 by 24."
backmux issue close 1 "Included in build 42. The resize test covers both layouts."
```

Start requires approval. A failed check leaves work in progress.
Record the checks that actually ran, the result and where to find the fix.
Close requires verification evidence and a resolution. Use
`backmux issue reopen 1 "Reason"` to return a closed issue to the recorded state.

Use `block 3 2` to make issue 3 depend on issue 2. Use `unblock 3 2` to remove
that requirement. Backmux rejects cycles. Open prerequisites prevent starting,
verifying or closing an issue. A duplicate points to its original issue for
these checks.

## Find work and history

```sh
backmux issue assign 3 reviewer
backmux issue list --assignee reviewer --priority high
backmux issue list --state all --query resize --limit 10
backmux issue show 1 --after 25
```

List and search use the last issue number for `--after`. Show uses the last
event number. Follow the next page value printed by the command. Search
includes titles and notes across all states. The default list includes
unresolved issues, including deferred work and rejected proposals.

The [project definition](scripting.md#what-shares-history) determines which
local history the tracker uses. Linked Git worktrees in one store share
a private database. In a directory outside Git, use `.backmux/project.toml`
to group its subdirectories. Copying a project ID to a separate checkout
does not copy or expose its issues.

## Work with agents

Backmux sends the project rule through ACP system prompts where supported.
For other adapters it includes the rule in the first prompt to the agent.
Reviewers search first and use `todo.create` for confirmed defects. They
include evidence and verification steps in `note`. Use `Backlog` to record
work for later. Use the proposal path for decisions that require user input.
See [the review handoff](todo-handoff.md).

Use `issue.create`, `issue.list`, `issue.show` and `issue.update` through
`backmux_call`. For example, to record an observation on issue 1, submit
the following arguments.

```json
{
  "target": "backmux",
  "action": "issue.update",
  "arguments": {"id": 1, "action": "comment", "note": "Reproduced in a second checkout."}
}
```

Use `backmux_describe` for the action's parameters. The response to
`issue.show` includes the latest findings, proposal and verification,
dependencies in both directions and a page of history. Use the returned
`next` value as `after` to continue.
