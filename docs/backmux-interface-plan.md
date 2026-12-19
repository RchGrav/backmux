# The Backmux interface: implementation plan

[Docs index](index.md) | [Design](acp-interface.md) | [Glossary](glossary.md)

Status: plan (2026-12-09). This page turns step 4 of the design's build
order ([acp-interface.md](acp-interface.md), section 10) into branches that
agy (breezy_cable) builds and Claude (vivid_cavern) reviews. The owner
decided that the interface looks and works like a typical agent harness
**(decided)**; the details below follow that convention and are proposals
unless marked.

## 1. What the person sees

The interface runs in an ordinary Backmux pane. From top to bottom:

1. **Welcome.** On start: the Backmux name and version, the working folder,
   and two or three tips (for example "/ for commands", "! to run a shell
   command"). On the first run the wizard starts here (design, section 7).
2. **Transcript.** The conversation, oldest first, scrolling up:
   - the person's messages, after a `>` mark;
   - the agent's text, with Markdown (headings, lists, code blocks with
     their language's colors);
   - the agent's reasoning, dimmed and folded to one line; a key opens it;
   - tool calls, one line each with a status mark (pending, running,
     done, failed) and the tool's title, and the output folded under it;
   - permission requests, inline (section 4);
   - the plan as a checklist, updated in place;
   - notices from Backmux (for example "Control moved to Zed").
3. **Input.** One or more lines between two horizontal rules, the full
   width of the pane. **(decided)**
4. **Status line**, under the lower rule **(decided: the lower right shows
   the attached agent, its harness name, and its thinking level)**:
   - left: the session state (idle, running, waiting for you), and
     whether this pane controls the session or watches it;
   - right: the harness name, the model, the thinking level, and the
     machine when it is not this one, for example
     `claude · opus · thinking: high · pi`.

   The model and thinking level come from the session's config options by
   category (`model`, `thought_level`, and `speed` when present), so no
   harness needs its own code. Categories checked on the ACP Session
   Config Options page, 2026-12-09. A key or a click on an item opens its
   selector.
5. **Diff panel** **(decided)**: a panel beside the transcript, or over it
   on a narrow pane, that shows the files the session changed. A list of
   files with added and removed line counts, and the selected file's diff
   with line numbers, added lines green and removed lines red. It shows
   ACP diff content (v1 tool-call `diff` content; v2 diff file states). It
   opens with a key or by clicking a diff in the transcript, and closes
   with Esc. **(filled in, 2026-12-09: no click yet; the interface does not
   capture the mouse, because capture would take the wheel and text
   selection from the terminal's scrollback. Ctrl-G and `/diff` open it.)**

The interface draws on the primary screen, not the alternate screen, as
typical harnesses do. The terminal's own scrollback then keeps the
transcript, and libth records it in its logical (line) mode, which its
Agent split-screen playback is built for (`crates/libth/SPEC.md`, the
`LOGICAL` and `SPATIAL` spans). Panels that cover the transcript (the diff
panel, selectors, the wizard) are drawn in the area above the input and
removed when they close.

## 2. Keys

These follow the usual harness keys. Ctrl-Space keeps belonging to
Backmux's panes; the interface never uses it.

| Key | Action |
| --- | --- |
| Enter | Send the input |
| Ctrl-J, or Shift-Enter where the terminal reports it | New line in the input |
| Up, Down (input empty, or at its first or last line) | Previous or next input |
| `/` at the start of the input | Command menu, filtered as the person types |
| `@` | Complete a file name from the working folder |
| `!` at the start of the input | Run the rest as a shell command in a new pane (no agent needed) |
| Esc | Interrupt a running turn (`session/cancel`); close a panel or menu |
| Esc Esc (input not empty) | Clear the input |
| Tab | Accept a completion |
| Shift-Tab | Next value of the session's `mode` option |
| Ctrl-O | Open or fold the latest tool output or reasoning |
| Ctrl-D (input empty) | Exit the interface, as harnesses do |
| Ctrl-G, or `/diff` | Open or close the diff panel **(filled in, 2026-12-09: Ctrl-D stays exit)** |
| Ctrl-T | Take control of the session (observer only) |

Every key is listed by `/help` and in a help page under `src/cli/help/`,
and a test fails when the two disagree, as the Ctrl-Space ? panel and
`help keys` do today (docs/help.md).

## 3. Commands

1. Backmux's own commands are plain: `/help`, `/agent` (start or attach an
   agent), `/attach`, `/shell`, `/connect`, `/secret`, `/mcp`, `/layout`,
   `/wizard`, `/exit`, and one for each CLI command (design, section 1.1,
   item 3). They work with no agent.
2. A harness's commands carry its name, `/claude:review`; the interface
   sends the harness `/review` as prompt text, which is how ACP runs
   commands (design, section 6.6).
2a. A command that needs the terminal (`/attach`, `/shell`, `/call`,
   `/manager`, `/connect`, `/top`, and the others the CLI runs
   interactively) gets it: the interface leaves raw mode, clears its
   input area, runs the command on the real terminal, waits for it, and
   draws the input again below its output. Detaching (Ctrl-Space ])
   returns to the interface. **(filled in, 2026-12-09)**
