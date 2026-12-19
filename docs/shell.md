# Shell and chat

[Docs index](index.md) | [Interactive controls](backmux.md) | [Console](console.md) | [Screens](screen.md)

`backmux shell` runs a shell as an attached terminal process. Chat and pane
controls are available when attached to terminal processes, including shells,
editors, and agent harnesses. The chat window belongs to the person's inbox
identity; messages addressed to the shell process itself are typed into the
shell behind their sender header, as for any other process.

```sh
backmux shell                       # $SHELL, login shell, or /bin/sh
backmux shell --name work zsh -l    # Backmux options precede the shell name
```

`backmux` alone, typed on a terminal, shows panes there. By default (when
`start` is unset or `shell`), it opens your shell prompt. On first start
(while `wizard` and `default-agent` are unset and `agent-features` is not
`off`), the floating chat window stays hidden and the active pane's name bar
shows `Ctrl-Space /: agents and setup` (using the configured prefix key).
Pressing `Ctrl-Space /` opens `backmux interface`, where first-run setup
chooses the default agent and asks whether bare `backmux` should open the
interface (`start interface`) or keep opening the shell (`start shell`).
Where there is no terminal it prints help, so a script or an agent that runs
the bare command still gets help. Inside a backmux process it prints help
too, because a terminal opened in a pane of another would nest.

The shell opens on the alternate screen. Leaving restores the previous
screen. Backmux prints shortcuts above the first interactive shell prompt.
The heading uses color when the terminal has at least 46 columns and 16
rows and `NO_COLOR` is unset. Smaller terminals show a shorter guide.
The guide is terminal output and can appear in logs and recordings.
Press `Ctrl-Space c` to open chat or `Ctrl-Space /` to open the agent interface.

To attach an agent, press `Ctrl-Space r` and select its running ACP broker.
Press Enter to open the interface. For a linked machine, select
`name@machine`. The interface runs on the broker's machine.
Enter `/exit` to close the interface. A separately started broker keeps running.

The default shell selection checks for an executable absolute path in
`$SHELL`, then the account's login shell, then `/bin/sh`. An explicit shell
name is resolved like any other program. Words after that name are shell
arguments.

The shell command accepts `--name`, `--size`, `-e`, `--env-file`, `--rm`,
`--detach-keys`, and `--quiet`. It rejects `-d`, `-w`, `--tail`, and
`--restart`. `--chat-key` is unsupported; the chat command is prefix c.
The shell command requires a terminal on both stdin and stdout. For a
shell controlled from a script, use `backmux detach -- sh` instead.

## Start a conversation

Start a detached agent harness from another command prompt:

```sh
backmux detach --name helper -- claude
```

This example requires an installed, configured `claude` executable. Inspect
its screen for setup prompts before sending a task.

Chat lists terminal agents and running ACP brokers. Select the broker by
its process name to send a prompt to the agent. The agent can reply with
`backmux_msg` using the target `:user` or run `backmux msg :user "…"`.
The target resolves to the user's active chat inbox.

Backmux recognizes a terminal agent when the program it was started as, or the program in its terminal's
foreground now (a harness started from a shell), is one: `claude`, `codex`,
`agy`, `antigravity`, `pi`, `hermes`, `crush`, `opencode`, `gemini`,
`aider`, `goose`, `copilot`, or a name in the config's `agents`. A program
is known by its file name without an extension; a script run by an
interpreter (node, python, bun, npx, uv) by its script's name or a directory
of its path (`node_modules/@github/copilot/index.js` is `copilot`); a known
name also matches at the start of a longer one before `-` or `_`
(`codex-x86_64-linux`, `gemini-cli`). Launch anything else with `--agent`
and its program's name joins the list for good:

```sh
backmux --agent -dt --name helper -- my-harness   # my-harness is an agent from now on
backmux config get agents
```

A conversation with something else that has unread messages is listed too,
so a message is never hidden. Senders outside any process (an agent's
inbox) are listed as agents.

Press **Ctrl-Space c** to open chat. If a conversation opens, press Tab.
Type `helper` and press Enter. Type a message and press Enter. The receiver sees a header with
your chat inbox name and the reply command:

