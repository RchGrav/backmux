# Backmux agent verification, December 19, 2026

The checks below used Linux development builds through `aa905c57` with
libth `c97184e4`. They cover the local console, linked terminals in a test
environment, and local agent sessions. The adapter checks used real adapter
executables with a loopback model endpoint and synthetic values. They do
not establish availability of an external service.

## Session identity and messages

| Operation | Evidence | Limit |
| --- | --- | --- |
| Connect Cline | The local connector gave Cline 3.0.77 session-specific MCP settings. The model request included Backmux tools and a call to `access.self` completed. See `f7089df0` and `465ea2f2`. | Session creation alone cannot establish that a tool is available. |
| Identify a sender | `tests/test_msg_sender.sh` exercises a shared process and nested shells. Two Codex ACP sessions each launched a separate app server. Each sent with its own session tool. The other session received a prompt bearing the correct name and ID. | Direct CLI access to a terminal socket returned a permission error under the tested workspace sandbox. The simulated shared process and the two real adapter processes exercise different cases. |
| Route a reply | `tests/test_link.sh` sends from a chat window nested in a managed terminal. The remote recipient received the person's inbox as its return address. Its reply appeared in the original chat. | A message sent directly to a terminal application can still submit text already in its input field. Compose in the chat window to keep drafts separate. |
| Inspect receipt | `tests/test_acp_msg.sh` checks queueing and history. The live adapter test also compared the received IDs with `message.received`. | Acknowledged means the adapter replied. Fetched means a process under the receiving agent requested the full body by ID. Neither event establishes comprehension. |

A standalone MCP server directs clients to the shell for messaging.
The session tool uses the broker identity. Incoming agent turns travel
through the adapter. See [messaging](../src/cli/help/guides/messaging.txt).

## Review work

- Open the Agents panel and select Changes. Drag the lower right corner to
  resize it. Press `v` to page through a long path. The provider appears
  alongside the participant. Registry IDs still identify adapters at launch.
- The shared reader reconstructs successful replacement operations when
  enough evidence exists. A recorded session produced 12 modified files
  with line counts matching Git, one new 119-line draft and one rename.
  The window displayed both paths. A move without a patch has no line count.
  `tests/test_changes_panel.sh` exercises resizing, paging and move metadata.
- The panel can use a matching local file to reconstruct earlier contents.
  `agent.changes` reads recorded evidence and marks results limited to the
  latest edit with `latest_only`. An arbitrary shell command can write files
  without reporting their contents. See [reported moves](mcp.md#review-reported-file-moves).
- Live and detailed transcripts summarize recognized Backmux activity.
  `tests/test_interface_render.sh` checks the output at 80×24 and 120×40.
  Permission requests still expose the decision. A masked broker record
  remains available for investigation.
- [Project issues](issues.md) preserve discoveries, dependencies, one priority,
  investigations, proposals, revision decisions, verification and closure.
  `tests/project_worktrees.py` checks shared worktrees and rejection of an
  agent's attempt to approve a proposal. The tracker controls its own state.
  It cannot prevent independent tools from editing a file.

## Terminal interaction

The installed `backmux screenshot` command and MCP tools replaced the earlier
capture command. A recognized local agent running the CLI receives screen
text and a private PNG path by default. MCP can supply the image directly.
Use `--text` for the unannotated grid. Images use rulers, a translucent red
cursor ring and a translucent cyan marker for the last known pointer position.

`tests/mcp_feedback.py` checks intermediate positions during movement, clicks,
divider dragging and the temporary red border on an observed pane. Direct
pane tests covered Unix socket and FIFO consoles.

The earlier drag handoff applied only to primary terminal history. When
a selection crossed into alternate-screen history, the clipboard contained
eight rows from the original screen instead of the selected 29. A terminal
focus report could also close scrollback. Commits `6ee13d76` and `811be549`
address those paths. `tests/test_scroll_selection.sh` checks the clipboard
with effects on and off. It holds the selection through three application
redraws 250 ms apart. The check does not establish a periodic reset on other
terminal emulators.

The recording test sometimes paused one frame after the matching glyph.
The interval between the screen match and pause leaves time for another frame.
The test used 16 right-arrow presses. The current scale
produces 0.438× at that setting. The revised fixture uses nine presses for
0.0256× and verifies consecutive steps before checking the paused glyph.
The playback speed controls are unchanged.

## Commands and account access

| Task | Check |
| --- | --- |
| Call the local API | `backmux api help '{"method":"history.search"}'` describes project search. In the agent interface use `/api`. Commit `2bddac97` updates the command names and consumers. |
| Find help | `backmux help keys` opens keyboard help. `backmux help vault` explains credential storage. `backmux help aliases` lists Docker-style commands on one page. Checked 87 terminal pages and compared 49 MCP command references with CLI output. |
| Use credentials | Vault management supports create, update, list and delete. Arbitrary environment mappings require a verified running Backmux agent. Provider sign-in has a separate path. The 18 write-time masking checks used synthetic values. A program receiving a credential can access its own environment. |
| Start at home | Two Codex adapter sessions launched with a disposable home as their working directory. Their subprocesses ran `uv` from that account's local bin directory. Separate Backmux processes saved and read the slide setting. |

## Recheck a development build

Run `make test` for the repository suite. To repeat the installed selection
and panel checks from the repository root, use a fresh shell.

```sh
export BACKMUX_TEST_BIN="$(command -v backmux)"
bash tests/test_scroll_selection.sh off
bash tests/test_scroll_selection.sh on
bash tests/test_changes_panel.sh
bash tests/test_interface_render.sh
bash tests/test_acp_msg.sh
```

Replacing the executable does not replace loaded code in an existing
console, broker or MCP service. Start a fresh console and restart affected
agents and tool servers before testing the upgrade.
