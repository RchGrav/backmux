# Linked workspaces: the primary, shared zones, and other machines

**Status: design agreed with the owner on 2026-12-07. Nothing in it is
built.** The owner's decisions are stated as rules. Lines marked
**(filled in)** are details the owner did not state; check those first.
Section 13 lists the open questions.

## 1. Purpose

1. The workspaces on one machine work as one. They share one map, each
   workspace shows a zone of its own, and any of them can arrange all of
   it.
2. Linked machines see each other's processes, play their recordings, and
   attach them. Attaching moves a process; nothing is shown in two places.
3. Agents reach the same functions through MCP. Editors reach agent
   harnesses on any linked machine through ACP.

## 2. Terms

These terms are planned. They join the [glossary](glossary.md) when they
are built.

| Term | Meaning |
| --- | --- |
| workspace | A terminal where backmux shows panes: `backmux shell`, or `backmux` alone. |
| primary | The backmux copy that holds the machine's bus socket. It shows a screen when it runs interactively, and none otherwise: an MCP or ACP adapter, or a copy started in the background on a remote machine. |
| bus | The primary's unix socket and backmux's own protocol on it. The workspaces, commands, and adapters on the machine are its clients. |
| secondary workspace | A workspace that is not the primary. |
| linked machines | Machines whose primaries are connected over the command that reaches each machine, such as `ssh user@host`. |

## 3. Today

1. Each workspace runs its own compositor in its attach client
   (`backmux_mux_run`, called from `src/console/attach.c`). Each has a map
   of its own.
2. Workspaces share only files. Each writes its pane list to
   `chat/mux.<pid>`. A command leaves a request in `chat/mux.<pid>.ask`
   and reads the answer from `chat/mux.<pid>.result`
   (`src/runtime/mux_cmd.c`). With several workspaces open, `backmux swap`
   must run inside one of them.
3. A process's broker serves one attach client at a time. A newer attach
   replaces the current client without stopping the program
   (`src/console/broker.c`). Attaching a process shown in another terminal
   therefore moves it.
4. Opening chat in another terminal moves the chat window there. An unsent
   draft stays with the workspace it was typed in
   ([Interactive controls](backmux.md)).
5. The map has 9 zones of 9 windows and holds at most 96 panes
   (`MUX_ZONES`, `MUX_MAX_WINDOWS`, `MUX_MAX_PANES` in
   `src/console/mux_map.h`).
6. A `--host` process runs under the shim, and its broker runs here
   ([Remote machines](remote.md)).

## 4. The primary

1. The first backmux copy on a machine creates the bus socket and becomes
   the primary. Later copies connect to it.
2. Any copy can be the primary: a workspace, an MCP or ACP adapter, or a
   copy started in the background. A primary that runs interactively shows
   a screen like any workspace.
3. When the primary exits, the copy that has been running longest becomes
   the primary and takes over the socket.
4. The bus is backmux's own protocol, not MCP. It carries requests and
   notices, never terminal bytes.
5. **(filled in)** The primary sends every client the list of copies with
   their start times, so each copy knows the order of succession. When the
   primary exits, the next copy in that order creates the socket, and the
   others connect to it.
6. **(filled in)** A lock file stops two copies from creating the socket at
   once. A socket that nobody answers is left from a crash, and the next
   primary replaces it.
7. **(filled in)** The socket belongs to the user alone: mode 0600, in a
   folder of mode 0700 in the user's store. The primary also checks the
   connecting user (`SO_PEERCRED` on Linux, `getpeereid` on macOS).
8. **(filled in)** Every client holds the whole map, because the primary
   sends each change to every client. A new primary therefore starts with
   nothing missing.

## 5. Workspaces and zones on one machine

1. All workspaces on a machine share one map.
2. Every secondary workspace shows a zone of its own. One machine can show
   up to nine workspaces.
3. Any workspace can attach any running process.
4. **(filled in)** A workspace can move to any zone that no other
   workspace shows.
5. **(filled in)** The primary keeps every zone that no secondary
   workspace shows, and moves among them as a workspace does today
   (Ctrl-Space 0). A named layout across several zones therefore still
   loads.
6. **(filled in)** When a secondary workspace closes, its zone returns to
   the primary with its panes. Closing a workspace loses nothing.
7. **(filled in)** The primary saves the map in the store after each
   change. The next primary starts from it, also after the last copy
   exits.
8. **(filled in)** The 96-pane limit applies to the whole map, so it is
   shared by all workspaces on the machine.

## 6. Arranging from any workspace

1. Any workspace can change the whole local layout. It can move a pane to
   another zone, swap panes, attach a process into any zone, and load a
   named layout.
2. **(filled in)** Each change goes to the primary as a request. The
   primary applies requests in the order they arrive and sends each result
   to every client. Each workspace redraws its own zone.
3. **(filled in)** The layout is shared: where every pane is, and each
   window's H or V. The view stays with each workspace: the active pane,
   zoom, scrolling, whether chat is open, and which zone it shows. A change
   made from one workspace never takes another workspace's keyboard or
   switches the zone it shows.
4. **(filled in)** `backmux swap`, labels with a zone such as `w2Cz3`, and
   the other commands that ask a workspace ask the primary instead. They
   then work from any terminal.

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
3. When machines link, each machine's zones in use come into the other
   machine's map. The order of the zones does not matter.
