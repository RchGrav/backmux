# Linked workspaces: the primary, shared zones, and other machines

**Status: design agreed with the owner on 2026-12-07; the four steps of
section 14 are built (see "Built so far").** The owner's decisions are
stated as rules. Lines marked **(filled in)** are details the owner did not
state; check those first. On 2026-12-07, Gemini 4 Carbon reviewed the
design against the code in three rounds, and its findings are part of this
version. Section 15 lists the questions and the owner's decisions.

## Built so far

Step 1 of section 14 is built, with the differences listed below. Step 2
is partly built:

- `backmux mcp` (section 13, rule 5): `src/cli/mcp.c`. Its tools are the
  CLI's commands except `attach`, `shell`, `manager`, and `top`, which need
  a terminal. A call runs the command in a child process and returns its
  output and exit code. `backmux mcp` does not join the bus yet
  (section 13, rule 4): its commands reach the workspaces as the CLI's do.

Step 1:

- The bus (section 4, rules 1 to 3, 6, 7, 10, and 12): `src/console/bus.c`.
  The lock is `<store>/bus/lock`, which holds the primary's process ID;
  the socket is `<store>/bus/sock`.
- One map (sections 5 and 6): `src/console/mux_share.c` and
  `src/console/mux_share_hold.c`. Places changed together travel as one
  `set` line, applied as one change.
- The checks of changes (section 4, rules 8 and 9; section 6, rule 3):
  `src/console/mux_share_map.c`. Each change carries a request number and
  the number of the last change its workspace had seen. The primary
  refuses a change to a place or a pane that another workspace changed
  after that, and sends the sender the places as they are. After a
  handover, each workspace sends again the requests that were not
  answered; the new primary acknowledges those it had applied.
- The view of each workspace (section 6, rule 4): a change from another
  workspace never moves it to another zone. After a handover, each
  workspace keeps its zone; the new primary frees the zone of a workspace
  that no longer runs.
- The bus version (section 4): the hello carries `v=2`. The primary
  answers another version, or none, with `version 2` and ignores that
  connection. The workspace then keeps a map of its own and says that the
  backmux versions differ. Why: a workspace of a newer build once waited
  for a map that an older primary never sent, and then acted as the
  machine's first workspace.
- Layouts (section 5, rule 11): a layout holds one zone, by pane name,
  with the ID of a saved process, and loads into the zone in view. A load
  takes running processes and never starts a second copy
  (`src/console/mux_layouts.c`, `src/console/mux_layout_member.c`).
- Panes that no workspace holds (section 5, rule 7): once a second, the
  primary removes the pane of a process that has ended, by its record, as
  the Record Manager tells them apart. `backmux attach` tells the primary
  (`attached id=ID`, one line on the bus with no hello), which removes the
  pane from the map.

Where the build differs from the rules, to be settled:

- A workspace keeps its connections to the panes it holds until another
  workspace shows their zone. Section 5, rules 4 and 5, say that it closes
  them when it leaves the zone. Why: one workspace then works exactly as
  before, with no reconnecting at each change of zone.
- When every zone is in use, a new workspace keeps a map of its own instead
  of being refused (section 5, rule 8).
- A plain attach becomes a workspace at its first Ctrl-Space key, not at
  its second pane (section 5, rule 9). It takes an empty zone that no
  workspace shows after it detaches from its process, not before.
- A new `backmux shell` takes an empty zone that no workspace shows. When
  there is none, it does not take a zone that holds panes (section 5,
  rule 8).
- The H or V of a window (`wide` lines) is not checked: the last change
  applies.
- `backmux swap`, labels, and layouts still travel in the request files of
  section 3, rule 3. From outside every workspace, they go to the primary's
  files, and a label without a zone is not resolved there (section 6,
  rule 5). A pane list marks the panes connected in its own terminal with
  `here`.

Step 3 (linking machines) is partly built:

- The link (section 8, rules 2, 3, 5, and 6): `backmux remote link NAME`
  and `backmux remote unlink NAME` (`src/runtime/remote_cmd.c`). Linking
  needs a backmux there that answers remote protocol 5. The link is a
  process of its own, `backmux remote _link NAME`
  (`src/runtime/linked_machines.c`), as section 9, rule 5, says. It runs
  `backmux remote serve --link HOST` on the machine over its command. Each
  side sends its process records whenever they change, with its store's
  own ID (`<store>/links/self`), and keeps the other's in
  `<store>/links/NAME.list`, with the process ID of the process that keeps
  it; a list whose keeper is gone is not read. NAME is the remote
  machine's name here, or on the machine that was linked, the name of the
  machine that linked it (section 11, rule 3). Two lists with one ID are
  one machine linked from both sides, and the Record Manager reads the one
  under a remote machine's name, so each process is listed once. The link
  connects again 5 seconds after the connection ends. A workspace starts
  it when it is not running, and a lock in `<store>/links/NAME.lock` keeps
  one per machine. Each list line names the agent harness that runs in the
  process, if one does. Each side also sends `you NAME`, the other
  machine's name here, which the other keeps in `<store>/links/NAME.as`.
  The list also carries the side's saved layouts, a `y NAME LINE` line for
  each line of each one (`src/runtime/linked_layouts.c`).
