# Screens: screenshot, send, wait, resize, msg

[Docs index](index.md) | [Repository README](../README.md) | Related: [Console](console.md), [Implementation invariants](SPEC.md)

A terminal process runs on a PTY owned by its **console broker**. The
broker writes every output byte to the process's log, and also feeds it to a
headless terminal — vendored [libvterm](../third_party/libvterm/) 0.3.3 —
which tracks the modeled screen cells, colors, attributes, cursor, and
program input modes. Pipe-input processes also feed their output to a
headless screen, with line feeds translated for display.

## Layers

| Code | Role |
| --- | --- |
| `src/screen/screen.c` | The terminal wrapper: feed, resize, snapshot, mode-aware key/paste/mouse encoding, plain text, repaint. Depends on core only. |
| `src/screen/snapshot_format.c` | The HSNAP3 snapshot format. |
| `src/screen/marks.c` | The process's table of combining characters, which cells name by an ID. |
| `src/screen/lines.c` | Box-drawing lines on a grid of cells: each cell keeps a light or heavy weight per arm and is drawn as the one piece with those arms, so crossing lines join. The terminal's map panels use it. |
| `src/screen/render.c` | Snapshot to PNG: 8x16 cells (GNU Unifont subset, Noto Emoji subset for wide emoji, procedural box drawing/blocks/Braille), ruler, cursor ring, mouse reticle, footer, and a small fixed-Huffman deflate encoder. |
| `src/console/broker.c` | Owns the PTY, one attach client, up to 64 control clients, queued messages and the final screen. It rejects excess requests with `error busy` before reading input and signals capacity by updating the socket or FIFO timestamps when a slot opens. |
| `src/console/mux.c`, `compose.c`, `chat.c` | The attach-client pane compositor, interactive help, and chat window ([shell.md](shell.md)). |
| `src/console/control.c` | Sends requests and reads broker replies. |
| `src/runtime/terminal_adapter.c` | After a connection refusal or a busy reply, CLI screen commands watch for capacity or process exit for up to 10 seconds. They check the execution again before retrying. A lost acknowledgement never causes an automatic resend. |
| `src/runtime/screen_cmds.c` | `backmux screenshot / send / wait / resize / msg`. |
| `src/runtime/inbox.c`, `src/store/inbox.c` | Outside sender identity, inbox history, `inbox --wait`, `monitor`, and reply waits. |

## The control protocol

Every connection to a process's socket starts undecided. A client that sends
the eight-byte signature `68 6f 6c 64 63 74 6c 31` is a **control client**.
It sends one request as a big-endian u32 length plus text and receives one
reply in the same format. Other clients use framed attach or raw passthrough.
A connection that sends nothing within 250 ms becomes a
raw attach, so output-only clients still see the screen. Over the FIFO
transport ([console.md](console.md)) the introduction's kind byte decides
instead, and a control client sends no magic.

This table is the protocol:

```text
peek [alt=1]                 -> ok\n + HSNAP3 snapshot (alt=1: last full-screen frame)
send\n text <hex> | paste <hex> | key <name> | mouse <action> <btn> <row> <col>
                             -> ok seq=N [mouse=off] [mouse=clamped]
resize rows=R cols=C         -> ok rows=R cols=C
wait [idle=MS] [since=SEQ] [match=<hex>] [regex=1] [exit=1] [timeout=MS]
                             -> ok reason=idle|match seq=N
                              | ok|ended reason=exit seq=N exit_code=C
                              | timeout seq=N
msg [from=<hex>] [submit=0]\n<hex text>
                             -> ok delivered id=<6 hex>
signal sig=N                 -> ok   (TERM, KILL, INT or HUP, to the program's process group)
nested keys=<hex>            -> no reply; held open while a nested attach client lives (console.md)
```

Errors are one line, `error <why>`: for example `error busy`, `error the
process has ended`, `error rate limit: 20 messages a minute to one process`,
`error too many undelivered messages`. When the program exits, a `wait` that asked
for the exit (`exit=1`, or no condition at all) replies `ok`; any other
replies `ended`. A `timeout` of 0 or none means no deadline.

`seq` is the count of output bytes the broker has seen; `backmux send --seq`
prints it and `backmux wait --since SEQ` requires output beyond it, which
closes the send-then-wait race. `--idle` holds once the program has drawn
something and then stayed quiet for the given time; silence before the first
output never counts. Without `--since`, silence counts from the later of the
wait's start and the last output, so a reply to input sent just before the
wait is still awaited.

### Final screens

After a terminal program exits, its broker drains the remaining output before recording the exit status.
A process exit event can arrive before the broker saves the final screen.
In that interval, `wait` and `screenshot` watch the process record and broker for up to two seconds.
A shorter `wait --timeout` still applies.
The sequence check for `wait --since` applies to the saved screen too.

A relaunch replaces the process record and clears the previous normal and alternate screens under the same store lock.
A reader checks the execution ID before using a saved screen.
Use the Record Manager to view earlier recordings.

## The size a process starts at