4. Two machines are never in the same zone.
5. Machines can link only when each has enough free zones for the other
   machine's zones in use. With nine zones, both conditions are one rule:
   the zones in use on both machines add up to nine or fewer.
6. **(filled in)** A zone that a workspace shows counts as in use. For
   three or more machines, all zones in use add up to nine or fewer.
7. **(filled in)** When zone numbers clash, the machine that connects moves
   its zones into free zones, and the machine it joins keeps its numbers.
   When the machines unlink, each zone returns to its own number if that
   number is free.
8. A machine never arranges another machine's layout. A machine's layout
   is changed on that machine.
9. The Record Manager lists the other machine's processes. From it, you
   can play their recordings and attach any of their processes into a zone
   you can use. Attaching moves the process here and detaches it there.
   The other machine can take it back the same way, and can take ours.
10. When a process is attached on another machine, its own machine's
    Record Manager shows that machine's host name or IP address, or both,
    in Info.
11. Between machines, the bus's main job is the notice "your process is
    attached here now". The other machine then removes its pane at once.
12. **(filled in)** No workspace shows a zone that another machine owns,
    because that would show its processes in a second terminal. The zone
    panel shows all nine zones, colored by machine, with the names of the
    terminals in each. A click on a name attaches that terminal here.
13. **(filled in)** When the link drops, a terminal that runs on the other
    machine and is shown here returns to its machine. It goes to its former
    place if that place is free, else where auto layout puts it. The other
    machine's zones leave this map.
14. **(filled in)** Info names the attaching machine by the name given to
    it with `backmux remote add`, when it has one. Otherwise Info shows the
    host name that machine sends and the IP address from `SSH_CONNECTION`,
    for example `attached on rich-desktop (192.168.72.10)`.

## 9. Names and colors

1. **(filled in)** A process on another machine is named `name@machine` on
   the name bar and in the Record Manager. `machine` is the name from
   `backmux remote add`.
2. **(filled in)** Process names and machine names allow only letters,
   digits, `-`, and `_` (`backmux_valid_alias` in `src/core/validate.c`).
   An `@` therefore cannot be misread. The same word works as a target, as
   in `backmux attach build@pi`.
3. **(filled in)** The other machine's processes join the Record Manager's
   Running, Ended, and Saved tabs. The filter matches the whole
   `name@machine`, so typing `@pi` shows the Pi's processes.
4. **(filled in)** A Remotes tab manages the machines themselves: add,
   check, connect, and set the color.
5. **(filled in)** Each machine has a color, picked from a palette and
   changeable in the Remotes tab. It shows on the name bar, in the zone
   panel, and on the machine's Record Manager rows. The color always
   appears beside the name, because some people cannot tell colors apart
   and a color cannot be typed.

## 10. Chat and peek

1. Chat and peek work across linked machines.
2. **(filled in)** Agents on another machine appear in chat as
   `name@machine`. A message to one travels over the link to its process's
   broker.
3. **(filled in)** A message that crosses machines carries a reply address
   that the other machine can route:
   `[msg from rich; reply: backmux msg rich@desktop "..."]`.
4. **(filled in)** A reply sent while the link is down is held and
   delivered when the link returns. The one-hour message expiry still
   applies.
5. **(filled in)** The same chat name on both machines means one person:
   one chat window across the linked machines, which moves to the
   workspace that opens it. Different chat names mean two people, who
   message each other as `name@machine`.
6. **(filled in)** A conversation is kept on the machine where the agent
   runs. Chat reads it over the link.
7. **(filled in)** Moving chat to another workspace carries the unsent
   draft with it.
8. **(filled in)** `peek` and Assist reach a process on another machine as
   `name@machine`.

## 11. Agents: MCP and ACP

1. Backmux presents itself to agents as an MCP and ACP broker. Through it,
   agents use agent harnesses that run on remote machines.
2. MCP never carries terminal bytes. Attaching keeps the console protocol
   and the shim's link.
3. Between backmux copies, the bus stays a unix socket with a primary. MCP
   is not used there.
4. A client that uses backmux over stdio becomes the primary, or connects
   to the primary's socket.
5. **(filled in)** `backmux mcp` is that client for MCP. Its tools are the
   CLI's commands under the same names, and they make the same bus
   requests. Through the primary, an agent reaches processes on linked
   machines with no ssh setup of its own.
6. **(filled in)** `backmux acp` is that client for ACP. An editor launches
   it as its agent, and it routes the session to a harness on any linked
   machine.
7. **(filled in)** There is no HTTP endpoint at first, because every major
   harness runs MCP servers over stdio.

## 12. Order of work

**(filled in)**

1. The local bus: the primary and its succession, one map, a zone per
   secondary workspace, arranging from any workspace, and the saved map.
2. `backmux mcp`.
3. Linking machines: the link between primaries, zones across machines,
   the merged Record Manager, names and colors, and chat and peek across
   machines.
4. `backmux acp`.

## 13. Open questions

1. A `--host` launch on a machine where backmux is installed: does the
   process belong to that machine, with its record there, or to this
   machine under the shim?
2. ACP: is backmux the agent that an editor runs, a client that runs
   harnesses in ACP mode for chat, or both?
3. A harness that runs its terminal interface and one that runs ACP are
   different processes. Is an ACP session a record, with its conversation
   recorded in place of a screen?
