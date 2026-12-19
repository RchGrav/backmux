# Console

[Docs index](index.md) | Related: [Screens](screen.md), [Launcher](launcher.md)

`call`, `agent`, `detach`, and `shell` run terminal processes on a
pseudoterminal (PTY) owned by a **console broker**. `call`, `agent`, and
`shell` attach immediately; `detach` starts without an attached client.
The bare launch and `-it` / `-dt` forms select the corresponding terminal
modes. `backmux attach NAME` reconnects later (`console` is an alias).

A pipe-input process (`-i` without `-t`) also has a broker, which owns its
input pipe rather than a PTY; see [Programs on pipes](#programs-on-pipes).
An active restart policy uses the restart supervisor instead and does not
provide that pipe-input console.
Ctrl-Space ] detaches without stopping the program. With several panes,
it detaches the active pane. `--detach-keys` changes the sequence.

The broker manages output and exit status for one managed process. For a
terminal process it owns the PTY master and a private socket under the store's `console/` directory
(0700 directory, 0600 socket). The broker admits root, the process's owner, or
the sudo-named user, judged by peer credentials. The client in turn refuses a
listener owned by anyone but root or the socket's owner, so a swapped-in
listener cannot impersonate the broker. The broker:

- compresses captured output and records its stream and timestamp in the output index;
- feeds the same bytes to a headless terminal, which `backmux screenshot`, `send`,
  `wait`, `resize`, and `msg` use (see [screen.md](screen.md));
- serves one attach client at a time, plus short-lived control clients and
  nested-attach registrations. A new attach closes the previous client's
  connection and takes over the console without stopping the program;
- repaints a newly attached terminal from the live screen (cells, colors,
  input modes, cursor), so an idle reattach shows the real current state;
- forwards window-size changes to the PTY (the kernel signals SIGWINCH);
- stamps the process's exit status when the target ends and writes its final
  screen beside the log.

## Terminal history

While a program writes lines of text, the broker records the lines only, in the archive `<id>.thst`: playback lays them out at the size it shows them at.
Every state of a line is recorded: a change that overwrites or removes what the program wrote since the line's last recorded state records that state first, so a spinner's steps and each redraw of a progress bar are kept even when several arrive in one read.
Text added in new places, and a cursor move without a write, are recorded once per read.
The program's first cursor placement (`CSI H`, `f`, `A`, `B`, `d`), screen erase (`CSI J`), scroll region (`CSI r`) or switch to the alternate screen starts a screen; leaving the alternate screen or a reset (`ESC c`) returns to lines of text.
While a screen lasts, the broker records it as terminal moves, in the order the program makes them.
The screen model reports each changed cell and each scroll as it happens, and the broker passes each one to libth.
A screen's first state is recorded at the end of the beat before, so a player finds it in place as the beat starts.
A screen ends before the terminal restores the primary screen: a synchronized update still held is recorded first, and the restored lines are recorded as lines, not as part of the screen.
A scroll is one move: the rows that moved are not written again, only the rows it opens.
libth drops a write that changes nothing, and writes nothing while the screen is still.
A synchronized update (`CSI ? 2026 h` to `CSI ? 2026 l`) is recorded as one change when the program ends it, or after one second.
A clear of the whole screen (`CSI 2 J`, `CSI J` from the first cell, or `CSI 1 J` from the last), or a switch to the alternate screen during a screen, is recorded with the drawing that follows it as one change, as version 4 recorded every screen: nothing is recorded until the program has written nothing for 16 ms, for at most one beat, and then the cells that differ from the screen before the clear are recorded.
Another such clear after the program has drawn something ends the wait early: the picture drawn since the first clear is recorded as its own change. Two pictures that the broker reads together are then both recorded.
The recording marks that change, and a synchronized update, as one change, which playback shows at once.
Playback then never shows the empty screen between two pictures, or rows of two pictures at once.