```text
[msg from CHAT_NAME to helper; reply: backmux msg --as helper CHAT_NAME "..."] Review the build output.
```

The recipient replies to `CHAT_NAME`, not the shell's process name. Its
reply appears in the chat conversation. `backmux msg work TEXT`, by
contrast, addresses the managed shell process named `work` and delivers
input to that process.

`backmux config set chat-name NAME`, or a right-click on your chat name on
the bar, renames your chat name at once in every open terminal. Messages
sent to the old name still arrive until the terminal ends, so an agent that
was given the old name can still reply. The current chat name is displayed
in the window.

## Chat controls

| Task | Control |
| --- | --- |
| Open chat or give it keyboard focus | Ctrl-Space c |
| Hide chat | Esc in the recipient list, Ctrl-Space c while focused, or the close control |
| Open the recipient list | Tab or Esc in a conversation |
| Return to the previous conversation | Tab then Enter, when the previous conversation is available |
| Move between search and the list | Tab in the list or search |
| Filter recipients | Type a name or ID prefix |
| Choose the highlighted recipient | Enter with no checkmarks |
| Toggle a recipient | Space or click the checkbox |
| Toggle a copy for context | Right arrow |
| Name a channel | # then the name, followed by Enter |
| Remove a channel or group | Highlight its row, press Delete, then press Enter |
| Confirm the checked names | Enter |
| Send the draft | Enter |
| Insert a newline | Alt-Enter or Ctrl-J |
| Ask for help with the app on screen (Assist) | Ctrl-S, or the Assist checkbox |
| Scroll the conversation | Up/Down, PageUp/PageDown, or the mouse wheel |
| Move the window | Drag the title bar |
| Resize the window | Drag the lower-right corner |
| Return focus to a pane | Click outside the chat window in that pane |
| Move the window off a pane | Click in a pane that the window covers |
| Bring the window back | Click the window |

Chat keeps each conversation’s draft and scroll position while you switch.
Opening the pane list or the Record Manager hides chat.

## Send the same message to several agents

1. Open the recipient list.
2. Type a name to filter the list.
3. Press Space to mark the agent with `[x]`. The filter clears.
4. Repeat for the other recipients.
5. Press Enter to review the recipients in the conversation.
6. Type the message.
7. Press Enter to send it once to each recipient.

Right arrow marks a recipient with `[c]` for a copy. Everyone sees the
To and Cc names. A copy asks the recipient to take no action and send no
reply. **Copies can still start agent turns.** Assist applies only to To
recipients. Each delivery has its own status.

### Project channels

After marking the recipients, press # and type a channel name. Press Enter
to accept the name, then Enter to open the channel. Esc cancels name editing.
The picker lists groups and channels with `[+]`. Press Enter on a group
to reopen it. Press Space on a group to load its members for editing.
Press Space or Right on a member to change who should act.

To remove a channel or group, highlight its `[+]` row and press Delete.
Press Enter to confirm or Esc to cancel. Removal discards the conversation
history and draft in this terminal. Recipients keep their messages.
If a send is in progress, wait for delivery to finish.

Channels and groups belong to the current terminal. A channel keeps its
conversation when you change its recipients. Each message shows who it
addresses. Agents can reply in the channel by naming it and explicitly
addressing the people who should see the reply. For example, to answer
the user and copy Sam, run `backmux msg --to :user --cc sam --channel ui "Done"`.
A matching channel displays incoming messages from its members inline.
Ordinary replies stay in the sender’s direct conversation. Backmux does
not forward those replies to the other members.

Assist asks the agent for help with the app on screen - the pane last in
focus that is not an agent. Ticked (for one send), the message is your text,
then:

```text
The user is seeking assistance with the application running in Backmux
session "APP".

Immediately run `backmux help tui` to familiarize yourself with the
terminal inspection and control interface.

Capture and examine a screenshot of the application using:

    backmux screenshot APP --image /tmp/backmux-APP.png --cursor-ring

Use the Backmux interface to inspect and interact with the application
as needed to assist the user.

Reply to the user using:

    backmux msg CHAT_NAME "Your response"
```

