# Processes on remote machines

[Docs index](index.md) | [Glossary](glossary.md) | [Help page](../src/cli/help/commands/remote.txt)

`backmux remote add NAME -- COMMAND` saves a remote machine, and
`--host NAME` starts a terminal process on it. The process record, the
output log, and the recording stay on this machine, so `ps`, `screenshot`, `send`,
`wait`, `end`, and the panes treat the process as any other terminal process.
This page describes how that works and where to verify it.

## Demo with Claude Code on Boat

Run the [demo](../scripts/boat_claude_demo.py) from the repository root on
x86-64 Linux with Python 3.9 or newer, Backmux and a signed-in Boat CLI.
The script opens a Backmux terminal if needed. Keep the
[Python helper](../scripts/boat_demo_support.py) beside the script.

```sh
python3 scripts/boat_claude_demo.py
```

This creates a small sandbox for one hour without account environment
variables, snapshots or monitoring. Pass a Boat sandbox ID as the only
argument to use an existing sandbox with its current lifetime.
Boat usage and Claude requests count against your accounts.

1. The script copies Backmux to the sandbox, installs the Claude ACP adapter
   and checks Claude sign-in. If prompted, press Ctrl-Space then a to
   authorize sign-in. Complete it in the browser.
2. Ask Claude in the new pane to run `hostname` and check its public IP.
   Compare the hostname with the one the script printed. The IP identifies
   the outbound connection and may be shared.
3. When Claude finishes, return to the script pane. Press Enter to send a
   second prompt and disconnect SSH. Leave the agent pane open.
4. Wait a few seconds and press Enter to reconnect. The script checks the
   Claude PID and start time, broker PID and ACP session. It looks for the
   reply code in remote ACP events and reconstructs a frame from the local
   recording. Comparing the UTC timestamps assumes both clocks agree.
5. Press Enter to open playback. Press End, then `?` to rewind at 8×.
   Press `.` repeatedly to advance faster. Space pauses and Esc exits.

The helper suspends the local relay and closes its SSH connection.
It resumes that relay on reconnect or Ctrl-C. Replacing the relay can
split the recording. The remote holder records the interface while offline.
The ACP event log stays on Boat. The terminal recording stays here.

Use `backmux manager play <id>` to replay later and `backmux end <id>`
to end the demo process. Both commands take the local ID printed by the script.
The Boat sandbox and the saved remote registration have separate lifetimes.

## How a machine runs the process

The first launch on a machine runs one shell command there over the
machine's command. The command prints `uname -s` and `uname -m`, and the
protocol of a `backmux` on the machine's `PATH`
(`backmux remote serve --protocol`). Backmux keeps the answer in
`~/.cache/backmux/remotes/NAME`, with the command it used, and asks again
when the command changes (`src/runtime/remote_probe.c`). It keeps an answer
only when the script ran there. A launch probe with no system reply and exit status 255 stops the launch. A command that fails in another
way, such as a client that is not logged in, gets a plain ssh session, and
the next launch asks again.

An explicit `remote check` or `remote link` discards the cached answer and runs a fresh check.
The command must exit successfully and return system information within 30 seconds.
A link also requires a matching Backmux protocol.

| The machine | How the process runs |
| --- | --- |
| Linux or macOS on x86_64 or aarch64 | Under the shim, a program that Backmux copies there. |
| Backmux installed, protocol 1 | Under the shim, as above. An installed peer is not built yet. |
| Any other system | As a plain ssh session: a terminal here runs the machine's command. |

Each `backmux` binary embeds the shims it can copy (`src/runtime/remote_builds.c`).
A system without an embedded shim gets a plain ssh session.

In every case the record keeps the command as the person gave it, and
`recipe.host` names the machine. The broker runs the transport instead,
from `exec_argv` in the start options (`include/backmux/runtime.h`). A
relaunch (`start`, `restart`, `recall`) therefore goes through `--host`
again and checks the machine again. The terminal state is not observed for
such a record (`src/store/term_state.c`, `src/runtime/restore.c`): the
program in the terminal here is the transport, not the process.

## The shim

The processes, from this machine to the remote one:

1. The broker here runs the relay as its program, with its own recorder
   off: `backmux remote relay [--fresh] [--env-names A,B] NAME --
   COMMAND...` (`src/runtime/shim_relay.c`). `--fresh` comes from
   `backmux restart`.
2. The relay starts the transport: the machine's command with one more
   word, a shell command that runs the shim. The transport runs in a
   session of its own, so the signals that end the relay's process group
   do not cut the connection first. For the same reason, ssh cannot ask for
   a password there.
