# Embedded Monty script. Inputs are the unmodified OpenAI Symphony files.
# Return a deployment plan. The host restricts writes to the ACP checkout.
def change(text, old, new):
    if old not in text:
        raise ValueError("Review Symphony skill mapping at " + old)
    return text.replace(old, new)


def section(text, start, end, replacement):
    left, rest = text.split(start)
    right = ""
    if end:
        unused, tail = rest.split(end)
        right = end + tail
    return left + replacement + "\n\n" + right


def adapt(key, text):
    if key == "commit":
        text = change(text, "Codex session", "Backmux ACP session")
        text = change(text, "git add -A", "git add -- <intended-paths>")
        text = section(text, "9. Append a", "10. Wrap", "9. Use the project's actual attribution policy.")
        text = change(text, "Co-authored-by: Codex <codex@openai.com>", "")
    elif key == "pull":
        text = change(text, "Codex needs", "the ACP agent needs")
    elif key == "push":
        text = change(text, "make -C elixir all", "make test")
        text = change(text, "with `mix pr_body.check`", "against the project's PR template")
        text = change(text, '(cd elixir && mix pr_body.check --file "$tmp_pr_body")', 'cat "$tmp_pr_body"')
    elif key == "land":
        text = change(text, ".codex/skills/land/", ".agents/skills/backmux-land/")
        text = change(text, "with main", "with the PR base")
        text = change(text, "against main", "against the PR base")
        text = section(text, "- Do not yield", "## Preconditions", "- Stop on a blocker, cancellation or missing authorization.")
    elif key == "release":
        text = change(text, "Symphony", "Backmux")
        text = change(text, "Burrito", "project")
        text = section(text, "2. Pick", "   ```sh", """2. Confirm the requested version and release branch with the user.
3. Follow the project's versioning rules and check the diff.
4. Run the project's release checks before publishing anything.
5. Verify the approved merged commit and tag it only with permission.""")
        text = change(text, "`burrito-release`", "the project's release workflow")
    elif key == "debug":
        text = change(text, "Symphony and Codex", "Backmux and ACP")
        text = change(text, "Linear issue identity to a Codex", "Backmux issue identity to an ACP")
        text = section(text, "## Log Sources", "## Quick Triage", """## Log Sources

Use `backmux todo runs <id>` for attempts and `backmux todo show <id>` for decisions.

## Correlation Keys

Join the project issue id, revision, run, execution.process and session.""")
        text = section(text, "## Commands", "", """## Commands

```sh
backmux api todo.status
backmux api todo.runs '{"id":1}'
backmux api todo.show '{"id":1}'
backmux api history.list
```

## Investigation Flow

Replace 1 with the issue number. Compare started_ms, finished_ms, due_ms and output.
Distinguish adapter startup, turn deadlines and retries. Record evidence before retrying.

## Reading ACP Session Logs

Use the execution and session references in the run record. Report missing evidence.

## Notes

Preserve the worktree and report blockers to the user.""")
        text = text.replace("issue_identifier", "id").replace("session_id", "session").replace("app-server", "ACP broker")
    elif key == "linear":
        text = section(text, "description:", "## Primary tool", """description: Read Backmux issues, decisions, dependencies and evidence from an ACP session.
---

# Backmux Todo

Use the project issue number in the assigned worktree.""")
        text = section(text, "Use the `linear_graphql`", "## Discovering", """Use `backmux todo` for human output or `backmux api` for JSON.
With MCP use `backmux_call` with the same action and arguments.""")
        text = section(text, "## Discovering", "", """## Discovering unfamiliar operations

Use `backmux api help '{"query":"todo"}'` or MCP `backmux_describe`.

## Common workflows

### Query an issue by id

```sh
backmux api todo.show '{"id":1}'
backmux api todo.runs '{"id":1}'
```

### Query workflow states

`backmux api todo.status` shows dependencies and the next action.

### Create a comment

When authorized, use `backmux todo comment 1 "Evidence and local references"`.
The equivalent JSON method is todo.update with id, action comment and note.

## Usage rules

Replace 1 with the actual issue id. Preserve earlier reports. Leave decisions to the user.""")
    for other in ["commit", "push", "pull", "land"]:
        text = text.replace("`" + other + "` skill", "`backmux-" + other + "` skill")
    return text


roots = [".agents/skills", ".claude/skills"]
extra = inputs.get("extra")
if extra and extra not in roots:
    roots.append(extra)

skills = []
for key, original in inputs["skills"].items():
    name = "backmux-" + ("todo" if key == "linear" else key)
    text = adapt(key, original)
    text = change(text, "name: " + key + "\n", "name: " + name + "\n")
    header, body = text.split("\n---\n", 1)
    guard = """
> Adapted by Backmux from OpenAI Symphony, Copyright 2025 OpenAI, Apache-2.0.
> Stay within the approved task and role. A skill grants no permission.
> Leave generated skill files unstaged. Confirm the target branch before using
> examples. Never publish, merge, tag or release from a supervised Todo run.
"""
    skills.append({"name": name, "source": key, "content": header + "\n---\n" + guard + body})

{"roots": roots, "skills": skills}
