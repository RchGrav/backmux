# Backmux product model

[Docs index](index.md) | [Glossary](glossary.md) | [Interactive controls](backmux.md)

Backmux manages named process groups on the host. It records how each program
was launched, captures its output, and checks process identity before sending
signals. Terminal processes also have a screen that people and agents can
inspect and control. Messaging connects managed processes and named inboxes.

The command definitions in `src/cli/main.c` and `src/cli/specs.c`, the runtime
handlers, and the console input handlers define the implemented behavior.
This page summarizes that behavior; `backmux help COMMAND` describes each
command's syntax and options.

## Objects and names

| Term | Meaning |
| --- | --- |
| Managed process | A program and its managed process group, identified by a Backmux ID and name. Its record can remain after the program exits. |
| Process record | Stored launch settings, identity information, and recorded status. |
| Saved process | A process record that purge keeps, set by `save`. Saving does not stop `purge all` from ending the running process. |
| Terminal process | A managed process running on a pseudoterminal (PTY), with a console broker and a headless terminal screen. |
| Pane | An attached view of a terminal process within the compositor. |
| Window | A numbered group of up to four panes. One terminal can contain nine windows. |
| Chat window | The person's messaging interface, drawn over the attached panes. |
| Inbox | A named message destination for a sender outside a managed process, including the person's chat identity. |

Use **PID** for an operating-system process identifier and **Backmux process
ID** for the 12-character hexadecimal record identifier. A name, ID,
or supported unique prefix selects a process; see `backmux help targets`.
Names remain reserved until the record is removed. Renaming changes the name
without changing the Backmux ID.

## Launch a program

| Command | Terminal and attachment | Message delivery |
| --- | --- | --- |
| `backmux call PROGRAM [ARGS...]` | PTY, attached | Typed into the program behind a sender and reply-command header. |
| `backmux detach PROGRAM [ARGS...]` | PTY, detached | As for `call`. |
| `backmux server PROGRAM [ARGS...]` | Background process with a log, without a console | No interactive message input. |
| `backmux server -w PROGRAM [ARGS...]` | As above, with an exit waiter | The waiter records the program's exit status. |
| `backmux shell [SHELL [ARGS...]]` | PTY, attached | As for `call`; chat has a separate inbox identity. |

All launch commands accept `--name NAME` before the program. Arguments after
the program belong to that program. `call`, `agent`, `server`, and `detach`
select the launch mode; do not combine them with conflicting session flags.

The bare form `backmux PROGRAM [ARGS...]` defaults to an attached PTY.
`backmux run` accepts the same launch syntax. The supported flag forms
(`-it`, `-dt`, `-d`, `-dw`, and pipe-input `-i`) remain available;
`backmux help aliases` and `backmux help launch` describe them.

A plain `server` or `-d` launch leaves no Backmux supervisor to record its
exit code. `server -w` or `-dw` keeps a waiter. A console broker or restart
supervisor records the exit for the modes it manages. `wait NAME` prints
the recorded exit code, or `-1` when the process ended without one.

## Inspect and control a process

| Task | Commands |
| --- | --- |
| List processes | `list` shows running and unknown-state processes in the selected scope; `list all` includes stopped records. |
| Inspect a record | `info NAME` shows readable details and environment variable names; `inspect NAME` prints the JSON record, including recorded values. |
| Read output | `logs NAME` reads captured output; `tail NAME` follows new output from a running process. |
| Inspect a screen | `peek NAME`, `peek NAME --json`, `peek NAME --image FILE` |
| Provide input | `send NAME` supports text, keys, paste, and mouse events; `msg NAME TEXT` delivers a message. |
| Wait for a result | `wait NAME` waits for exit; screen conditions include `--match`, `--regex`, and `--idle`. |
| Resize a terminal | `resize NAME COLS ROWS` |
| Attach interactively | `attach NAME`; the default detach sequence is Ctrl-Space, then ]. |
| Stop a process | `end NAME` hangs up a process that has a terminal (SIGHUP) and sends SIGTERM to one that has none, waits up to five seconds, then revalidates and sends SIGKILL if needed. `kill NAME` sends SIGKILL immediately. |
| Relaunch a stopped process | `recall NAME` reuses its record, name, launch settings, and log. |

Only one interactive client attaches to a process at a time. A new attach
replaces the previous client without stopping the program. Independent
`peek`, `send`, and other control requests remain available while attached.
A pipe-input process also has a broker and can be attached; a plain server
has logs but no screen or input console.

`ports` uses Linux process metadata to observe endpoints. `stats` samples
process group resources and marks unavailable measurements in its output.

## Process settings and saved processes

`set` and `unset` edit the record of a running or stopped process:

| Setting | Effect | `unset` result |
| --- | --- | --- |
| `working=DIR` | Use this working directory on the next launch. | Use the working directory of the next recall invocation. |
| `program=PROGRAM` | Change the executable for the next launch. | Rejected; a program is required. |
| `args=ARGS` or `args -- ARG...` | Change arguments for the next launch. The `args=...` form splits on spaces and tabs; `args --` preserves shell argument boundaries. | Launch without arguments. |
| `name=NAME` | Rename the process immediately and retain its current retention state. | Rejected; the record retains a name. |

`save NAME` keeps a process record through purge.
`rename NAME NEWNAME` preserves the process's retention state.
`delete NAME` removes an ended process. `rm -f NAME` can stop and remove a
running process.

`purge` collects eligible ended process records, logs, and recordings.
`purge all` also ends unprotected running processes. Logs, recordings,
and brokerless processes start protected. Change protection in
`backmux manager` before running purge. See `backmux help purge`.

## List scope

`list` includes a USER column and has explicit store selection. A normal
user's default scope is their own store; root's default is the system store.
`-u` selects the user's store, `-s` selects the system store, and `-a` selects
both (root also enumerates other users' stores). Positional `all` includes
stopped records, independently of store selection. A name filter includes
matching stopped records unless `--live` is given.

`ps` is the Docker-style view: a normal user sees their own processes and
redacted system entries; root sees the system store. `ps -a` includes stopped
records. It omits the USER column and does not accept `list`'s scope flags.

Root-managed records expose only their public projection to normal users.
Private command and owner fields appear as `hidden`. Public ports reflect
root's last refresh during `list` or `ps`, so they can lag behind the process.
See [Store](store.md) and [Docker-style syntax](docker-familiarity-contract.md).

## Chat, panes, and help

Interactive terminal controls use Ctrl-Space followed by a command key.
Ctrl-Space r opens the Record Manager, which attaches a running process as
a pane; Ctrl-Space then an arrow selects the adjacent pane; Ctrl-Space ]
detaches.
Ctrl-Space c opens the person's chat window over the attached process; it
lists agent harnesses only. `backmux shell` starts with your shell, the bar
along the bottom, and on non-first starts the floating chat window (hidden on
first start while first-run setup is pending).
Chat uses its own inbox name; it is not the shell process's message receiver.

Ctrl-Space ? shows the command help. During playback or in the scrollback,
`?` shows the keys of that view.
The [interactive reference](backmux.md) lists the implemented shortcuts.
The [shell and chat guide](shell.md) covers messaging and display behavior.

At the CLI, `backmux help` groups commands by task, `help COMMAND` gives
usage details, task guides explain workflows, and `help all` is the index
of every page.