With the box ticked and nothing typed, the request alone is sent. Why not
the screen's text, as the box sent before: text pasted into a prompt is
stale the moment it lands and loses colors and the cursor, while an agent
told how to screenshot sees the app live, as an image, and can drive it.

## Delivery and history

The chat window uses the same `msg` and inbox mechanisms as CLI messaging.
A process with the `agent` setting receives the sender/reply header; without
it, only the message text is typed, followed by Enter unless submission is
disabled. Message sanitization and bracketed-paste behavior are described in
[Screens](screen.md#messages-between-processes).

Sending to a process uses a short-lived helper so the display can continue
updating. The window distinguishes a pending send, confirmed delivery, and a
failed delivery with its reason. A delivery confirmation means Backmux
accepted the text for the recipient; it does not establish that an agent
processed it or completed a task. A reply to an outside sender is appended
to that sender's inbox.

The compositor checks its inbox and active-chat ownership every 250 ms.
Opening the same chat identity in another terminal, on this machine or a
linked one, hides the previous window. Group drafts and inactive drafts
stay in their original terminal. For an active direct conversation, the
previous compositor writes its draft
to `<store>/chat/<name>.draft`, and the new one puts it before any text
typed there. Sent and received conversation entries are appended to
`<store>/chat/<name>.log` and replayed when chat first opens in a compositor.
Each compositor shows a received message, and the first one to read it
appends it to the log, once; `<store>/chat/<name>.logged` records how far
into the inbox the log has reached.
The log is separate from each program's output and received-message log.

The in-memory view retains up to 24 conversations with up to 300 messages
each. Older entries can leave that view as its limits are reached. Drafts,
window geometry, and pane arrangements are not persisted by the conversation
log. Reattaching a process does not restore an entire terminal.

## Display and input

Each terminal process's broker feeds its PTY output to a headless terminal
and appends it to the program log. An ordinary attach relays the terminal
stream. When pane or chat controls activate the compositor, it mirrors each
attached process into a local screen, lays out the panes, and draws the chat
window and help panels over them. `compose.c` emits changed cells and the
appropriate terminal modes and cursor.

These overlays exist only in the person's display. `screenshot`, screen-based
`wait` conditions, saved program screens, and program logs do not contain
chat or compositor help. Typing while chat has focus edits the draft;
typing while a pane has focus goes to that pane's program.

Pointer input is routed according to the pane and floating window under it.
Dragging the chat window changes only its geometry.

A click in a pane moves the chat window out of that pane's way at the
size chat starts at; the window stays open. It goes to the corner of the
screen nearest it that is clear of the pane, as far from the edges as it
starts: with one pane on screen, the top right corner where it starts;
with two side by side, the other side. The focus moving to a pane the
window covers, by keys too, moves it the same way. A click on the window,
or Ctrl-Space c, moves it back to the place and size that the person gave
it. Ctrl-Space p opens the speed slider for both moves. Dragging or
resizing the window while it is moved makes that its place. Closing the
window, or a change in the terminal's size, returns it to its own place. Resizing the terminal
or changing a pane's layout resizes the corresponding PTY and screen;
the terminal driver sends SIGWINCH to the foreground process group.

The compositor uses Backmux's modeled terminal state. Terminal extensions
outside that model, such as inline images, are not reproduced. Raw output
remains available in `backmux logs`.

## Implementation map

| Source | Responsibility |
| --- | --- |
| `src/cli/main.c` | Shell selection, launch parsing, and supported options. |
| `src/console/attach.c` | Ordinary attachment and transfer to the compositor. |
| `src/console/mux.c` | Panes, windows, modes, chat ownership, inbox polling, and conversation log replay. |
| `src/console/chat.c` | Chat drawing, draft editing, recipient selection, and send helpers. |
| `src/console/compose.c` | Cell composition, terminal modes, and screen updates. |
| `src/runtime/settings.c` | Preparing the chat identity and process settings. |
| `src/runtime/inbox.c`, `src/store/inbox.c` | Inbox identity, delivery, and unread progress. |

The broker still contains support for stored `mode.chat` records from an
earlier launch model. Current launch commands do not enable that mode. Its
retained code is not the basis for the controls described on this page.