Sizes are `COLS ROWS` in character cells everywhere — `--size`, `backmux config
set detach-size`, `backmux resize` — parsed by one function
(`backmux_parse_term_size`: two words, or `COLSxROWS`) with one set of bounds
(1 to 1000 each). Zero, negative, non-numeric, incomplete, and out-of-range
sizes are refused before anything is started or saved.

The launcher resolves a terminal process's first size, in this order:

1. `--size COLS ROWS` (recall reuses the recorded explicit size; an explicit
   size on the target shorthand overrides it);
2. for a detached launch (`-dt`, `-dwt`) only, the saved default
   (`backmux config set detach-size`, kept in `~/.config/backmux/config`);
3. the invoking terminal's size, when stdin or stdout is a terminal that
   reports a usable one;
4. 80 columns by 24 rows.

The broker opens the PTY and creates the headless screen at that size before
it forks the program, so a TUI that asks for its dimensions the moment it
starts gets the right answer. `--size` is where the process starts, not a lock:
`backmux resize`, and an attached terminal's window, change it afterwards.
When a pane changes width, the primary screen rewraps soft-wrapped lines
and keeps explicit line breaks. The broker temporarily retains rows that
move above the pane during a resize so they can return when the pane grows.
Clearing the primary screen discards those rows. The alternate screen
keeps a fixed grid.
`--size` requires a terminal mode: `call`, `agent`, `detach`, `shell`, a
bare terminal launch, or explicit `-t`. It does not turn a plain `-d` process into a terminal.
A saved default never touches a process that is already
running, and a saved value that no longer reads as a size is not guessed at:
the launch stops and says how to set or clear it.

## Query replies and attached terminals

Programs can query terminal state, such as cursor position or device
attributes. With no attach client, the broker's headless terminal answers.
With an ordinary interactive attach, the person's terminal answers and the
broker discards its own replies to avoid duplicates.

A framed client can send `N` (`CONSOLE_FRAME_NO_TERMINAL`) to request that
the headless terminal continue answering. Backmux sends this for a
noninteractive attach and for compositor panes. A raw client such as
`socat` does not send it; while that client is attached, a program can wait
indefinitely for a terminal reply. Stored broker-chat mode also uses the
headless terminal's replies. A normal interactive reattach repaints the
current screen rather than replaying the entire output log.

## HSNAP3

The snapshot format, little-endian: magic `HSNAP3\0\0`; u16 rows, cols,
cursor row, cursor col; a mode byte (cursor visible, alternate screen,
application cursor keys, application keypad, bracketed paste, focus
reporting, SGR mouse) and the mouse tracking mode; the broker's metadata
(u64 output counter, u32 idle ms, flags for running / has exit code / has
mouse / size set by resize, i32 exit code, u16 last mouse row and col); a
u16-length title; then rows x cols cells. Each cell is a u32 base character
(0 = blank), u8 width (1, 2, or 0 for the right half of a wide character),
u8 attributes, u8 color flags (default, or chosen from the palette), RGB
foreground, RGB background, and u8 foreground and background palette
index. Then come a u8 count of the cell's combining characters (at most 30)
and each as a u32. A cell with no combining characters takes 16 bytes.
The RGB is the screen's own color with reverse video not applied. A
repaint on a person's terminal sends a palette color as its index, so that
terminal draws it in its own colors. Backmux reads only HSNAP3: a screen
saved in an earlier format is refused as malformed.

### Combining characters

