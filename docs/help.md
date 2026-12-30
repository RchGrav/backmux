# Maintaining the help system

[Docs index](index.md) | [Contributing](../CONTRIBUTING.md) | [Glossary](glossary.md)

Backmux help proceeds from functional command groups to command usage,
workflow guides, and detailed reference. Interactive help describes the
keys after the prefix, or the keys of playback or the scrollback while the
active pane shows one. Use the [glossary](glossary.md)
throughout, and apply the product-language rules in [AGENTS.md](../AGENTS.md).

## Where the text lives

| Surface | Source | Rendering |
| --- | --- | --- |
| `backmux help`, `-h`, `--help` | [overview.txt](../src/cli/help/overview.txt) for a person; [operator.txt](../src/cli/help/operator.txt) for an operator agent (`BACKMUX_ROLE=operator`); [tasks/index.txt](../src/cli/help/tasks/index.txt) for a worker agent | `backmux_usage` in [runtime/commands.c](../src/runtime/commands.c) adds the version banner to the person's page; `backmux help operator` opens the operator page directly. |
| Topic index | [topics.txt](../src/cli/help/topics.txt) and [index.txt](../src/cli/help/index.txt) | `help all` groups names by task. `help --full all` adds command descriptions. |
| Search | [search.rs](../crates/backmux-app/src/help/search.rs) | `help search <words>` matches names, descriptions and page text. It returns up to four topics. `help agents <words>` limits the search to agent tasks. |
| Agent tasks | [tasks/](../src/cli/help/tasks/) | `help agents` (the index) and `help assist`, `look`, `drive`, `reply`, `replies`, `test`, `serve`, `job`, `delegate`, `check`, `cleanup`. |
| Task guides and command aliases | [guides/](../src/cli/help/guides/) | `help install`, `tui`, `share`, `messaging`, `service`, `panes`, and `aliases`. |
| One command | [commands/](../src/cli/help/commands/) | `help COMMAND` or `COMMAND --help`; aliases share the canonical page. Persona commands use `help personas` or `agents --help`, preserving `help agents` as the task index. |
| Provider keys | [commands/vault.txt](../src/cli/help/commands/vault.txt) | `help vault` explains how to save and update API keys. Use `help keys` or `help keyboard` for keyboard shortcuts. |
| Terminal keyboard shortcuts | [menus/keyboard.txt](../src/cli/help/menus/keyboard.txt) and [keys/](../src/cli/help/keys/) | `help keyboard` lists shortcuts by task. `help prefix`, `playback`, `scrollback`, `windows` and `zones` share text with [mux_help.c](../src/console/mux_help.c). `help --full keys` prints the combined reference. |
| Interface keyboard shortcuts | [interface-keyboard.txt](../src/cli/help/keys/interface-keyboard.txt) | `help interface-keys`, the interface command `/help keys` and the `?` panel use this file. [build.rs](../crates/backmux/build.rs) generates the rows used by the panel. |
| Additional examples and background | [extra/](../src/cli/help/extra/) | `help examples` and `help features`, listed by `help help`. |

[scripts/gen_help.sh](../scripts/gen_help.sh) compiles the text pages into `gen/help_text.c` by default.
The compact build uses `gen/profiles/size/help_text.c`.
[core/help.c](../src/core/help.c) looks up a page and passes its lines to the application.
[help.rs](../crates/backmux-app/src/help.rs) selects and formats lines for the reader.
The MCP command descriptions use the same compiled pages.
Edit the source text under `src/cli/help/`.
Installed binaries can display help offline.

At widths from 20 through 79 columns, [layout.rs](../crates/backmux-app/src/help/layout.rs) wraps prose and adjusts two-column references.
The terminal can wrap long command examples.
Redirected output retains the source line breaks.

Adding a command requires its parser row, dispatch, canonical help page,
and a line in `index.txt`. An alias is named on its canonical command's
page, and the help test fails for one that is not.

Keep the topic index short. Link each topic to the relevant command, mode
or task. Search ranks exact words above prefixes and close spellings.
It displays the matching command and a short description. For example,
`backmux help search copy text` includes the scrollback reference.

## Page shapes and notation

- **Command pages:** the usage line(s), a blank line, then one purpose
  line that is word for word the command's line in `help --full all`
  ([index.txt](../src/cli/help/index.txt)), then the details. Why: a reader
  always knows where to look, and the help test fails if the index and a
  page disagree.
- **Notation:** arguments in angle brackets, lowercase (`<target>`,
  `<program>`, `<args>`, `--name <name>`), as the front page writes them;
  `[...]` optional, `...` repeatable. `<target>` replaced `<name|id>` when
  pane labels (2C) became targets. `Ctrl-Space ]` means press and release
  Ctrl-Space, then press `]`. `Ctrl-x` means press the keys together.
- **Labels and one-line descriptions:** use familiar names for screens and
  describe actions in terms of what the reader sees or does. Name the key
  when a shortcut sends a keystroke to the program.
- **Selecting and moving** after the prefix are named by the operation
  ("Select adjacent pane", "Move pane with arrows"), not as modes.
- **The panel** must fit 80x24. Check that its labels fit in both columns
  and stay inside the frame.

## Help for its reader

Help is for whoever runs it. Why: an agent pays for every token it reads,
and a page written for someone else's case reads to it as a missing
feature (an agent inside backmux, reading the page for senders outside it,
reported features as missing that it had).

