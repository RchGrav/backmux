# Processes on remote machines

[Docs index](index.md) | [Glossary](glossary.md) | [Help page](../src/cli/help/commands/remote.txt)

`backmux remote add NAME -- COMMAND` saves a remote machine, and
`--host NAME` starts a terminal process on it. The process record, the
output log, and the recording stay on this machine, so `ps`, `peek`, `send`,
`wait`, `end`, and the workspace treat the process as any other terminal.
This page describes how that works and where to verify it.

## How a machine runs the process

The first launch on a machine runs one shell command there over the
machine's command. The command prints `uname -s` and `uname -m`, and the
protocol of a `backmux` on the machine's `PATH`
(`backmux remote serve --protocol`). Backmux keeps the answer in
`~/.cache/backmux/remotes/NAME`, with the command it used, and asks again
when the command changes (`src/runtime/remote_probe.c`). It keeps an answer
only when the script ran there. A command that exits 255 (ssh's own
failure) or gives no answer starts nothing. A command that fails in another
way, such as a client that is not logged in, gets a plain ssh session, and
the next launch asks again.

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
   off: `backmux remote relay [--env-names A,B] NAME -- COMMAND...`
   (`src/runtime/shim_relay.c`).
2. The relay starts the transport: the machine's command with one more
   word, a shell command that runs the shim. The transport runs in a
   session of its own, so the signals that end the relay's process group
   do not cut the connection first. For the same reason, ssh cannot ask for
   a password there.
3. On the machine, the link (`src/shim/main.c`) prints `BACKMUX-SHIM 1`,
   reads the relay's hello, and connects to the holder's socket. It starts
   the holder when the hello asks to start the process and no holder runs.
   Then it copies bytes both ways.
4. The holder (`src/shim/holder.c`) runs in a session of its own and owns
   the process's terminal, a screen model, the recorder, and the spool log.
   It outlives lost connections.

The files on the machine:

| Path | Contents |
| --- | --- |
| `~/.cache/backmux/remote/<hash>/backmux-shim` | The shim. `<hash>` is the first 12 hex digits of the SHA-256 of its compressed bytes, so a machine runs only the shim that this build speaks with. A copy removes the other hash folders. |
| `~/.cache/backmux/remote/spool/<ID>/sock` | The holder's socket. `<ID>` is the Backmux ID. |
| `~/.cache/backmux/remote/spool/<ID>/log.<offset>` | Spool log segments of whole records, about 4 MiB each, named by the offset of their first byte in 16 hex digits. |
| `~/.cache/backmux/remote/spool/<ID>/rec.th5*` | The screens, recorded in libth's spool mode: the header, the open chunk (`.tail`), closed chunks (`.chunk-<start>`), and the end time (`.end`). |

The holder deletes the folder after the relay acknowledges the whole log,
including the exit status.

## The protocol

Frames carry a type byte, a channel (u32, big-endian, always 0), a length
(u32, big-endian), and at most 1 MiB of payload (`include/backmux/link.h`).

| Frame | Direction | Payload |
| --- | --- | --- |
| `H` hello | here to there | u8 protocol, u64 log offset applied, u64 token, the ID; to start the process, also u16 columns, u16 rows, u64 earliest recording time, the environment, an empty string, and the argv |
| `I` input | here to there | u64 offset, then input |
| `i` input acknowledged | there to here | u64: every input byte before it was taken |
| `W` window | here to there | u16 columns, u16 rows |
| `A` acknowledged | here to there | u64: every log byte before it is applied |
| `K` signal | here to there | u32 signal, sent to the process group |
| `P`, `p` | either way | ping and its answer |
| `L` log | there to here | u64 offset, then spool log bytes from it |
| `G` gone | there to here | why the process cannot be reached, as text |

The spool log holds records: a type byte, a length (u32, big-endian), and
the payload. The types are output (`o`), the recorder's archive calls
(`c`), the screens' header (`h`), open chunk (`t`), closed chunk (`k`), and
end time (`e`), and the exit status (`x`).

## Delivery through lost connections

The holder sends the log from the oldest unacknowledged byte, 256 KiB to a
frame, while less than 1 MiB waits to be sent. The relay applies whole
records and acknowledges at most every 200 ms or 64 KiB. The holder deletes
a segment once the acknowledgment covers it.

After a lost connection, the relay connects again after 1 s, doubling to
10 s. Its hello carries the offset it applied, and the holder sends again
from the start of the oldest segment it kept. The relay skips the bytes it
already has. A connection with no frame for 45 s counts as lost; the relay
pings every 15 s.

Input works the same way in the other direction. The relay keeps input
until the holder acknowledges it, up to 1 MiB, and sends it again after a
reconnection. The holder skips input it took before. Past 1 MiB of
unacknowledged input, the relay drops new input, because the process is
not reading.

At the first start, three failed connections end the process here. The
reason is the last line on its screen.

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

The broker here answers the program's terminal queries, because it shows
the terminal. The holder discards its own screen's answers, so the program
does not get each answer twice.

## Ending and relaunching

- The process exits: the exit record carries the wait status, the relay
  exits with the same code, and its last acknowledgment lets the holder
  delete the folder.
- `backmux end` sends SIGHUP to the relay, which passes it on. When the
  process still runs 5 s later, the relay sends SIGKILL there, and exits
  3 s after that if no exit status arrives. SIGINT and SIGQUIT are passed
  on without ending anything.
- `backmux kill` ends the relay at once, and the process there keeps
  running. The next relaunch ends it: the new relay's hello carries a new
  token, and a holder started by another token ends its process (SIGHUP,
  then SIGKILL after 2 s) and removes its folder. The relay then connects
  again and starts the command. Output that the old relay did not receive
  is lost.

## Plain ssh sessions

For a machine without a shim, the broker runs the machine's command with
`-t` after `ssh` and the person's command quoted for `sh` as one more word
(`start_plain` in `src/runtime/start_remote.c`). Without a program, the
command runs alone and opens the login shell there. The broker records the
terminal as any other, and ssh can ask for a password in it.

## Building the shims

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

## Known gaps

- A machine with backmux installed runs the process under the shim. A peer
  that owns the process on that machine is not built.
- After `backmux kill`, the process there runs until the next relaunch.
- The relay does not keep its place in the spool log across its own
  restart. A relaunch therefore ends a process that is still running there,
  instead of reconnecting to it.