The screens are in `<id>.th5`, beside the archive `<id>.thst`, in libth's recording format 6.
A beat is 62.5 ms. A chunk covers up to four minutes. The recorder can close it earlier to limit its size.
A run's beats count from the start of the run, for its lines and its screens alike.
While playback plays, the changes recorded in each beat are shown one after another across the beat, in the order the program made them: the states of lines, and the terminal moves of a screen.
A change marked as one, such as the screen after a clear and its redraw, is shown at once.
Pausing holds the selected step. At the end, playback shows the final state.
In a beat that a switch between lines and a screen divides, each side's changes are shown across that side's part of the beat.
A screen begins at the start of its beat when the lines recorded nothing in that beat and have no line still open: the beat is not divided, and its screen changes are shown across the whole beat.
Pane playback, `backmux manager play`, and the HTML export play this way.
The format has no settings.
Continuous playback carries the screen from one second to the next and does not depend on the interval.
An HTML or archive export places its own keyframes about 16 seconds apart, and sooner by the same size rule, and compresses the beats between two keyframes together.
A resize forces a keyframe on its recorded beat and starts a new interval on the same timeline.
Idle beats hold the preceding screen state. After each hour without program
output or a recorded resize, the broker publishes an idle marker. It starts
a new spatial span with a keyframe or advances the time of a logical span.
Playback can seek between markers using the preceding state.
Opening pane playback during an idle period publishes elapsed recording time
without adding another keyframe.

## Attachment and detachment

The attach client sends a detach frame on `Ctrl-Space ]`. The broker closes
the connection. The client holds `Ctrl-Space` until the next key arrives.
Press `Ctrl-Space` twice to send a single prefix key to the program.
Other prefix keys turn the attach into a terminal that shows panes, which
receives that key and the input after it.
With a custom detach prefix, an unmatched sequence follows the attach
client's configured key handling. Two-key configurations also provide the
compositor prefix. See [Interactive controls](backmux.md).