The agent command reference groups tasks under Debugging TUI, Orchestrating
Agents, and Process Management. Both agent views use these sections. The
orchestration section tells an outside agent how to run an inbox monitor.
The inside version explains direct delivery to the harness. A caller with no
detected harness sees the regular overview and can open `backmux help agents`.
Both views link to the compact topic index at `backmux help all`.

[runtime/help_reader.c](../src/runtime/help_reader.c) works out the
reader, reading only (help never makes an inbox, a record, or a directory):

- **Inside or outside backmux:** `BACKMUX_ID` or `BACKMUX_NAME` set, the
  rule `msg` uses to choose its sender.
- **Agent, operator, or person:** `BACKMUX_ROLE=operator` selects the
  operator agent view ([operator.txt](../src/cli/help/operator.txt) on bare
  `backmux help`, and full command and pane help on every topic rather than
  worker stubs). Otherwise, a known harness among help's parent processes, up
  to the backmux broker: the list chat uses (`console/agents.c`) plus the
  config's `agents`, matched by process name, argv, or a directory of the
  executable's path (Claude Code's binary is named for its version).
- **Facts a page can name:** the process's name and who started it, who last
  wrote to it (its `.msgs` log), an outside agent's existing inbox.

Place reader tags on their own line.
Use `[agent]`, `[person]`, `[inside]` or `[outside]`, or combine tags as `[agent inside]`.
Use `[all]` to end a block.
The application fills placeholders such as `{name}`, `{parent}`, `{last_from}`, `{inbox}` and `{next}`.
Command targets can use the corresponding `_raw` forms.
A missing value hides its line.
Use `{!key}` to keep a line only when the value is missing.

Run `backmux help --full PAGE` to include all reader blocks and omit lines with reader-specific placeholders.
Test builds compiled with `-DBACKMUX_TESTING` also accept `BACKMUX_TEST_HELP_READER`.
The help tests use this variable to select a reader independently of the invoking process.

## Write and verify a workflow

State when it is useful, name any required application, show a short sequence,
and explain the commands where they are used. Separate interactive actors
and phases: a person, a lead agent, and a detached worker do not all run
the same block. Place stopping and cleanup after the result has been checked.
Use comments that are valid shell syntax in copyable command blocks.

Keep terminal text within 80 columns and keep the overview selective.
Detailed defaults, compatibility spellings, and less-common options belong
in per-command help and the complete reference. Use the existing topic
redirects in `help_renamed` when a guide moves.

Before documenting behavior, trace it to the implementation and an observable
result. The important boundaries in these guides are:

| Behavior | Implementation evidence | Regression coverage |
| --- | --- | --- |
| Native launch commands, flag forms, and recall | [cli/main.c](../src/cli/main.c), [runtime/start.c](../src/runtime/start.c), [runtime/call.c](../src/runtime/call.c) | Launch-mode, plain-background, recall, and exit-code tests. |
| Screen text, color PNGs, cursor, keys, mouse, resizing, and waits | [runtime/screen_cmds.c](../src/runtime/screen_cmds.c), [console/broker.c](../src/console/broker.c), [screen/](../src/screen/) | Screen unit tests, Vim keyboard/mouse, pipe-input, saved-screen, idle, and output-sequence tests. |
| Shared attachment, panes, and separate chat | [console/mux.c](../src/console/mux.c), [console/attach.c](../src/console/attach.c), [console/chat.c](../src/console/chat.c), [console/compose.c](../src/console/compose.c) | Attach/detach and chat tests; the shared-screen guide also has a manual PTY walkthrough. |
| Outside sender identity, inbox history, monitor, and reply waits | [runtime/inbox.c](../src/runtime/inbox.c), [store/inbox.c](../src/store/inbox.c), [runtime/screen_cmds.c](../src/runtime/screen_cmds.c) | `test_operator_inbox_round_trip`, `test_operator_monitor_stream_and_seen`, `test_operator_inbox_timeout_bounds`, `test_operator_inbox_names_do_not_shadow_calls`, `test_operator_inbox_parallel_registration`. |
| Logs, stopping, saved records, and purge | [runtime/signal.c](../src/runtime/signal.c), [runtime/purge.c](../src/runtime/purge.c), [runtime/remove.c](../src/runtime/remove.c), [runtime/call.c](../src/runtime/call.c) | Log, signal escalation, save/rename, delete, rm, and purge sweep tests. |

The black-box tests live in [tests/test_backmux.sh](../tests/test_backmux.sh).
The help test compares compiled output with each source page, verifies
canonical command and alias coverage, checks full-reference inclusion, and
checks line lengths. Syntax checks alone do not prove that an example works:
run the application, inspect its screen, and verify its expected result.

```sh
make -j4 CFLAGS='-std=c11 -Wall -Wextra -Wpedantic -Werror -O2' \
  backmux backmux-dynamic backmux-test
BACKMUX_TEST_ONLY=help_pages_fit_and_say_it BACKMUX_TEST_BIN=./backmux-test \
  bash tests/test_backmux.sh
make test
make lint
```

Render the overview, affected command pages and guides, and the interactive
help modes after editing. See [CI parity](CI-PARITY.md) for platform and
privilege coverage.

## Help page size

Keep each command, guide and task page within 80 display columns and 24 rows.
A header may use up to two additional rows followed by one blank row.
Put the purpose and common actions first. Link related topics by command name.
Longer references break between sections where possible. The header gives the
next command, such as `backmux help run --page 2`. Use `--full` for the combined
reference. Page numbers refer to the current terminal width and reader.

The CLI tests follow the links and compare the complete text to the source.
The keyboard panel reads its source directly and manages its own scrolling.
