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


def tracker(text):
    # Keep the upstream sections in order. Only the provider operations differ.
    text = section(text, "description:", "## Primary tool", """description: |
  Use Backmux Todo for issue, workpad, state and attachment operations.
---

# Backmux Todo

Use this skill during ACP sessions in the assigned project.""")
    text = section(text, "Use the `linear_graphql`", "## Discovering", """Use the `backmux_call` MCP tool or `backmux api <action> '<arguments>'`.

Tool input:

```json
{"target":"backmux","action":"todo.show","arguments":{"id":1}}
```

- Send one operation per tool call. Treat an error status as failure even if
  the tool call completed.
- Keep queries and mutations narrowly scoped. Replace the example IDs.""")
    text = section(text, "When you need an unfamiliar", "## Common workflows", """Inspect the selected action with `backmux_describe` or use
`backmux api help '{"query":"todo"}'`.""")
    text = section(text, "Use these progressively:", "### Query team", """For BM-686 use numeric id 686. Read `normalized`, `comments`, `attachments`,
`related`, and `blocked_by`. Page the history with `next` as `after`.

```sh
backmux api todo.show '{"id":686}'
backmux api todo.list '{"query":"search words","state":"all"}'
```

For follow-ups use `todo.create` with title, note (description and acceptance
criteria), state Backlog and related (the original id). Set `blockedBy` to
the prerequisite issue id when dependent.""")
    text = section(text, "Use this before changing", "### Edit an existing", """Read `states` from `backmux api todo.show '{"id":686}'` before moving the issue.""")
    text = section(text, "Use `commentUpdate`", "### Create a comment", """Reuse the unresolved workpad id. Send the complete new body.

```sh
backmux api todo.update '{"id":686,"action":"edit-comment","comment_id":42,"note":"## Codex Workpad\\nUpdated plan"}'
```

For the Rework reset, use `remove-comment` with the same id and comment_id.""")
    text = section(text, "### Create a comment", "### Move an issue", """### Create a comment

```sh
backmux api todo.update '{"id":686,"action":"comment","note":"## Codex Workpad\\nInitial plan"}'
```

Save the returned `comment_id`.""")
    text = section(text, "### Move an issue", "### Attach a GitHub", """### Move an issue to a different state

```sh
backmux api todo.update '{"id":686,"action":"state","state":"In Progress"}'
```""")
    text = section(text, "Use the GitHub-specific", "### Introspection", """```sh
backmux api todo.update '{"id":686,"action":"attach","url":"https://github.com/owner/repo/pull/123","note":"PR title"}'
```

Use the same operation for a plain URL.""")
    text = section(text, "Use these when the exact", "### Upload a video", """```sh
backmux api help '{"method":"todo.update"}'
backmux api help '{"method":"todo.create"}'
```""")
    text = section(text, "Do this in three steps:", "## Usage rules", """Do this in three steps:

1. Start a private upload with `todo.upload` using the ticket id, name,
   media_type and byte size. Keep the returned asset and assetUrl.
2. Send the file bytes to `todo.upload` using that asset, the next offset and
   base64 content. Check complete. The following command performs both steps:

   ```sh
   python3 .agents/skills/backmux-todo/media.py 686 clip.mp4
   ```

3. Include the returned assetUrl in the workpad body with `edit-comment`
   or `comment`. Use `todo.asset` with id and asset to read the clip.
   Pass next as offset until it is null.""")
    return section(text, "- Use `linear_graphql`", "", """- Use the narrowest issue lookup available.
- Fetch the exact state names before transitions.
- Prefer PR attachments over workpad links.
- Use the configured tools for authentication. Do not introduce raw-token helpers.""")