3. On the machine, the link (`src/shim/main.c`) prints `BACKMUX-SHIM 3`,
   reads the relay's hello, and connects to the holder's socket. When no
   holder runs, the link starts one if the hello asks to start the
   process. Otherwise it answers that no process runs there. Then it
   copies bytes both ways.
4. The holder (`src/shim/holder.c`) runs in a session of its own and owns
   the process's terminal, a screen model, the recorder, and the spool log.
   It outlives lost connections.

The files on the machine:

| Path | Contents |
| --- | --- |
| `~/.cache/backmux/remote/<hash>/backmux-shim` | The shim. `<hash>` is the first 12 hex digits of the SHA-256 of its compressed bytes, so a machine runs only the shim that this build speaks with. A copy removes the other hash folders. |
| `~/.cache/backmux/remote/spool/<ID>/sock` | The holder's socket. `<ID>` is the Backmux ID. |
| `~/.cache/backmux/remote/spool/<ID>/log.<offset>` | Spool log segments of whole records, about 4 MiB each, named by the offset of their first byte in 16 hex digits. |
| `~/.cache/backmux/remote/spool/<ID>/rec.th5*`, `rec.<n>.th5*` | The screens, recorded in libth's spool mode: the header, the open chunk (`.tail`), closed chunks (`.chunk-<start>`), and the end time (`.end`). Each new recording run (below) has a file of its own. |

The holder deletes the folder after the relay acknowledges the whole log,
including the exit status. It deletes the folder before it closes the
connection, so a relay that starts the process again after the old relay
exited finds no folder and starts a new holder.

When the link finds a folder whose holder no longer answers, the machine
restarted or the holder was killed. The process's exit status is then
unknown. The link clears the folder before it starts a new holder, and the
holder's first answer says that an earlier run was lost.

## The protocol

Frames carry a type byte, a channel (u32, big-endian: 0 for terminal and control
frames; `conn_id > 0` for `O`, `D`, and `C` frames), a length
(u32, big-endian), and at most 1 MiB of payload (`include/backmux/link.h`).

| Frame | Direction | Payload |
| --- | --- | --- |
| `H` hello | here to there | u8 protocol, u64 session (random for each relay process), u64 run and u64 offset (the relay's place: the holder's run it applied the log of, 0 for none, and the offset it applied to), the ID; to start the process when none runs there, also u16 columns, u16 rows, u64 earliest recording time, the environment, an empty string, and the argv |
| `S` state | there to here | the answer to each hello: u64 run (0: no process runs there), u64 first log byte kept, u8 flags: started for this hello (1), ended (2), an earlier run was lost (4) |
| `I` input | here to there | u64 offset, then input |
| `i` input acknowledged | there to here | u64: every input byte before it was taken |
| `W` window | here to there | u16 columns, u16 rows |
| `A` acknowledged | here to there | u64: every log byte before it is applied |
| `K` signal | here to there | u32 signal, sent to the process group |
| `P`, `p` | either way | ping and its answer |
| `L` log | there to here | u64 offset, then spool log bytes from it |
| `G` gone | there to here | why the process cannot be reached, as text |
| `O` tcp open | here to there (ch > 0) | u16 big-endian port (`>= 1024`) on `127.0.0.1` |
| `D` tcp data | either way (ch > 0) | raw TCP stream bytes |
| `C` tcp close | either way (ch > 0) | empty payload (EOF or connect error) |

For remote ACP agent deployment (`backmux remote agent-install NAME HARNESS`),
Backmux probes the remote machine's OS and architecture over its configured
transport command and installs the pinned harness (`claude`, `codex`, `agy`,
`opencode`, or `gemini`) in user space under
`~/.cache/backmux/agents/<harness>/` with an `acp-run` wrapper and `.version`
marker. The probe reuses an executable wrapper with a matching version.
Backmux verifies binary archives against pinned SHA-256 digests.
It stages npm packages with `--ignore-scripts` under a per-harness lock.
npm resolves transitive dependencies from the registry without a bundled lockfile.
Replacing an existing directory takes two renames. If the second fails, Backmux attempts to restore the previous directory.
After an interruption between renames, the next installation restores the missing directory from `.old` and checks its version before downloading anything.

Both installation and default sign-in accept a built-in name, its registry ID or a registered alias.
For example, `codex-acp` and `codex` select the same adapter and login command.
The adapter and the CLI that handles sign-in can be separate programs.
Pass a command after `--` to override the default login.