A cell holds its base character and up to 30 combining characters after
it: accents and other combining marks, variation selectors, and joiners.
Thirty is the most that the Unicode Stream-Safe Text Format (UAX #15)
allows in a row. The terminal drops combining characters past the 30th.
Character widths and the set of combining characters follow Unicode 18.0.0
([third_party/libvterm/README.md](../third_party/libvterm/README.md)).

A cell does not hold its combining characters itself. It holds an ID in a
table that stores each distinct sequence once. Why: almost no cell has
combining characters, and room for 30 in every cell would multiply the
memory of every screen. libvterm keeps one table for each screen and
rebuilds it from the cells on the screen when it fills. Backmux keeps one
table for each process (`src/screen/marks.c`), because snapshots, compositor
frames and saved screens copy cells freely. That table is never rebuilt:
past about four million characters of distinct sequences, Backmux's copies
of new sequences lose their combining characters. The program's screen in
libvterm keeps them.

When no more output can come, the broker writes the final snapshot to
`<id>.screen` beside `<id>.log`. It rewrites it once the program is reaped,
so the file records the exit. `backmux screenshot` reads it for ended processes, and
purge removes it with `<id>.altscreen` and `<id>.msgs`.

`backmux screenshot <target> --image FILE` saves a private PNG with owner-only permissions.
Backmux renders a temporary file in the destination directory before replacing a regular file.
An unsuccessful capture leaves the previous file intact. Other hard links keep their original contents.
Use a writable directory and a destination that is not a symbolic link.
Use `--image -` for standard output. Named pipes and character devices receive the PNG directly.

Full-screen programs draw on the alternate screen and switch back when they
exit, which leaves the normal screen showing none of what they displayed.
The terminal parser signals each switch back to the primary screen.
The broker saves the outgoing frame before switching buffers, including when a control sequence spans several reads.
`backmux screenshot --last-alt` reads the most recent frame.
When the process exits, the broker saves it in `<id>.altscreen`.

## Messages between processes

New terminal and pipe-input processes receive message text as program
input. The `agent` setting adds a sender and reply-command header. Chat
uses the person's separate inbox identity; see [shell.md](shell.md).
The retained broker-chat mode of older records is a separate path.

`backmux msg` hands text to the *receiver's* broker, which types it in at
once, without waiting for a quiet screen. The receiving harness decides
whether input received while busy is queued, handled immediately, or ignored;
Backmux does not track its tasks. Two things can hold a message
back. A sender whose process has no record yet gets up to 2 s, because a process
that messages the instant it starts can beat its own record, and the
header's name comes from that record. And
messages go in oldest first, one per broker pass, with at most 16 pending.

Message sanitization removes control characters other than newline and
tab, including C0 controls, DEL, and C1 controls. An escape
sequence (CSI, OSC, DCS and the other string forms) is removed whole, not just
its first byte, so `\e[31mRED` arrives as `RED` rather than `[31mRED`. The text goes
in as a bracketed paste when the program enabled mode 2004. Otherwise
newlines and carriage returns become spaces, before delivery.
Enter follows, unless `--no-enter` was given (`submit=0`).

A command with `BACKMUX_ID` (or `--as`) is sent from the pane it runs in: a
pane's program or broker is one of its ancestors. Outside every pane, it is
sent from the one pane whose program is
connected over a Unix socket to one of the command's ancestors, so a command
that an agent's app server runs for one of its panes is sent from that pane
even though the server passes on the first pane's `BACKMUX_ID`; with several,
`msg` refuses and `--as PANE` picks one (`src/runtime/msg_sender.c`, Linux
`sock_diag`; where the connections cannot be read, `--as` names any running
pane). Otherwise `BACKMUX_ID`, else `BACKMUX_NAME`; only an id or a
process name is taken (anything else could break the header or a `.msgs`
line). The receiver looks that process up and shows its name as the record has it
now, so a renamed process is shown, and answered, by its new name. When `agent` is enabled, the header precedes the text:

```text
[msg from NAME to RECEIVER; reply: backmux msg --as RECEIVER NAME "..."]
```

A sender outside any process (`BACKMUX_ID` and `BACKMUX_NAME` unset) is given a
name of its own, made like a process's from its harness process (the first
process above backmux that is not a shell or a wrapper), and an inbox under
that name in `<store>/inbox/`. It sends that name with `op=1`; the receiver
shows it in the same header, and `backmux msg NAME` from anywhere appends to
the inbox instead of reaching a broker. `backmux inbox` reads retained
history and marks it read; `inbox --wait` returns one unread message.
`backmux monitor` follows unread and new messages, flushing each to stdout;
`inbox --monitor` remains an equivalent spelling. These readers share an
unread position, rather than independent subscriptions. Use an explicit
inbox name when reading from a different harness or terminal.

`backmux msg ... --wait-reply` records the inbox end before sending, then
waits for the first newer message from any sender. It does not correlate
messages with requests. The name expires after an hour without use;
individual messages expire one hour after delivery. The inbox supplies a
reply destination without requiring a managed input console. If no sender
name can be resolved, agent-formatted delivery uses
`[msg from outside backmux]`.

Inbox identity lookup and creation share the process-name lock, so parallel
first sends use one inbox and an active inbox name cannot also be allocated
to a process in the same store. Existing records are not renamed automatically.

The header provides a reply address, not authenticated proof of sender
identity. Console access checks admit root, the process owner, and the
authorized invoking sudo user. A process with equivalent access can type
the same text through `send`.

In a busy Antigravity CLI terminal, Enter queues a message for the next turn.
Alt+M sends the whole queue during the current turn. After submitting a message,
the terminal broker watches screen updates for up to two seconds. It sends
Alt+M once if the active composer is empty and a newly added queue preview
matches the submitted header. The shortcut sends all queued items, including
anything the user queued earlier. The broker recognizes clipped previews
ending in `...` or `…`, ignores blank and Braille spinner rows immediately
above the composer, and accepts task, swarm and goal footers. The foreground
program must still be Antigravity. Other input cancels the check. A draft
or an unrecognized prompt keeps the normal queue timing. This shortcut does not apply to `--no-enter`
or to ACP sessions.

Each delivered message is appended to `<id>.msgs` as `ID UNIXTIME FROMCALL
SENDER HEXTEXT` (FROMCALL is 1 when the sender is a managed process).
`backmux msg --received` reads it: the process's message history. Delivery is
capped at 20 messages a minute per receiver, counted when a request is
accepted. This slows message loops; it does not establish task completion
or guarantee a conversation will end. Outside inbox delivery has no such
rate limit.