2b. The menu and `/help` list only commands that work in this build.
   **(filled in, 2026-12-09)**
3. The command menu shows both groups, Backmux's first, each with its
   description and the hint for its input.
4. In the no-agent setup only Backmux's commands exist, and plain text in
   the input says how to start an agent or run a command, instead of being
   sent anywhere.

## 4. Permission requests

A request appears in the transcript as a box with its title, its
description, the subject (the tool call or command), and its options
numbered 1, 2, 3. The controller chooses with the number, or with Up, Down
and Enter; Esc rejects once. The input is held while the box is open. An
observer sees no box: its status line says "waiting for" the controller,
and afterwards the transcript says who answered and how. **(built in
ui-tools, 2026-12-09)** This is the controller's pane,
so the keys are its own; popups on the bar for a person anywhere follow
the sign-in routing (design, section 9.7, item 8).

## 5. Code layout

1. Rust, in `crates/backmux/src/ui/`, one concern per file and none
   over 500 lines: the screen model, the transcript, the input, the status
   line, the diff panel, the command menu, the permission box, the wizard,
   Markdown, and the connection to the broker.
2. A C command, `backmux interface` **(filled in: the owner's own name for
   it)**, calls one Rust entry point, `bm_interface_run`, so Backmux stays
   one program.
3. The drawing library is `ratatui` with `crossterm`, with an inline
   viewport for the primary screen. Before the first branch merges,
   `scripts/release_build.sh` must build it for every release target,
   including `mipsel` and `riscv64` musl. If it does not, the screen code
   is written on `crossterm` alone.
4. The interface speaks ACP to the broker's socket (design, section 4.5)
   with the client in `crates/backmux/src/acp/client.rs`, extended to
   parse every session update of v1 and v2.

## 6. Branches, in order

Each branch is reviewed by Claude: the code read against this page and the
design, `make ci`, and the interface driven in a scratch HOME with
`backmux send` and checked with `backmux screenshot --image`.

1. **ui-shell**: `backmux interface`, the welcome, the input between rules,
   input history, the status line (left side), `/help` and `/exit`, the
   no-agent message, and the build check of item 5.3. No agent needed.
2. **ui-commands**: the command menu, every Backmux command (the parity
   test), `!` commands, and `@` file completion. No agent needed.
3. **ui-wizard**: the first-run wizard and the no-agent setup
   (`agent-features off`). No agent needed. The question "start with
   the shell or the interface" (design, section 7, item 6) waits until
   bare `backmux` can open the interface: `src/cli/main.c` is at its
   line ceiling, so it needs a split first.
4. **ui-session**: attach to a broker as controller or observer, replay,
   send prompts, show message text and reasoning, Esc to interrupt, the
   status line's right side (harness, model, thinking level), and Ctrl-T.
   Needs the broker (design step 1).
5. **ui-tools**: tool calls, their output, permission boxes, the plan, and
   terminal output.
6. **ui-diff**: the diff panel.
7. **agent-registry** **(decided, the owner, 2026-12-09)**: any harness in
   the official ACP `registry.json` can be chosen, installed or not.
   - The `/agent` selector and the wizard list every registry agent,
     marked installed (on `PATH` or under `~/.cache/backmux/agents/`) or
     available. Choosing an available one installs it, then starts it.
   - Install follows design section 8 items 5-7: the platform's binary
     archive, else `npx` or `uvx` when that tool is present (otherwise the
     entry says which tool it needs). The registry gives no digest, so the
     first install of an agent asks once, showing the download host; a
     digest that Backmux has and that does not match is refused. The copy
     goes to `~/.cache/backmux/agents/<id>/<version>/`.
   - `registry.json` is fetched with a cache (a day), so the list works
     offline from the last copy.
   - `default-agent <registry id>` is a config key, set in the wizard and
     by `/agent default <id>`. With agent features on and a default set,
     the interface attaches at start to a running broker of that agent in
     this folder, or starts one. Esc during that start leaves it idle.
     **(filled in)**
4a. **Broker follow-ups found in ui-session (filled in, 2026-12-09)**:
   the broker logs the controller's prompts and replays them as
   `user_message_chunk`, so an attached pane shows each turn with its
   question; it sends turn start and end as `_backmux/event`, so watching
   panes show "running"; and it names clients by their record name
   ("Control moved to rich's interface"), not by number.
7. **ui-config**: selectors for every config option, Shift-Tab for the
   mode, and the harness's commands in the menu.
8. **ui-mcp**: the MCP calls of the session (design, section 6.7).

Branches 1-3 need no agent and can be built while the broker (design step
1) is built. Each branch adds its tests: screen checks through `screenshot`, and
unit tests for the update parser against recorded ACP messages.