- The Record Manager (section 8, rules 7 and 9; section 11, rule 4): the
  Running, Ended, and Saved tabs list the other machine's processes, with
  the machine's name in the State column and the command in the details
  line (`src/console/mux_links.c`). Enter attaches a running terminal; on
  an ended one it says to launch it there, and that `p` plays its
  recording. The keys that change a record do not act on those rows. The
  filter matches `name@machine`.
- Names and colors (section 11, rules 1, 2, and 6): the name bar and the
  Record Manager show `name@machine`, with the machine's name in its color
  beside it. The color comes from the machine's place in the list of
  remote machines, from a palette of eight (`mux_links_style`).
- Targets (section 11, rule 2; section 12, rule 7): a command whose target
  is `name@machine` runs on that machine, over its command
  (`src/runtime/remote_forward.c`), so `backmux peek build@pi` and
  `backmux attach build@pi` work. The pane's rename, save, and end use
  `ID@machine`, so they act on that machine. On the machine that was linked, which
  has no command that reaches the other, the command runs over the link
  (`src/runtime/linked_commands.c`): it asks for a stream back with
  `run TOKEN`, as a console stream does, and the other machine runs
  `backmux remote _run NAME TOKEN`. Standard output, standard error, and
  the exit status come back; standard input is not passed. `attach` and
  `top`, which need a terminal, are refused there with a pointer to the
  Record Manager.
- The console stream (section 9, rule 2): the pane's console is
  `backmux remote _console NAME ID`, which runs
  `backmux remote serve --console ID` there. Two pipes connect it to the
  pane, so it works where Unix sockets are denied. `serve --console` tells
  that machine's primary `attached id=ID`, so the pane there closes
  (section 8, rule 10). It marks the process as held in
  `<store>/links/ID.held`, with this machine's name and the address from
  `SSH_CONNECTION`, and that machine's Record Manager shows them (section 8,
  rule 8). When the stream ends, the pane here closes and says that the
  connection ended.
- The console stream back (section 8, rule 6): on the machine that was
  linked, the pane's console is also `backmux remote _console NAME ID`
  (`src/runtime/linked_streams.c`). It waits on
  `<store>/links/rev-TOKEN.sock` and asks `serve --link`, through
  `<store>/links/NAME.sock`, to send `open TOKEN ID` over the link. The
  link starts `backmux remote _reverse NAME TOKEN ID`, which connects to
  the process's broker, marks it as held, and runs
  `backmux remote serve --accept TOKEN` on the other machine over its
  command; that connects to the waiting socket.
- The attach waits for its stream (section 9, rule 4): Enter on another
  machine's terminal keeps the new pane off the map, and the bar says
  "Connecting to NAME@MACHINE." **(filled in: the notice says it; there is
  no pane until the stream is up)**. When the stream's first bytes come,
  the pane takes the place that was active at Enter, which ends an idle
  shell there (`src/console/mux_link_wait.c`). A refusal, a stream that
  ends, or 20 seconds without an answer leave the workspace as it was,
  with a notice saying why.
- Generations and the grace period (section 9, rules 1, 3, 5, and 6):
  each attach chooses a generation, 16 random hex digits, and the pane's
  console is `backmux remote _console NAME ID GEN`
  (`src/runtime/linked_relay.c`). On the process's machine,
  `<store>/links/ID.held` names the machine and generation that hold the
  process (`src/runtime/linked_held.c`). When the stream drops while the
  broker still serves it, the process stays held for the grace period,
  60 seconds **(filled in)**, and the file says `waiting`; that machine's
  Record Manager shows "waiting for it to reconnect". Here, the pane stays,
  its name bar shows RECONNECTING in place of its program and load, and
  `_console` connects again with `--resume`, sending the pane's first
  frames and size again; the broker repaints the screen. A resume is
  admitted only for the machine and generation that hold the process; a
  later attach anywhere ends the hold, and the resume is refused. When
  the grace period ends, the pane closes, the console is let go, and the
  process's primary is told `return id=ID`: the process returns to the
  place it left (`<store>/links/ID.place`, written when a workspace there
  lost it to another machine) if that place is free, and otherwise runs
  on unshown. A pane that detaches sends the console's detach, which ends
  the hold at once.
- Messages (section 12, rules 3, 4, and 7): `backmux msg name@machine`
  runs `backmux msg name` there (`src/runtime/linked_msgs.c`) with
  `BACKMUX_LINK_SENDER` set to the sender's name, this machine's host name,
  and this store's ID. There, `msg` finds the list with that ID and names
  the sender `sender@machine` with that machine's name for this one, and the
  broker accepts that form (`backmux_valid_at_machine`). `--stdin` is read
  here, and `--wait-reply` waits here. While a linked machine cannot be
  reached (its command exits with 255, or its link is down), the message
  is held in `<store>/links/MACHINE.queue/`, and later messages to that
  machine wait behind it. The link starts `backmux remote _flush MACHINE`
  once the other side's list has come, which sends them in order. On the
  machine that was linked, `<store>/links/NAME.from` marks that NAME links
  it, so messages to NAME are held too; `unlinked`, sent when the link is
  removed, deletes the mark.