For remote OAuth sign-in (`backmux remote agent-auth NAME HARNESS [-- CMD...]`),
the auth client (`src/runtime/remote_agent.c`, `src/runtime/shim_oauth.c`)
scans live remote terminal output (`SHIM_REC_OUTPUT`) for `https://` URLs with
a loopback `redirect_uri` (`127.0.0.1`, `localhost`, or `[::1]`) and
unprivileged port (`1024..=65535`). Ordinary `--host` sessions do not scan
output for OAuth URLs. Valid URLs start a local loopback listener that tunnels
callbacks over `O`/`D`/`C` frames without modifying the remote shell's
environment. Invalid or unrelated URLs are ignored and never disrupt an active
relay.

The spool log holds records: a type byte, a length (u32, big-endian), and
the payload. The types are output (`o`), the recorder's archive calls
(`c`), the screens' header (`h`), open chunk (`t`), closed chunk (`k`), and
end time (`e`), the exit status (`x`), and the start of a new recording run
(`r`).

The holder is the truth about the process: a connection never ends it, and
only the holder reports how the process ended. Each holder picks a random
nonzero run. A run in the hello other than the holder's means the relay's
place belongs to an earlier holder; the holder then sends its log from the
first byte it kept.

## Delivery through lost connections

The holder sends the log from the oldest unacknowledged byte, 256 KiB to a
frame, while less than 1 MiB waits to be sent. The relay applies whole
records and acknowledges them once a second, or sooner when 1 MiB was
applied since the last acknowledgment. The holder deletes a segment once
the acknowledgment covers it.

Before each acknowledgment, the relay calls `fsync` on the output log, the
archive, and the screens, then on its place, `<ID>.place`. The archive and
the screens are therefore on this machine's disk before the holder deletes
their records. Output passes through the broker's terminal to the log, so
output that is still on that way is not (see Known gaps). Between
acknowledgments, the relay writes its place after each frame it applies,
without `fsync`. A relay that is killed thus leaves the place it reached.

After a lost connection, the relay connects again after 1 s, doubling to
10 s. An end or kill makes it try at once. Its hello carries its place, and
the holder sends again from the start of the oldest segment it kept. The
relay skips the bytes it already has. A connection with no frame for 45 s
counts as lost; the relay pings every 15 s.

A relay started later, after this machine lost the old relay, reads the
place and goes on with the same process. Output that the old relay did not
apply arrives whole. When the old relay was killed while it applied a
frame, the part of that frame it applied appears twice.

Input works the same way in the other direction. The relay keeps input
until the holder acknowledges it, up to 1 MiB, and sends it again after a
reconnection. The holder skips input it took before. Past 1 MiB of
unacknowledged input, the relay drops new input, because the process is
not reading.

When three connections fail before any reaches the shim, the relay gives
up. With no place kept, the relay exits with status 1, and the reason is
the last line on its screen. With a place kept, a process may still run
there, and the record shows Lost.

## Protocol streams

Todo's local ACP broker and tracker each use a separate relay with a
random stream ID. The internal `remote relay --stream` mode requests
a zero-by-zero window in the hello. The holder uses a socket pair so
terminal echo and line editing cannot change JSON. Standard error travels
in its own spool records (`s`). The broker keeps the ACP transcript.
These streams have no terminal recording.

The live relay keeps its delivery position in memory and acknowledges
whole records after delivery. When its input queue fills, it pauses reads.
After an SSH outage, the relay asks for the same holder, resumes from the
last delivered record and resends unacknowledged input. The holder skips
bytes it already accepted. Replacing the relay loses that in-memory position.

Run `tests/todo_reconnect.py` with the test binary to interrupt both
connections during an ACP turn. The default test uses a local transport.
To exercise SSH, use a loopback account that shares the test directory
and supports noninteractive login.

```sh
BACKMUX_TEST_BIN=./backmux-test BACKMUX_TEST_LOOPBACK_SSH='["ssh","-T","localhost"]' python3 tests/todo_reconnect.py
```

## The recording

The holder records the process with Backmux's own recorder
(`src/console/record.c`), so the recording has the process's own times.
The archive writer is libth's call log (libth SPEC.md A22): each call goes
into the spool log, and the relay replays the calls on `<ID>.thst` with
`th_calls_apply`. The screens are recorded in libth's spool mode (A21). The
relay copies the open chunk to `<ID>.th5.tail` and puts each closed chunk
into `<ID>.th5` with `th_rec_rx_chunk`, which compresses it here
(`src/runtime/shim_apply.c`).