Ctrl-C means one thing wherever you are on a process: it goes to the program. On
a PTY the key reaches the program's terminal, which signals it. For a program
on pipes, the attach client turns Ctrl-C into an interrupt frame and the
broker sends SIGINT to the program's process group. Following a log (`backmux
tail`, `--tail`, `logs -f`) is not being on a process: there, Ctrl-C stops
following.
Two cases need more than that.

**Nested attach.** Attach to one process from inside another — `backmux attach
ktui` typed in a `backmux shell` — and there are two clients in a row, with the
detach keys reaching the outer one first. Taken there, they would put the
shell in the background with the inner attach still running inside it,
holding its process's console where no key can reach it. So an interactive
attach client (stdin and stdout both terminals) started inside a process
(`BACKMUX_ID` names it, and its console endpoint exists) tells that process's
broker so: a
`nested keys=<its detach keys>` control request on a connection it keeps
open while attached (the broker accepts it only from a process in its own
program's session; the connection closing is how it learns the client has
gone). When a detach frame arrives and such a client is at the front of the
terminal — in the PTY's foreground process group — the broker types that
client's keys into the PTY instead of detaching its own. (Where the PTY will
not say which group is in front, the most recently registered nested client
is chosen.) The keys therefore
let go of the innermost attach, the one on screen; pressed again, with
nothing nested, they detach the outer process. And when an attach client goes
away for any other reason while one is nested in its terminal, the nested
one is detached the same way: nobody is looking at it any more.

**Client disconnection.** A closed terminal window or killed client sends no
detach frame. The broker monitors the connection and client liveness to
release its attach state. Closing only the input side, as an output-only
client may do, is not sufficient evidence that the client has gone. A new
authorized attach replaces any current client independently of these probes.

The attach client saves the terminal settings, enables raw input, and
restores the settings on detach. It also resets terminal modes left by the
program, including mouse reporting, bracketed paste, application keys, and
cursor visibility. An attached launch can use the terminal inline; a split
uses the alternate screen and restores the prior screen when it closes. Non-TTY attaches stream stdin/stdout without screen
switching. Use `backmux attach --no-stdin` to receive output without sending
input. The socket waits for protocol bytes before selecting an attachment or
control request.

When the program of a foreground `-it` launch ends, `backmux` exits with its
exit status, as a launch without `-t` does. An inline `-it` launch leaves the
program's output where the program wrote it. When an attach on the alternate
screen ends, such as `backmux shell` or `backmux attach`, the terminal shows
the screen from before the attach. Backmux does not print the process's last
screen over it; `backmux screenshot` shows that screen, and `backmux logs` shows the
output. An attached Docker-style launch returns the program's exit status
when available. An attach to an already ended process returns status 8. Use
`backmux logs` for its retained output.

A program that closes its terminal and runs on (a daemon dropping its
stdio) has nothing more to show, and nothing typed can reach it. Its broker
waits at most 500 ms for the program's exit event, then closes the console
without waiting for the program to exit. It lets the attached client go, and
the client says so: `backmux: web has closed its terminal and runs on; there
is nothing to attach - see 'backmux logs web'`. A `send --wait` or `wait`
that the console took earlier is let go too. A `wait --match` whose text is
on the last screen succeeds; otherwise the command says that the program
closed its terminal and exits with status 8. A `wait` that includes `--exit`
is answered when the program exits.

Chat and split panes are composed by the attach client (`mux.c`) when
requested. The broker still manages its own program's PTY, screen, and
control connections. Chat uses a separate inbox identity rather than
redirecting messages addressed to the shell process. Stored `mode.chat`
records retain the earlier broker-composed path; current launches do not
enable it. See [Shell and chat](shell.md).

The terminal a process starts on is settled by the launcher before the broker
exists — `--size COLS ROWS`, else the saved `detach-size` for a detached
launch, else the invoking terminal's size, else 80x24 — and both the PTY and
the headless screen are that size before the program is started, so its
first look at its terminal is already right. See [screen.md](screen.md).

For framed attach, the client sends the eight-byte signature
`68 6f 6c 64 76 31 00 00` in hexadecimal. It then sends frames with a
three-byte header `type + be16 length` (`D` data; `W` resize, payload be16 rows
then be16 cols; `X` detach; `E` end of input (a program on pipes reads EOF; on a PTY the broker types its end-of-input key, keeping its echo out of the output); `S`
interrupt - empty, Ctrl-C for a program on pipes, or one byte naming SIGINT
or SIGTERM for either kind; `P` "send me a stream", from a launch attaching
for a script; `N` "no terminal here", from any client whose stdin or stdout
is not a terminal, so the broker's screen answers the program's terminal
queries; `C` commit the recording for playback or scrollback). The client
receives the screen as plain bytes. On pipes with separate output streams,
`68 6f 6c 64 76 32 00 00` selects framed output that identifies each stream.
The signature `68 6f 6c 64 63 74 6c 31` opens a control connection (see
[screen.md](screen.md)). Anything else is raw passthrough in both
directions.

## Programs on pipes

`backmux -i <cmd>` (without `-t`) puts the program on pipes under a broker:
its stdin is a pipe the broker holds, and its stdout and stderr a pipe the
broker records in the log and feeds to the headless screen (reading `\n` as `\r\n`,
as a PTY would, so `screenshot` and `wait --match` work). Why a broker for a
program without a PTY: so the program never holds your terminal (handed your
terminal directly, it would keep reading your keystrokes after you left), so
Ctrl-Space ] can detach it, and so `backmux attach` can reconnect its input
and output later. `-di` starts it in the background with its input open.

The attach client for such a process keeps your terminal's lines and scrollback
(no alternate screen) and reads keys one at a time, editing each line itself:
echo, backspace, Ctrl-U, Enter sends the line, Ctrl-D on an empty line is end
of input (an `E` frame: the broker closes the program's stdin). With piped
input, bytes go through as they are and the end of the pipe is end of input.
Instead of a screen repaint, the first client - the launcher, attaching as
the program starts - gets this run's output so far from the log, so nothing
printed before it connected is lost; a client attaching later gets what
comes next, as `docker attach` does.

A launch that attaches from a script (stdin or stdout not a terminal) asks
for the same stream on a PTY process too (`P` frame), so a script gets the
output, not cursor moves. `backmux attach` keeps its repaint of the live
screen.

## Where Unix sockets are denied

Some sandboxes refuse Unix-domain sockets: `socket`, `bind`, or `listen`
fails with `EPERM`, `EACCES`, or `EAFNOSUPPORT`. There the broker serves
the same console over FIFOs instead, automatically.
`BACKMUX_CONSOLE_TRANSPORT=fifo` forces that transport for tests. FIFO is a
supported way to operate a process when sockets are unavailable: screenshot, send,
wait, resize, msg, and attach with detach and reattach retain their usual
behavior. A successful test with sockets available does not exercise the
automatic fallback; the socket-denied tests below cover that condition.

The endpoint is a FIFO (0600) at the usual `<id>.sock` path, and clients pick
the transport by its file type. It only ever carries fixed-size 17-byte
introductions — `kind` (`C` control, `A` attach), the 6-character suffix of
a private `<id>.sock.XXXXXX` directory the client made beside it, and the
client's pid — which are atomic, so concurrent clients never interleave. The
directory holds an `in`/`out` FIFO pair: the broker opens it, removes the
directory, and answers on `out`: `R` ready, `D` denied, or `B` busy when all control slots are occupied.
An attach request replaces the current attach client. From then on the pair is the connection, speaking the framed protocol above
(the kind byte identifies control clients, which skip the socket signature).

Access follows the socket rules. The client accepts an endpoint it owns (root
accepts the process owner's, and hands its channel to that owner); the broker
admits root, the process's owner, or the sudo-named user, judged by who owns the
channel's FIFOs, which must be private. A client's claimed pid is accepted
only if that process holds the channel's `in` FIFO open (Linux
`/proc/<pid>/fd`, macOS libproc). If the pid cannot be observed, it remains
unknown; this does not reject an otherwise authorized control request.
Channels left half-made by a client that died are removed by the broker
when it exits and by `backmux purge`.

The macOS FIFO path supplements `poll()` with nonblocking reads to detect
closed peers. The attach client probes at 250 ms intervals; a quiet FIFO
closure can therefore take up to one probe interval to detect. These probes
are compiled only for macOS. The Linux path uses the FIFO events reported
by `poll()`.

When the program can produce no more output — it exited, or it closed its
terminal and runs on — the broker stops listening at once (either transport)
and saves the final screen before waiting for the process, so `backmux screenshot`
answers immediately with that screen and says whether the program still runs.

## Across PID namespaces

Some sandboxes give each shell its own PID namespace over a shared
filesystem. A process ID from another namespace may be invisible here, or
may identify an unrelated process. Backmux records the launching namespace
(`pid_ns`, the inode of `/proc/self/ns/pid`) and, from a different namespace,
uses the shared store and the process's broker instead of consulting that PID:

- **Liveness:** Under the fallback (Unix sockets denied, or
  `BACKMUX_CONSOLE_TRANSPORT=fifo`), a shared lock on the process's log, held for
  its life, says it runs. A supervisor holds it — the broker of a `-t` or
  `-i` process whose endpoint came up as a FIFO, or the waiter that a `-w`,
  `--rm`, `--restart`, or foreground launch leaves behind. A recorded exit
  gives `Exited (N)`. Successfully checking that the lifetime lock is no
  longer held gives `Exited (?)` if no exit was recorded, with no age when no
  end time was recorded either (`src/runtime/list.c`). A missing or
  unreadable log, or an error checking its lock, gives `Unknown`: failure to
  inspect a lock is not evidence that it was released. A plain `-d` process has
  no supervisor; its output descriptors carry the lock, but its program may
  close them, so even a successfully observed unlocked log proves no exit.
- **Control:** `screenshot`, `send`, `wait`, `resize`, and `msg` talk to the broker
  through the console endpoint, a path both shells reach. `attach` uses the
  same endpoint. They can try that connection even when status is `Unknown`:
  a broker can still answer when this shell cannot inspect the process's pid or
  log lock. The connection uses the same access checks as usual.
- **Signaling:** For a `-dt` or `-di` process, `end`/`kill` ask the broker (a
  `signal sig=N` console request) to signal its program, which it can see.
  This can work when status is `Unknown` too. A plain `-d` or `-dw` process has
  no broker; end it from the environment that started it. An unreachable
  broker alone does not establish that the program exited.
- **Unknown state:** No exit recorded and nothing vouching for the process — a
  plain `-d` process whose lock is gone, a process with an unavailable lock probe,
  or a process placed without the fallback — reads `Unknown`. Purge sweeps
  leave it alone; `backmux delete NAME` removes its record.
  Control goes through an available broker, never a foreign PID.

Without the fallback, nothing is added: no lock is taken, and processes run
exactly as they do anywhere else. A plain `-d` process never opens a socket, so
the launcher checks for the fallback explicitly: is FIFO forced, or is
`socket` refused — and, on Linux, `bind` or `listen` on a throwaway abstract
address? In the launching namespace, and on
macOS (no PID namespaces), local evidence decides.

### Regression coverage

The `fifo-console` CI job runs the suite with FIFO explicitly selected and
again with Unix sockets denied by `tests/socket_ban_shim.c`. The second run
exercises automatic fallback. In `tests/test_backmux.sh`:

- `test_fifo_console_full_capability` exercises the FIFO console itself.
- `test_other_pid_namespace_follows_chain_of_command` checks live processes,
  broker control, and exit evidence across PID namespaces.
- `test_foreign_namespace_unavailable_log_is_unknown` checks missing and
  unreadable logs, including protection from an ordinary purge.
- `test_foreign_namespace_unknown_console_remains_usable` checks screen
  inspection, input, resizing, messaging, and waiting through a reachable
  FIFO broker while liveness evidence is unavailable.
- `test_foreign_namespace_unknown_exit_wait_times_out` checks that an
  unobservable process without a broker does not acquire an invented exit.
- `test_foreign_namespace_unreachable_console_is_not_ended` checks that a
  connection failure is reported without claiming that the process exited.

These cases preserve the distinction between socket availability, process
visibility, and evidence that a process has actually ended.