- Chat (section 12, rules 2, 5, 6, and 7): chat lists the agents of linked
  machines as `name@machine` (`src/console/link_lists.c`) and sends to them
  with `backmux msg` (`src/console/chat_send.c`). Assist names this
  machine's processes with this machine's name there. The link sends each
  machine's conversation logs to the other, which keeps them in
  `<store>/links/chat-ID.log`, each line once (`src/runtime/linked_chat.c`),
  and chat merges them with its own log by time
  (`src/console/mux_chat.c`). A process there is `name@machine` in them,
  and a process here named there with this machine's name is plain.
  Opening chat in another workspace moves the unsent draft with it: the
  workspace that loses chat writes the draft and its conversation to
  `<store>/chat/<name>.draft`, and the workspace that has chat puts it
  before any text typed there (`src/console/mux_chat.c`). A draft is lost
  when its workspace ends.
- One person (section 12, rule 8): outside a list, each side of a link
  sends `person NAME` (its chat name) when the link starts and when the
  name changes, `chat taken` when a workspace there opens chat, and
  `draft WHERE NAME HEX` with the unsent text of a chat that moved
  (`src/runtime/linked_person.c`, remote protocol 6). The machine that ran
  `backmux remote link` takes the other's chat name when the link first
  starts (`<store>/links/NAME.person` keeps the other's). After that, a
  rename on either machine is followed on the other when the two had the
  same name, so the machines it links already take the name as well; a
  name taken by a process or another chat name is not followed. `chat taken`
  writes `link MACHINE` to `<store>/chat/<name>.active`, so every workspace
  here puts chat away and writes its draft, which the link sends to that
  machine, with its conversation when it is with a process on either of
  the two machines; that machine tells its other links. The link makes the
  chat name when the machine has none, keeps it in use, and writes the
  person's inbox into the conversation log once
  (`src/store/chat_log.c`), so a message to the person reaches chat on the
  other machine when no workspace runs there. A workspace shows a received
  message from another machine's log as new; the history a link sends when
  it connects is marked `h` in place of `c`, and
  `<store>/links/chat-ID.past` holds where it ends, so it is not new.
- The Remotes tab and colors (section 11, rules 5 and 6): the Record
  Manager's fifth tab lists the remote machines, then the machines that
  link this one (`src/console/mux_manager_remotes.c`). Enter lists the
  machine's processes on Running; `n` adds a machine, `l` links or unlinks
  it, `c` checks it (`backmux remote check`), `o` sets its next color, and
  `d`, pressed twice, removes it. On a machine that links this one, `r`
  renames it. Linking and checking run apart from the
  workspace, and the details line shows what they printed
  (`<store>/links/NAME.said`). A color is one of eight
  (`backmux remote color NAME [COLOR]`), kept as `color.NAME` in the
  settings; until one is set, the machine's place in the list picks it.
- The other machine's layouts (section 8, rules 11 and 12): the Layouts
  tab lists them after this machine's, as `name@machine`
  (`src/console/mux_manager_layouts.c`), and
  `backmux layout load NAME@MACHINE` loads one too. A load fills the zone
  in view with that machine's running terminals, found by the ID the
  layout gives, else by name; it attaches each here, which detaches it
  there, and starts nothing. A pane whose process is not running there is
  reported as failed. `s` and `a` do not act on another machine's layout,
  and Ctrl-Space s in a zone loaded from one asks for a new name. Saved
  here, each such pane is written as this machine's own pane of that name,
  with no ID, followed by `from PLACE MACHINE NAME [ID]`, the ID being the
  process's ID there when it is saved there. A load of that layout takes
  or starts processes here only.
- Recordings (section 10): `backmux remote serve --files ID` answers
  `s FILE` with the file's size and inode, and `r FILE OFFSET LEN` with up
  to 1 MiB of its bytes (`src/runtime/linked_files.c`). The workspace
  reads through `backmux remote _files NAME ID`, which runs it over the
  machine's command; on the machine that was linked, it asks for a stream
  back with `files TOKEN ID`, and the other machine runs
  `backmux remote _reverse NAME TOKEN ID --files`. libth reads the archive
  and the screens through read calls (`th_play_open_io`, libth amendment
  A23). The scrollback, Ctrl-Space , and `p` on the Record Manager's rows
  of that machine read only what they show, and a small read asks for up
  to 256 KiB from its offset (`src/console/link_files.c`). The stream
  connects without blocking the workspace; until it is up, the pane shows
  its live screen, and the Record Manager says "Reading the recording from
  MACHINE." A process with no recording there, such as a service, gets "No
  recording of it on MACHINE." The copy is in
  `<store>/links/cache/MACHINE/ID.thst` and `ID.th5`, with the ranges
  copied in `ID.thst.have` and `ID.th5.have`; it is used while the file's
  inode there is the same. A commit is waited for up to 2 seconds, and
  playback looks at the recording again every 2 seconds, not every 500 ms.
  Export is not offered on another machine's rows.
- This machine's name on the other machine (section 11, rule 3): its short
  host name, as the rule says, or `host`. A number is added (`-2` to
  `-9`) when a remote machine there has that name or another link uses
  it.
- `backmux NAME` typed in a pane of a linked machine's process
  (`src/runtime/linked_open.c`): NAME starts on that machine as it does in
  a pane shown there (`src/runtime/pane_open.c`), and the workspace that
  holds the pane (`<store>/links/ID.held`) opens it as a new pane:
  `backmux remote _open MACHINE ID FROM NAME` runs on the workspace's
  machine, over the link when that machine links this one (its
  `backmux remote _run` puts in its own name for this machine), or over
  its command when it is a machine added here. The workspace's request is
  `open ID FROM MACHINE NAME` (`src/console/mux_open.c`); a linked pane
  opens in a new place once its stream is up. A layout of that machine
  loads there as `layout load NAME@MACHINE`.
- Renaming a machine that links this one (section 11, rule 3):
  `backmux remote rename NAME NEW-NAME`, or `r` on its row in the Remotes
  tab **(filled in: the details follow)** (`src/runtime/linked_rename.c`).
  The new name is kept for the host name that machine sends, as
  `linked-name.HOST NEW-NAME` in the settings, so every later link uses
  it. The link's connection here ends, and the link connects again under
  the new name about 5 seconds later. Streams that are open keep running,
  because each has its own connection; a pane there of one of its
  processes takes the new name within a second. Held messages, the last
  command's output, the copies of recordings, and the color move to the
  new name. `<store>/links/OLD.renamed` names the new name, so a command,
  a message, or a resume that uses the old name still reaches the machine
  (`backmux_link_renamed` in `src/store/remotes.c`). A machine with an
  entry here (`backmux remote add`, `backmux connect`) is renamed by
  `src/runtime/remote_rename.c`: its command, color and link move, the
  records of its processes name the new name, and a link connects again
  under it; a process running there keeps running.

Where step 3 differs from the rules, to be settled:

- The link does not run between primaries (section 8, rule 1), and claims
  do not go to the primary (section 9, rules 1 and 3). The generation is
  chosen by the workspace that attaches, not numbered by the primary, and
  the held file keeps the current one. An attach is decided as a local
  one is: the broker serves the newest attach. `serve --console` holds no
  bus connection.
- With FIFO consoles, which have no bus, a process whose grace period
  ended stays unshown on its machine.
- A layout load places another machine's panes at once, before their
  streams are up (section 9, rule 4, covers the attach from the Record
  Manager).
- A held message that the machine refuses when the link is up again (no
  such process, for example) is dropped. A sender outside any process gets
  a note in its inbox. A message is held for at most an hour.
- Chat shows another machine's history from the lines its link sent: at
  most the last 256 KiB of each log when the link starts, and lines up to
  64 KiB.
- A `from` line does one thing (section 15, question 8, filled in for
  now): the Record Manager's details line for the layout names the panes
  saved from another machine. It does not offer that machine's process.
  `backmux layout list` lists only this machine's layouts.

Step 3 is built.

Step 4, `backmux acp` (section 13, rule 6), is built for a machine with an
entry here (`src/runtime/remote_acp.c`), with these choices **(filled in
for now: section 15, questions 5 and 6)**:

- Backmux is the agent that an editor starts. `--host NAME` names the
  machine, and the words after the options name the harness in its ACP
  mode. The harness runs in the home folder there, through the machine's
  command.
- The session's messages pass unchanged, except two: `initialize` offers
  none of the editor's file reads, file writes, or terminals, so the
  harness uses its own machine's; with `--cwd DIR`, `session/new` and
  `session/load` name DIR as the session's folder there.
- The session is not a process record, and its conversation is not
  recorded. It ends when the editor ends it or the harness exits.

Where step 4 differs from the rules, to be settled:

- A machine that links this one, with no entry here, cannot run a harness:
  starting a program there over the link is not built.
- `backmux acp` does not go through the primary (section 13, rule 4).

## 1. Purpose

1. The workspaces on one machine work as one. They share one map, each
   workspace shows a zone of its own, and any of them can arrange all of
   it.
2. Linked machines see each other's processes, play their recordings, and
   attach them. Attaching moves a process; nothing is shown in two places.
3. Agents reach the same functions through MCP. Editors reach agent
   harnesses on any linked machine through ACP.

## 2. Terms

Workspace, primary, and bus are built and are in the
[glossary](glossary.md). The other terms are planned. They join the glossary
when they are built.

| Term | Meaning |
| --- | --- |
| workspace | A terminal where backmux shows panes: `backmux shell`, or `backmux` alone in a terminal that is not inside a backmux process. A plain attach becomes a workspace when it opens a second pane (section 5). |
| primary | The backmux copy that holds the machine's bus socket. It shows a screen when it runs interactively, and none otherwise: an MCP or ACP adapter, or a copy started in the background on a remote machine. |
| bus | The primary's unix socket and backmux's own protocol on it. The workspaces, commands, and adapters on the machine are its clients. |
| secondary workspace | A workspace that is not the primary. |
| linked machines | Machines whose primaries are connected over the command that reaches each machine, such as `ssh user@host`. |
| claim | A request to the primary for a zone, or for a process shown on another machine. The primary grants claims one at a time. |
| generation | The number that a process's own machine gives each claim on the process. The highest number is the current claim. |
| grace period | The time after a link drops during which both machines keep the link's state and wait for it to return. |

## 3. Today

1. Each workspace runs its own compositor in its attach client
   (`backmux_mux_run`, called from `src/console/attach.c`). Each has a map
   of its own.
2. A workspace holds one attach connection for each pane on its map, also
   in zones it does not show. When a connection closes, the workspace
   removes the pane (`src/console/mux.c`).
3. Workspaces share only files. Each writes its pane list to
   `chat/mux.<pid>`. A command leaves a request in `chat/mux.<pid>.ask`
   and reads the answer from `chat/mux.<pid>.result`
   (`src/runtime/mux_cmd.c`). With several workspaces open, `backmux swap`
   must run inside one of them.
4. A process's broker serves one attach client at a time. A newer attach
   replaces the current client without stopping the program
   (`src/console/broker.c`). Attaching a process shown in another terminal
   therefore moves it.
5. Scrollback and playback read the process's recording files directly
   (`src/console/mux_scroll.c`, `mux_th.c`, `mux_play.c`). Playback opens
   at the end of the recording.
6. `backmux shell` starts its shell and the shell's broker, then attaches
   (`src/runtime/start.c`). A plain attach enters the compositor on a
   prefix key such as Ctrl-Space |, and returns to a plain attach when one
   pane remains (`src/console/attach.c`, `src/console/mux.c`).
7. Ctrl-Space x exits: every pane detaches and its process keeps running.
   A workspace starts with its own shell and loads no layout. A layout
   holds one zone and loads into the zone in view; each zone loads the
   layout last loaded or saved in it when `backmux shell` starts as the
   machine's first workspace (`src/console/mux_layouts.c`).
8. Opening chat in another terminal moves the chat window there, with its
   unsent draft ([Interactive controls](backmux.md)). The chat window writes both sides
   of the conversation to `chat/<name>.log` (`src/console/mux_chat.c`).
9. The map has 9 zones of 9 windows and holds at most 96 panes
   (`MUX_ZONES`, `MUX_MAX_WINDOWS`, `MUX_MAX_PANES` in
   `src/console/mux_map.h`).
10. A `--host` process runs under the shim, and its broker runs here
    ([Remote machines](remote.md)).

## 4. The primary and the bus

1. The first backmux copy on a machine creates the bus socket and becomes
   the primary. Later copies connect to it.
2. Any copy can be the primary: a workspace, an MCP or ACP adapter, or a
   copy started in the background. A primary that runs interactively shows
   a screen like any workspace.
3. When the primary exits, the copy that has been running longest becomes
   the primary and takes over the socket.
4. The bus is backmux's own protocol, not MCP. It carries requests and
   notices, never terminal bytes.
5. **(filled in)** Only workspaces and adapters become the primary. A
   command such as `backmux ps` or `backmux swap` uses the bus when a
   primary runs, and otherwise works as it does today.
6. **(filled in)** The primary holds a lock for as long as it runs. A
   socket whose lock is held belongs to a running primary, even one that
   has stopped answering, and stays. A socket whose lock is free is left
   from a crash, and the next primary replaces it.
7. **(filled in)** The primary sends every client the list of copies with
   their start times, so each copy knows the order of succession. When the
   primary exits, each copy waits a time set by its place in that order,
   then tries to take the lock. The first copy to take it creates the
   socket, and the others connect to it. A copy that exits with the
   primary therefore delays the handover only by its wait.
8. **(filled in)** Every client holds the whole state, because the primary
   sends each change to every client: the map, which workspace shows each
   zone, the state of each link (section 9), a sequence number for each
   change, and the last request applied for each client.
9. **(filled in)** A new primary first sends its state with its sequence
   number. Each client takes that state, dropping any later change it had
   received. Then each client sends again the requests that were not
   acknowledged. A request that was already applied is acknowledged and not
   applied again. A request that starts processes, such as loading a
   layout, is never sent again: its sender is told that it was
   interrupted, and the state shows what started.
10. **(filled in)** The socket belongs to the user alone: mode 0600, in a
    folder of mode 0700 in the user's store. The primary also checks the
    connecting user (`SO_PEERCRED` on Linux, `getpeereid` on macOS).
11. **(filled in)** Each store has its own bus. Commands that use the
    system store (`--system`, or backmux run as root) use the system
    store's primary.
12. **(filled in)** Where unix sockets cannot be used and backmux uses its
    FIFO transport (`BACKMUX_CONSOLE_TRANSPORT=fifo`), there is no bus.
    Each workspace then works alone, as it does today.

## 5. Workspaces and zones on one machine

1. All workspaces on a machine share one map.
2. Every secondary workspace shows a zone of its own. One machine can show
   up to nine workspaces.
3. Any workspace can attach any running process.
4. **(filled in)** A workspace shows one zone at a time, and connects only
   to the panes of the zone it shows. A primary with no screen connects to
   no pane.
5. A workspace claims the zone it moves to through the primary, which
   grants it. A move into a zone that another workspace shows takes it:
   the primary gives that workspace the zone the taker showed, else a zone
   that no workspace shows, and the two swap (the person's design,
   2026-12-08). When no zone is left for it, the move is refused, with a
   notice. When a workspace leaves a zone, it closes its connections to
   the zone's panes and keeps the panes on the map. A zone's divider
   ratios (each adjusted view's) and the layout last loaded or saved there
   are the same in every workspace
   (`src/console/mux_share_zone.c`).
6. **(filled in)** A pane moved between zones that two workspaces show
   moves in order: the primary tells the workspace that shows the pane to
   let it go, and the other workspace connects after that one has closed
   its connection. A connection that closes in any other way means the
   process has left: another terminal attached it, or it ended. The
   workspace removes the pane, as it does today.
7. **(filled in)** A zone that no workspace shows keeps its panes, with no
   connections. The primary checks whether their processes still run, as
   the Record Manager does, and removes the pane of a process that has
   ended. A plain attach of a process on the map tells the primary, which
   removes the pane from the map.
8. **(filled in)** A new workspace claims its zone before anything starts.
   `backmux shell` claims an empty zone and starts its shell there. When no
   zone is empty, it takes a zone that no workspace shows, as it is, and
   starts no shell. When every zone is shown, it is refused before
   anything starts.
9. **(filled in)** A plain attach that opens a second pane becomes a
   workspace. It needs an empty zone that no workspace shows, and it checks
   for one before it detaches from its process. It returns to a plain
   attach when its own zone holds one pane and no floating window is open;
   that pane then leaves the map, and the zone is free.
10. **(filled in)** Ctrl-Space x keeps its meaning for the workspace that
    exits: its panes detach, their processes keep running, and the panes
    stay on the map in a zone that no workspace shows. When the last
    workspace with a screen exits, the map is cleared, and the processes
    keep running.
11. **(filled in)** Only a `backmux shell` that starts as the machine's
    first workspace loads layouts: into each zone, the layout last loaded
    or saved there. A workspace that starts later loads none. Why: on 2026-12-07 a second workspace opened the saved screen
    and started 37 copies of processes that were running.
12. **(filled in)** When the last pane in a workspace's zone leaves, the
    workspace moves to a zone that holds panes and that no workspace shows,
    as one workspace does today. When there is no such zone and the Record
    Manager is not open, the workspace exits. This move never takes a zone
    that another workspace shows: only a move the person makes does.
13. A machine's map holds 96 panes, for all its workspaces (section 15,
    question 2).

## 6. Arranging from any workspace

1. Any workspace can change the whole local layout. It can move a pane to
   another zone, swap panes, attach a process into any zone, and load a
   named layout.
2. **(filled in)** Each change goes to the primary as a request. The
   primary applies requests in the order they arrive and sends each result,
   with its sequence number, to every client. Each workspace redraws its
   own zone.
3. **(filled in)** Each request carries an identifier and the sequence
   number it was based on. The primary refuses a move when the pane has
   moved since, or when another pane has taken the destination since.
4. **(filled in)** The layout is shared: where every pane is, and each
   window's H or V. The view stays with each workspace: the active pane,
   zoom, scrolling, and the zone it shows. A change made from one workspace
   never takes another workspace's keyboard or changes the zone it shows.
5. **(filled in)** `backmux swap` and the other commands that ask a
   workspace ask the primary instead. A label with a zone, such as
   `w2Cz3`, works from any terminal. A label without a zone, such as
   `w2C`, means the zone of the workspace the command runs in. Outside a
   workspace, it needs a zone unless only one workspace is open.
6. **(filled in)** Saving a layout saves where every pane on the map is,
   and the view of the workspace that saves it.

## 7. One process, one terminal

1. A process is shown in one terminal at a time, on any machine.
2. Dragging a terminal to another zone moves it. Attaching a running
   process takes it from wherever it is shown. Both work as they do today.
3. `peek`, `send`, `msg`, `logs`, and `wait` ask the process's broker
   without attaching. They never move a process, and any number of them can
   run at once.

## 8. Linked machines

1. Two machines link through their primaries, over the command that
   reaches the other machine. When no backmux runs there, backmux starts
   one there in the background, and it becomes that machine's primary.
2. **(filled in)** Linking needs backmux on both machines. A machine
   without it keeps the shim, and its processes belong to the machine that
   started them ([Remote machines](remote.md)).
3. **(filled in)** `backmux remote link NAME` and the Remotes tab link a
   machine added with `backmux remote add`. `backmux remote unlink NAME`
   ends the link.
4. Each machine's zones belong to its own workspaces: each terminal on a
   machine gets a zone of that machine's map. Linking brings no zones from
   the other machine. A machine never arranges another machine's layout; a
   machine's layout is changed on that machine. Why: the owner wanted to
   change a remote machine's layout from here, then dropped it. A machine
   in front of the person is arranged on that machine, and a shared zone
   could not be shown here anyway, because it would show the other
   machine's processes in a second terminal.
5. **(filled in)** Any number of machines can link, each link joining two
   of them. The Record Manager lists the processes of every machine linked
   to this one.
6. The Record Manager lists the other machine's processes. From it, you
   can play their recordings and attach any of their processes into a
   pane here, placed as a local process is. Attaching moves the process
   here and detaches it there. The other machine can take it back the same
   way, and can take ours.
7. **(filled in)** On another machine's rows, the Record Manager offers
   play, attach, and peek. Changes to a record, such as edit, relaunch,
   and remove, are made on that machine.
8. When a process is attached on another machine, its own machine's
   Record Manager shows that machine's host name or IP address, or both.
9. **(filled in)** The State column shows the name of the machine, cut to
   fit. The status line shows, for the row at the cursor, the name given
   with `backmux remote add` when there is one, and the host name and the
   IP address from `SSH_CONNECTION`, for example `attached on desktop
   (rich-desktop, 192.168.72.10)`.
10. Between machines, the bus's main job is the notice "your process is
    attached here now". The other machine then removes its pane at once.
    **(filled in)** The notice is the announcement of the process's own
    machine (section 9, rule 1), so it reaches both machines.
11. **(filled in)** The Record Manager lists the other machine's layouts.
    Loading one here fills the zone in view with that machine's running
    processes: each is attached here and detached there, as rule 6 says.
    The load starts nothing on either machine.
12. Saving here a layout loaded from another machine makes a layout of
    this machine. Its panes get this machine's own IDs, so they are other
    processes than the other machine's, and a load of the local layout
    takes nothing from that machine. Each pane links the other machine's
    process by its name, or by its launch recipe when that process is
    saved (section 15, question 8).

## 9. Claims and console streams across machines

**(filled in)**

1. A process's own machine decides where it is shown. Claims for its
   processes go to its primary, which grants them in order, gives each a
   generation, and announces the result to both machines. Both machines
   act only on that announcement.
2. A workspace that shows another machine's process opens a console stream
   of its own: `backmux remote serve --console ID` runs on that machine
   through the machine's command, connects to the process's broker socket,
   and copies bytes both ways. The console protocol runs over it
   unchanged. The bus never carries these bytes.
3. `serve --console` gives its generation, and the owning primary admits
   only the current one before `serve` connects to the broker. Each
   `serve --console` holds a bus connection to the owning primary. It
   connects again after a handover, and exits when the primary refuses it
   or the link ends.
4. The attach opens without blocking the workspace. The pane says that it
   is connecting, and the place is taken only when the stream is up. An
   idle shell in that place is ended only then.
5. The link belongs to the machine, not to the copy that is its primary.
   When a link drops, both machines start a grace period. A new primary, or
   the same one after a network fault, connects again within it, and the
   primaries exchange their current generations.
6. When the grace period ends, the owning primary ends the `serve`
   processes it admitted, and the other machine closes those panes. Each
   process returns to its former place on its machine if that place is
   free. Otherwise it keeps running and stays unshown.

## 10. Recordings across machines

**(filled in)**

1. Playing another machine's recording, and the scrollback of its
   processes, read the record's files through `backmux remote serve`: it
   answers the size of a file and a range of its bytes. The files are
   `<ID>.thst`, `<ID>.th5`, `<ID>.th5.tail`, and `<ID>.th5.closing`.
2. This machine stores a copy of the bytes it read. Bytes before the
   committed end of `.thst`, and before the end of the closed chunks of
   `.th5`, never change, and are copied. The rest is read again each time.
3. Playback, scrollback, and Ctrl-Space , read only what they show.
4. libth's player gets read callbacks, as the `.thst` reader already has
   (`src/console/mux_th.c`). A remote reader waits longer for a commit than
   `MUX_TH_COMMIT_WAIT_MS`.
5. **(filled in)** The copy of a recording stays while its machine lists
   the process. `backmux remote rm MACHINE` removes that machine's copies.

## 11. Names and colors

**(filled in)**

1. A process on another machine is named `name@machine` on the name bar
   and in the Record Manager. `machine` is the name from
   `backmux remote add`.
2. Process names and machine names allow only letters, digits, `-`, and
   `_` (`backmux_valid_alias` in `src/core/validate.c`). An `@` therefore
   cannot be misread. The same word works as a target, as in
   `backmux attach build@pi`.
3. A machine that links to this one without a name here is named from its
   short host name: the part before the first dot, with each character that
   a name does not allow replaced by `-`, leading `-` removed, and cut to
   64 characters. When the result is not a valid name, for example empty
   or 12 hex digits like a Backmux ID, the name is `host`. A number is
   added when the name is taken. It can be renamed in the Remotes tab.
4. The other machine's processes join the Record Manager's Running, Ended,
   and Saved tabs. The filter matches the whole `name@machine`, so typing
   `@pi` shows the Pi's processes.
5. A Remotes tab manages the machines: add, check, link, unlink, and set
   the color.
6. Each machine has a color, picked from a palette, stored with the
   machine, and changeable in the Remotes tab. It shows on the name bar of
   the machine's processes and on its Record Manager rows. The color
   always appears beside the name, because some people cannot tell colors
   apart and a color cannot be typed.

## 12. Chat and peek

1. Chat and peek work across linked machines.
2. **(filled in)** Agents on another machine appear in chat as
   `name@machine`. A message to one travels over the link to its process's
   broker.
3. **(filled in)** A message that crosses machines carries the sender as
   `name@machine`:
   `[msg from rich@desktop; reply: backmux msg rich@desktop "..."]`.
   The broker accepts a sender of that form for messages that come over a
   link (`handle_msg` in `src/console/broker.c`).
4. **(filled in)** A message to `name@machine` while the link is down is
   held on the sending machine and sent when the link returns.
   `backmux msg` says that it is held. The one-hour message expiry still
   applies, and `--wait-reply` waits within its timeout as usual.
5. **(filled in)** The chat window writes the conversation log on the
   machine where it runs, as it does today. Chat shows the logs of all
   linked machines, merged in order of time.
6. **(filled in)** Moving chat to another workspace carries the unsent
   draft with it. As today, a draft is lost if the workspace fails.
7. **(filled in)** `peek` and Assist reach a process on another machine as
   `name@machine`.
8. Linked machines are one person (section 15, question 3): one chat name,
   and one chat window, which moves to the workspace that opens it, on any
   of them, with its unsent text. **(filled in)** The machine that links
   takes the other machine's chat name when the link first starts; after
   that, a rename on either machine is followed on the other, so a machine
   that links a third machine takes its name, and the machines it linked
   before take it too. A message to the person on another machine shows
   here as new.

## 13. Agents: MCP and ACP

1. Backmux presents itself to agents as an MCP and ACP broker. Through it,
   agents use agent harnesses that run on remote machines.
2. MCP never carries terminal bytes. Attaching uses the console protocol
   (section 9).
3. Between backmux copies, the bus stays a unix socket with a primary. MCP
   is not used there.
4. A client that uses backmux over stdio becomes the primary, or connects
   to the primary's socket.
5. **(filled in)** `backmux mcp` is that client for MCP. Its tools are the
   CLI's commands that need no terminal, under the same names, and they
   make the same bus requests. `attach`, `shell`, and `manager` are not
   tools. Through the primary, an agent reaches processes on linked
   machines with no ssh setup of its own.
6. **(filled in)** `backmux acp` is that client for ACP. An editor launches
   it as its agent, and it routes the session to a harness on a linked
   machine.
7. **(filled in)** There is no HTTP endpoint at first, because every major
   harness runs MCP servers over stdio.

## 14. Order of work

**(filled in)**

1. The local bus: the primary and its succession, one map, a zone per
   workspace, claims, and arranging from any workspace.
2. `backmux mcp`.
3. Linking machines: the link between primaries, claims and console
   streams, recordings across machines (with libth's read callbacks),
   the merged Record Manager, names and colors, and
   chat and peek across machines.
4. `backmux acp`.

## 15. Questions

Decided by the owner:

1. **Three or more machines.** Each machine keeps its own zones
   (section 8, rule 4), so machines link two at a time, as many as are
   added. Nothing limits a group.
2. **The pane limit.** 96 panes on each machine's map, for all its
   workspaces; a process from another machine counts on the map where it
   is shown. At 96 panes, a new pane is refused with "all 96 panes are
   open: detach one (Ctrl-Space ]) to open another" (`MUX_PANES_FULL`).
3. **One person on two machines** (decided 2026-12-07). The default chat
   name comes from the user ID, which differs between machines (for
   example 1000 on Linux and 501 on macOS). Linked machines are one
   person, with one chat window that moves to the workspace that opens
   it, and the machine that joins takes the group's chat name (section 12,
   rule 8). The recipient picker lists the agents of linked machines; with
   one person, there is no other person on them to list.

These remain open:

4. A `--host` launch on a machine where backmux is installed: does the
   process belong to that machine, with its record there, or to this
   machine under the shim?
5. ACP: is backmux the agent that an editor runs, a client that runs
   harnesses in ACP mode for chat, or both? How does `backmux acp` choose
   the machine and the harness?
6. A harness that runs its terminal interface and one that runs ACP are
   different processes. Is an ACP session a record, with its conversation
   recorded in place of a screen?
7. A plain attach has no name bar. How does it show that opening a second
   pane was refused because no zone is free?
8. What does a local layout do with the link of a pane to another
   machine's process (section 8, rule 12)? It can show where the pane came
   from, or let the Record Manager offer the other machine's process.