The hello's earliest recording time is the later of the archive's last
moment and the screens' end time. A relaunch therefore records after
everything that the files already hold, as a relaunch here does.

The replay maps the call log's ids to the archive writer's ids in the
relay's memory, so a new relay cannot go on with calls that an old relay
began. A hello with a new session therefore makes the holder end its
recording run, write an `r` record, and start another run. The new relay
skips calls until that record. The archive thus has a break between the old
relay's place and the reconnection: the output log and the screens have
that stretch, and the archive does not. The new run starts no earlier than
the latest time that the old run recorded, because the recorder's times
can be ahead of the wall clock after the wall clock is set back.

The broker here answers the program's terminal queries, because it shows
the terminal. The holder discards its own screen's answers, so the program
does not get each answer twice.

## Ending and relaunching

The relay exits with the exit status that the shim reports. A relay that
started nothing exits with status 1. When the relay cannot learn the exit
status of a process it started or reconnected to, it kills itself with
SIGKILL. The broker
stamps a relay that died by a signal as `lost` (`BACKMUX_STATUS_LOST`), and
`ps` shows Lost. A broker that died without a stamp, as in a power cut,
leaves a remote record with no exit code, which also shows Lost
(`src/runtime/state.c`).

- The process exits: the exit record carries the wait status, the relay
  exits with the same code, and its last acknowledgment lets the holder
  delete the folder. The relay deletes its place.
- `backmux end`: the broker sends SIGUSR1 to the relay, which sends SIGHUP
  there. A process that still runs 5 s later gets SIGKILL from the relay.
  `backmux end` itself sends SIGKILL after 5 s. `backmux kill -s TERM`
  works the same way with SIGTERM. SIGINT is passed on without ending
  anything.
- `backmux kill`: the broker sends SIGUSR2 to the relay, which sends
  SIGKILL there.
- The machine cannot be reached: the relay keeps the signal and sends it
  after the next hello. `kill` waits 5 s for the exit status; `end` waits
  5 s, sends SIGKILL, and waits 5 s more. Each then reports that the
  signal is pending, and exits with status 4. A second SIGUSR2 while the
  relay is not connected makes it give up: the record shows Lost, and the
  place stays for a later relay.
- The terminal here closes (SIGHUP to the relay): the relay keeps its place
  and dies by SIGKILL, and the process there runs on.
- The relay is killed here: the record shows Lost. `backmux start`
  reconnects to the process, and prints that it was still running.
- The process ended while no relay was connected: the next relay applies
  the log to its exit record, prints the earlier exit status, and starts
  the command again. When the place says the old relay already applied the
  exit record, the relay takes the status from the place.
- `backmux restart` passes `--fresh`. The relay first asks for no new
  process. When a process still runs there, the relay ends it with SIGHUP,
  collects its exit status, and then starts the command again.
- A relay that was connected to the process reconnects and finds no
  holder: the machine restarted, or the shim's holder was stopped. The
  relay prints that, and the record shows Lost.
- A relay that starts with a place finds the folder with no holder: the
  link starts the command again, and the relay prints that the earlier
  process ended with its holder.

## Signing in

A connection that runs in a session of its own has no terminal for ssh to
ask for a password on: the link, the relay, copying the shim, attached
streams, file reads, and the system check of `remote check` and
`remote link`. For a command whose first word is `ssh`, `transport_start`
passes `-o BatchMode=yes` to these connections
(`src/runtime/remote_connect.c`), so ssh fails at once with its reason.
When that reason is `Permission denied`, `Too many authentication
failures`, or `Host key verification failed`, Backmux reports that the
machine needs sign-in (`src/runtime/remote_signin.c`):

- `remote check` and `remote link` exit 1 with ssh's line; the link is not
  saved.
- A link that was saved keeps trying, and its state is `needs sign-in`:
  `remote ls` shows it, and the Remotes tab's State column shows Sign-in.
- Copying the shim at a launch fails with the same reason.

The system check at a launch (`--host`) still runs in the caller's
terminal, where ssh can ask for a password, as does a plain ssh session.
Other commands, such as `boat ssh ID --`, are run as they are.
`tests/test_remote_signin.sh` checks this with a stand-in for ssh.

## Plain ssh sessions

For a machine without a shim, the broker runs the machine's command with
`-t` after `ssh` and the person's command quoted for `sh` as one more word
(`start_plain` in `src/runtime/start_remote.c`). Without a program, the
command runs alone and opens the login shell there. The broker records the
terminal as any other, and ssh can ask for a password in it.