def adapt(key, text):
    if key == "linear":
        text = tracker(text)
    elif key == "commit":
        text = change(text, "Codex session", "ACP session")
    elif key == "pull":
        text = change(text, "Codex needs", "the ACP agent needs")
    elif key == "push":
        text = change(text, "make -C elixir all", "make lint && cargo test --locked -p backmux --lib && make test")
        text = change(text, "with `mix pr_body.check`", "with the bundled pr_body.py validator")
        text = change(text, '(cd elixir && mix pr_body.check --file "$tmp_pr_body")',
                      'python3 .agents/skills/backmux-push/pr_body.py --file "$tmp_pr_body"')
        text = change(text, "explicitly using `.github/pull_request_template.md`", "explicitly using `.github/pull_request_template.md` (or the bundled `.agents/skills/backmux-push/pull_request_template.md` if absent)")
    elif key == "land":
        text = change(text, ".codex/skills/land/", ".agents/skills/backmux-land/")
    elif key == "release":
        text = change(text, "Symphony", "Backmux")
        text = change(text, "Burrito", "Backmux")
        text = change(text, "make -C elixir all", "make lint && cargo test --locked -p backmux --lib && make test")
        text = change(text, "`burrito-release`", "`release.yml`")
        text = change(text, "bumping the committed version", "choosing the release version")
        text = change(text, 'Update `elixir/mix.exs` so `version: "X.Y.Z"` matches the intended tag.',
                      'Verify `GITHUB_REF_TYPE=tag GITHUB_REF_NAME=vX.Y.Z bash .github/scripts/resolve_version.sh --base` prints `X.Y.Z`.')
        text = change(text, "Verify its `mix.exs` version", "Verify its tag-based version with the same command")
    elif key == "debug":
        text = change(text, "Symphony and Codex", "Backmux and ACP")
        text = change(text, "Linear issue identity to a Codex", "Backmux issue identity to an ACP")
        text = section(text, "- Primary runtime log", "## Quick Triage", """- Use `backmux api todo.status` for live sessions and retries.
- Read `backmux api todo.runs` for the full journal. Page using next as after.

## Correlation Keys

- `issue_identifier`: human ticket key (example: BM-625)
- `issue_id`: numeric Backmux issue id
- `session_id`: ACP session id

Join these with run, steps and execution.process.""")
        text = section(text, "# 1) Narrow", "## Investigation Flow", """backmux api todo.status
backmux api todo.show '{"id":625}'
backmux api todo.runs '{"id":625}'
backmux api task.activity '{"task":"<task-id-from-todo.runs>"}'
backmux api history.list
```""")
        text = text.replace("Codex", "ACP").replace("app-server", "ACP broker")
        text = text.replace("In Symphony", "In Backmux").replace("`log/symphony.log`", "`todo.runs`")
        text = text.replace('rg -n "session_id=<thread>-<turn>" log/symphony.log*',
                            "backmux api todo.runs | rg '<session_id>'")
        text = text.replace("rotated logs (`log/symphony.log*`)", "earlier journal pages")
        text = text.replace("ACP session started", "todo.session").replace("ACP session completed", "todo.result")
        text = text.replace("ACP session ended with error", "todo.result status=failed")
        text = text.replace("ACP session failed", "todo.result before session_id")
        text = text.replace("Issue stalled ... restarting with backoff", "todo.result status=retry reason=ACP inactivity deadline exceeded")
        text = text.replace("Agent task exited ... reason=...", "todo.result status=interrupted reason=...")
        text = text.replace("elixir/docs/logging.md", "docs/todo.md").replace("<UUID>", "<number>")
    for other in ["commit", "push", "pull", "land"]:
        text = text.replace("`" + other + "`", "`backmux-" + other + "`")
    return text


roots = [".agents/skills", ".claude/skills"]
extra = inputs.get("extra")
if extra and extra not in roots:
    roots.append(extra)

skills = []
for key, original in inputs["skills"].items():
    name = "backmux-" + ("todo" if key == "linear" else key)
    text = adapt(key, original)
    branch = inputs.get("integration_branch")
    if branch and key in ("pull", "push", "land"):
        text = text.replace("origin/main", "origin/" + branch)
        if key == "push":
            text = change(text, "gh pr create --title", "gh pr create --base " + branch + " --title")
        if key == "land":
            text = change(text, "conflict-free with main.", "conflict-free with " + branch + ".")
            text = change(text, "conflicts against main.", "conflicts against " + branch + ".")
            text = change(text, "Locate the PR for the current branch.",
                          "Locate the PR for the current branch. Verify its base is `" + branch + "` before merging.")
    text = change(text, "name: " + key + "\n", "name: " + name + "\n")
    header, body = text.split("\n---\n", 1)
    guard = """
> Adapted by Backmux from OpenAI Symphony, Copyright 2025 OpenAI, Apache-2.0.
"""
    skills.append({"name": name, "source": key, "content": header + "\n---\n" + guard + body})

{"roots": roots, "skills": skills}