## Agent sessions

For an agent already running under an ACP broker on a linked machine,
press `Ctrl-Space c` and select `name@machine` to send a message.
Press `Ctrl-Space r`, select the same broker and press Enter to open its
interface. Backmux creates a terminal client on the remote machine and
shows its screen here. Closing that client leaves the broker running.

To run a local broker with a remote harness, use
`backmux acp --serve --host NAME --agent HARNESS`. The broker uses the
saved transport for NAME. Without a saved transport it uses SSH.
Use `--cwd /path` to specify a directory on the remote machine.

## Building the shims

Backmux checks the protocol banner in each compressed shim before embedding
it. If the check fails, rebuild the named target on its operating system
and copy the resulting file to `remote-builds/` before running `make`.

`make` builds `backmux-shim` with the build's compiler and embeds it as
`gen/shim/<os>-<arch>.gz`, named by the compiler's target
(`$(CC) -dumpmachine`). `scripts/build_remote_builds.sh` builds the other
systems into `remote-builds/`, and the next `make` embeds them; macOS shims
must be built on a Mac. With `BUILD_SHIM=0`, `make` builds no shim and
embeds `remote-builds/` alone.

A release embeds the same four shims in every binary. The release
workflow's `shims` job builds them, and each Linux and macOS build downloads
them and builds with `BUILD_SHIM=0` (`docs/CI-PARITY.md`). A release binary
for another processor, such as armhf, carries these four shims too, so a
machine of its own kind gets a plain ssh session.

Compressed sizes measured on 2026-12-07 with `RELEASE_SIZE=1`:

| Shim | Bytes |
| --- | --- |
| linux-x86_64 | 920,209 |
| linux-aarch64 | 818,893 |
| darwin-aarch64 | 447,354 |
| darwin-x86_64 | 471,715 |

## Linked machines

`backmux remote link NAME` lists a machine's processes in the Record Manager
here, and Enter attaches a running terminal once its stream is up: the
process stays on its machine, with its record there. The link runs both ways: that machine
lists this one's processes and attaches them over the link. A command's
target `name@NAME` runs the command on that machine
(`src/runtime/remote_forward.c`); on the machine that was linked, it runs
over the link. A pane whose connection drops connects again for 60
seconds, the grace period; after it, the process returns to the place it
left on its machine. `p` on another machine's row plays its recording,
and the scrollback and playback of an attached pane read that machine's
recording, only what is shown, through `backmux remote serve --files`; a
copy of the bytes that no longer change is stored in
`<store>/links/cache/NAME/`. `backmux msg name@NAME` names its sender as
`sender@machine`, and while a linked machine cannot be reached, messages
to it are held and sent when the link is up again. Chat lists the agents
of linked machines and merges their chat history by time. Linked machines
are one person: the machine that links takes the other's chat name, a
message to the person on the other machine shows as new here, and chat
opened on one machine moves from the other, with its unsent text.
`backmux remote rename NAME NEW-NAME` renames a machine, one added here
or one that links this one; the old name still reaches it. Linking
needs backmux on both machines. The design, what is
built, and where it differs are in
[Linked terminals](linked-workspaces.md), sections 8 to 12 and
"Built so far". That link is not the shim's link described above.

## Agents for an editor

`backmux acp --host NAME [--cwd DIR] -- COMMAND` is an ACP agent that an
editor starts: it runs the agent harness COMMAND on machine NAME and passes
the session's messages between them. See `backmux help acp`.

## Known gaps

- A machine with backmux installed runs the process under the shim. A peer
  that owns the process on that machine is not built; the design is in
  [Linked terminals](linked-workspaces.md).
- A machine that is gone for good leaves the record showing the process as
  running until another `end` or `kill` after the pending-signal report,
  which leaves it Lost.
- A restart of the remote machine loses the part of the run that the relay
  had not received, and the process's exit status.
- `purge lost` removes a Lost record whose process may still run there.
  Nothing then reaches that process, and its folder stays on the machine.
- After a power cut here, the output log can miss output: the output that
  was on its way through the broker's terminal at the last acknowledgment,
  and the output after it when the place written after a frame reached
  the disk and the log did not.
- A machine that needs a password passes the system check at a launch,
  where ssh can ask for it, and then fails when the shim is copied.
- While the relay connects, it does not read signals. With a machine that
  does not answer, `end` and `kill` can report a pending signal for as long
  as the machine's command takes to fail; ssh's `ConnectTimeout` bounds it.
