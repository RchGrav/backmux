# Interactive controls

[Docs index](index.md) | [Product model](backmux-identity.md) | [Shell and chat](shell.md) | [Glossary](glossary.md)

Backmux attaches one terminal process initially. Panes are added when you
select another running terminal process in the process launcher. The attach
client composes the panes, name bars, the bar along the bottom, help panels,
and the chat window; each process's broker continues to maintain its screen
and handle control requests.

`backmux shell` is the exception to "one process, plain attach": it opens on
a cleared screen of its own (the alternate screen, so the lines from before
come back on leaving), with the bar, the shell's name bar, and chat up with
the keyboard left on the shell. Reattaching to a shell brings that back.
Why: the shell is the one launch meant for a person rather than a script,
and the bar is how the mouse reaches everything the keys do.

This reference describes the controls in `src/console/attach.c` and the
compositor, `src/console/mux*.c` (`mux.h` says which file does what). The
terminal reference is `backmux help panes`.

## Command prefix

The default prefix is **Ctrl-Space**. Release it, then press the command key.
The prefix has no timeout. Press Ctrl-Space twice to send one Ctrl-Space to
the active program. An unrecognized command key cancels the sequence without
sending either byte to the program.

| Task | Keys | Result |
| --- | --- | --- |
| Detach pane | Ctrl-Space ] | Detach the active pane and leave its process running. Detaching the last pane returns to the invoking terminal. |
| Open or hide chat | Ctrl-Space c | Open chat, focus it if visible, or hide it when it already has keyboard focus. Esc also hides it. |
| New terminal | Ctrl-Space Enter | Start your shell in the active pane's directory, as the next pane (see Placement). |
| Split right / down | Ctrl-Space \| / Ctrl-Space - | Start your shell beside or under the active pane, halving it; the window takes the shape that names it. |
| Open a process | Ctrl-Space [ | Open the process launcher: running terminals, consoles that scroll, ended processes. |
| Save the layout | Ctrl-Space s | Save the screen into the slot: it is what `backmux shell` opens with next time. Nothing is named. |
| Save under a name | Ctrl-Space S | Keep the screen as a named layout as well. |
| Layouts | Ctrl-Space l | The list of named layouts: load one, save over one, make one the default. |
| Next / previous pane | Ctrl-Space o / O | Every pane in order, A to E, window 1 to 9, round again; the view follows. tmux's key. |
| Command help | Ctrl-Space ? | Display the prefix-command reference. |
| Navigate mode | Ctrl-Space, then an arrow | Enter Navigate mode and take the first step. Its button on the bar lights, and reads Move while the arrows move the pane. |
| Window mode | Ctrl-Space t | Enter Window mode (WINDOW). |
| Resize mode | Ctrl-Space r | Enter Resize mode (RESIZE). |
| Go to a pane | Ctrl-Space g | Open the list of panes and go to one by name. |
| Swap places | `backmux swap A,B` | Two places, names or ids. There is no key: Ctrl-Alt-arrows move a pane on the screen. |
| Maximize pane | Ctrl-Space z | Toggle the active pane between its window layout and full-window display. |
| Bottom bar | Ctrl-Space f | Hide or show the bar along the bottom. |
| Info | Ctrl-Space i | Hide or show every pane's name bar and stats. |
| Rename process | Ctrl-Space n | Rename the active pane's process. |
| Save process | Ctrl-Space ; | Save the active pane's process for reuse. |
| Pane lock | Ctrl-Space \\ | Forward Alt-arrow shortcuts and Shift-PgUp to the active program instead of the workspace. Prefix commands remain available. |
| Sort (view) | Ctrl-Space a | Show panes by name, in the base's places. Again: the base's order. |
| Spread (view) | Ctrl-Space w | Show panes over every window, as evenly as they go. Again: the base. |
| Quadrants (view) | Ctrl-Space q | Show one pane per quarter, up to four per window. Turning on Quadrants exits zoom. Toggle again to restore the base arrangement. |

When space allows, `REC` on the bar shows the disk space allocated to
terminal recordings in the workspace's process store.

`--detach-keys` changes the detach sequence. A two-key sequence also supplies
the compositor's prefix and detach key. Other compositor command keys retain
their listed meanings.

## Playback and scrollback

Open the **Record Manager** with `backmux manager` or Ctrl-Space m. It
lists saved processes, past runs, logs, and recordings. **Keep** protects
an item from purge. **Purge allowed** lets purge remove it after the process
ends. `backmux purge all` can also stop a running process with that label.
Select a session to see its recorded runs. Press Enter to open the latest
run. Use `[` and `]` to switch runs in playback.
Press `x` to export. Choose a file type with Up or Down, then press Enter.
Type a filename or accept the suggestion with Enter. Use an absolute path
to save outside the displayed folder.
HTML and MP4 show a progress bar. Press Esc to hide the dialog while the
export continues.
See `backmux help manager` for CLI operations and export formats.

Press Ctrl-Space followed by `,` to open paused playback at the end of the
active pane's recording. Left and `,` step toward reverse playback. Right
and `.` step toward forward playback. The arrow pair uses smaller exponential
steps. Comma and period use faster hyperbolic steps.

Press a key for the current direction to increase speed. Press the opposite
direction key to slow down to 0.001×. The next press pauses. Another press
starts playback in the opposite direction at 0.001×. Holding a direction key
repeats these steps. Up increases the current speed by 10%. Down decreases it
by 10%, down to 0.001×. Up and Down apply only while playback is moving and
preserve the direction. Space pauses immediately.

Drag the playhead on the bottom row to seek and pause. Click the track to
seek directly. Use Home to pause at the start of the recording. End or Esc
returns to the live pane while the process is running. Releasing the playhead
at the right edge also returns to the live pane.

Playback shows the cursor at its recorded position when it fits above the
controls. A cursor hidden by the program stays hidden. A blinking cursor
switches phase every half-second of recording time. Its blink follows the
playback speed and freezes when playback pauses.

Press Ctrl-Space followed by PgUp to scroll back one page. Shift-PgUp also
works when pane lock is off. In the workspace, Shift-wheel scrolls back
even if the program has enabled mouse reporting. Scrollback reflows logical
lines at the current pane width. Drag the right edge while the scroll thumb
is visible to move through the history. Drag to select text, then press `y`
to copy. For keyboard selection, press `v` and extend with the arrow keys.

## Copy and paste

Drag across visible text in a live pane to copy it when the program is not
using the mouse. Backmux keeps the copy and sends an OSC 52 clipboard request
to your terminal. When the terminal accepts it, you can paste the text in
other apps. Copying from scrollback uses the same clipboard request.

Use your terminal's usual paste shortcut to paste from the system clipboard.
Press **Ctrl-Space**, then **p** to paste the last Backmux copy. If a program
uses the mouse, select text with your terminal's native selection controls.

## Navigation and layout modes

Press `?` in a mode for contextual help. Esc or Enter exits the mode; when
mode help is visible, Esc closes the help first. A mode retains keyboard
input until it exits, so repeated navigation or resizing needs no prefix.

| Mode | Control | Operation |
| --- | --- | --- |
| Navigate mode | Arrow keys or h/j/k/l | Go to the adjacent pane in that direction; at the screen's edge, move the view. |
| Navigate mode | Shift-arrow keys | Move the view a whole zone. |
| Navigate mode | Space | Switch the arrows between going from pane to pane and moving the active pane. |
| Window mode | 1–9 | Go to that window (if it has panes) and exit the mode. |
| Window mode | Arrow keys or h/j/k/l | Go to the window that way on the 3×3 grid (Left/Right: the previous or next with panes). |
| Resize mode | Arrow keys or h/j/k/l | Grow the active pane toward an adjacent split boundary. |
| Resize mode | Shift-arrow keys or H/J/K/L | Shrink the active pane from that split boundary. |
| Resize mode | = | Reset the current window's split proportions to equal divisions. |
| Navigate mode, moving | Arrow keys or h/j/k/l | Move the active pane one place that way; a pane in the way trades homes with it (base view only). |
| Navigate mode, moving | Shift-arrow keys | Move the active pane a whole zone, the view with it (base view only). |
| Navigate mode, moving | 1–9 | Move the active pane to that window of the zone on screen and exit the mode if it has a free place (base view only). |

Resizing moves the screen's two lines: the one between left and right and
the one between top and bottom. Why the screen's and not a window's: a pane
can lie across windows, so no window owns a line. Moving works in the base
view only: a view is computed from the base, so a pane moved there would
have nowhere to stay; the mode says to turn the view off.

Outside these modes, the arrows with modifiers work without the prefix:

| Keys | Operation |
| --- | --- |
| Alt-arrows | Focus the adjacent pane; at the screen's edge, move the view one place. |
| Alt-Shift-arrows | Move the view a whole zone. |
| Ctrl-Alt-arrows | Move the active pane one place. |
| Ctrl-Alt-Shift-arrows | Move the active pane a whole zone. |

Why one family: Shift means a whole zone and Ctrl means the pane comes
along, so the four are one idea. Some desktops and terminals take
Ctrl-Alt-arrows for themselves, and stock macOS Terminal does not send
Alt-arrows; Navigate mode does all four through the prefix. Why one mode
for going and for moving: they are the same arrows, and a mode is entered
by doing the thing, so the prefix then an arrow is the first step.

**Alt-arrow keys** focus the adjacent pane, and past
the screen's edge slide the view half a window that way across the grid of
windows (past empty halves), focusing the pane that came in nearest to where
you were. At the grid's edge, or when the active pane is locked, the keys go
to the program. The terminal must encode an Alt-arrow sequence recognized by
Backmux; ordinary Escape-b/Escape-f word movement sequences are not pane
navigation.

## Add and select panes

Press **Ctrl-Space [**, or click a counter on the bar, to open the process
launcher. Tab or Left/Right steps through its three lists, Up/Down selects,
Enter acts and closes the launcher, Esc closes it. A click on an entry acts
and leaves the launcher up, so several can be opened one after another; a
click outside the launcher closes it.

| List | Holds | Enter |
| --- | --- | --- |
| Terminals | Running terminal processes with usable console endpoints. One that is already a pane here shows its address | Attach it. One that is already a pane here is selected and shown; any other is attached as a pane. Selecting a process attached in another terminal transfers its console here. Why panes here are listed: the list counted them while leaving them out, and a pane somewhere on the map is what a person opens the list to find. |
| Consoles | Running processes whose output scrolls: programs on pipes (`-i`) and servers | Open it in a viewer pane: a terminal process running `backmux attach` (pipes: its input too) or `backmux logs -f` (a server), named `NAME-view` or `NAME-log`, started with `--rm` so it leaves no record once closed. |
| Ended | Processes that have ended | Start it again in the background (`-dt`, `-di` or `-d`, as it first ran); a terminal process becomes a pane. A shell comes back with `backmux NAME` instead. |

Why three lists in one window: what can be shown on this screen is a
running terminal, a console that scrolls, or something to start again, and
the bar's three counters say how many of each there are.

Clicking a pane focuses it. Ctrl-Space g opens a list of the panes already
attached; Up/Down and Enter select one, and Esc cancels.

## Placement: the map, homes and the base

**The base layout is where panes really are.** Every attach, new terminal,
split, swap and move changes it, and nothing else does. What the screen
shows is the base passed through the view (Sort, Spread, Pack). Why one
truth and views over it: turning a view off is always the base again,
exactly as it was, so sorting or spreading can never lose an arrangement.

**The map.** Panes live on one map of places, specified in
[map-spec.md](map-spec.md). A window is four places: A top left, B top
right, C bottom left, D bottom right. A zone is nine windows and the map is
nine zones. An address is zone, window and letter: `32C`. Zones and windows
are only parts of an address: a pane can lie across a window's border or a
zone's. Why addresses that start with a digit: an ID starts with a letter,
so a place can never be mistaken for one.

**Homes.** Each pane has one home place. It holds a rectangle from it: the
place below when that is free, the place to the right when that is free and
no pane lives directly above it, and the diagonal when it holds both. A
pane that cannot have the diagonal keeps one direction, taller first. So
one pane fills a window, two side by side are each the full height, and
four make quarters; no shape is stored. Why homes and not stored shapes:
the shape of a window, a pane seen from the next window over, and a pane
reaching across a border are then one rule, and a layout is only a list of
panes and places.

**The view.** The screen shows 2 by 2 places and moves one place at a time,
which is half a window. A place in view that no pane holds is spare, and
goes to a pane beside it: first to one that can grow taller, then to one
that can grow wider. A pane is drawn whole, fitted to the places it has in
view, so a pane reaching in from the next window stays in sight.

**Where a new pane goes.** Auto layout applies to a pane's home, its
upper-left place. Backmux first looks for a free place with no other pane
home directly above, below, left or right. Diagonal homes are allowed,
and the panes can grow to share a screen edge. Backmux chooses the
eligible place closest to the active pane's home. If no separated place
is free, Backmux uses a free place and prefers one outside the panes'
saved homes.

A split places a new pane to the right of or below the active pane's
home. The split requires that place to be free. Ctrl-Alt-arrows move a
pane one place at a time.

**V and H.** A pane that cannot have all four quadrants grows one way. The
bar's V button means taller (the default): two diagonal panes stand side
by side. A click makes it H, wider: one above the other.

**Moving a pane.** Ctrl-Alt-arrows (or the arrows in Navigate mode after
Space) move the
active pane one place. A pane in the way trades homes with it. With a
layout saved or loaded, a pane that was only passed over goes back to its
saved home when the moving pane leaves it, so only the pane where the move
ends has traded. Why: saving is what says where things belong. With Shift
the pane moves a whole zone and the view goes with it. A move is shown, not
jumped: the screen slides when the view moves, and the pane glides when the
view stays.

**Swap.** Two places: panes there trade homes, and a pane sent to a free
place makes it its home. `backmux swap` takes places, names or ids (see
below).

**Zones.** Alt-Shift-arrows move the view a whole zone, onto empty ground
too. Ctrl-Space Enter there starts a terminal, which is how a new zone is
begun. Coming back selects the pane you left.

**The views.** Sort shows panes by name in the base's places; Spread shows
them one to a window; Pack four to a window from the first (Sort and
Spread or Pack combine). Each is a toggle on its key and on the bar, and
none writes to the base.

**The grid.** The nine windows form a 3×3 grid, read in order (1 2 3 / 4 5
6 / 7 8 9), and the screen is a two-quadrant-square view onto it that moves
in half-window steps: on one window, between two side by side, between two
stacked, or where four meet. Why half steps: the neighbor across a window's
edge is never more than half a screen away, and moving keeps what was beside
you in view. Between windows a pane is fitted to what is in view: side by
side only tall panes keep their height, stacked only wide ones keep their
width, where four meet every pane is one quadrant; each goes back to its
size when the view lines up with one window again. Between windows the lines
sit halfway.

**The slide.** When the view moves half a window or a whole one along one
axis, the panes slide over for about 140 ms instead of jumping. Why: a
half-window shift puts what was on the right on the left, and a jump reads as
everything changing at once; the slide shows which way it went and that
nothing was lost. A key pressed mid-slide ends it at once and acts; held
keys move at full speed. It is drawn from the panes' screens as they are (the
programs are not asked anything); over a slow link, turn it off with
`backmux config set slide off` or Slide on the bar.

**Layouts and the slot.** `backmux shell` opens with the layout in
`~/.config/backmux/slot`. Ctrl-Space s writes the current workspace there.
The bar shows `*` when the screen differs from the slot. Ctrl-Space S or
`backmux layout save <name>` writes a named layout under
`~/.config/backmux/layouts/`. Saving a view makes its pane positions the
base layout.

A layout records pane positions, split lines, and the view. A saved pane
contributes its process ID. Backmux attaches to that process or relaunches
the same ID with its retained terminal state. Loading clears references to
removed saved processes. An unsaved pane contributes its launch recipe at
save time. Each load starts the recipe with a fresh name and ID. Save the
layout again to update the recipe.

Ctrl-Space l lists named layouts. `backmux layout default <name>` copies one
into the slot. Loading a named layout detaches panes outside it and leaves
their processes running. See `backmux help layout`.

**One way to name a pane.** Every command takes a place as a target
(`backmux msg 2c "..."`, `backmux peek 1B`), read from the terminal it runs
in or the only one showing panes, as well as a process name or id by the
shortest prefix that is unique (`backmux help targets`); `backmux swap` and
the compositor's requests resolve the same way. An exact name or id wins; anything that could mean
two things is refused, naming both. Ids start with a letter, so a word
starting with a digit is never an id. Places only mean something on a
particular terminal: run the command inside a pane when several terminals
have compositors; see `backmux help swap`.

## Name bars and prompts

With Info on (Ctrl-Space i, or Info on the bar), each pane has a name bar on
the line above it: its place in the base (`1A` - the same in every view)
and state (LOCKED, ZOOM, the active mode) at the left, its name in a box in the middle, and at the right what it runs -
the agent harness, or the program - with its CPU and memory (its terminal's
foreground job: a harness started from a shell is what is busy, not the
shell). The bar sits on the split line where there is one, so it costs a row
only at the top of the screen. Why: the name is what `msg`, `attach` and every
agent take, and status belongs in one steady place per pane; nothing else
puts names on the screen (no names on attach, focus or click).

Click the name box or press Ctrl-Space n to edit the process name.
Press Enter to apply the name or Esc to close the prompt. Ctrl-Space ;
opens the save prompt and retains the process through ordinary cleanup.
Use `backmux layout save` to retain pane positions.

Name bars and the bar show while the screen is the compositor's for good -
`backmux shell`, or more than one pane - never while chat or a list is up for
a moment over one program. Why: a row taken from that program and given
back would make it redraw twice for nothing.

## The bar

The bar along the bottom (Ctrl-Space f hides it) is the mouse's way to what
the keys do. From the left:

| Item | Shows | Click |
| --- | --- | --- |
| `[N]` green | Running terminal processes | The launcher's Terminals list |
| `[N]` blue | Running consoles that scroll (`-i`, servers) | The launcher's Consoles list |
| `[N]` red | Ended processes | The launcher's Ended list |
| Your chat name | Chat: highlighted while open, red with a count while messages wait | Open or put away chat |
| Info | Highlighted while name bars are on | Name bars on or off |
| Maps | Two maps of 3 by 3 dots: the zones in view, then the windows in view of that zone. With Info off, the active pane's address and name follow | |
| Window numbers | Windows with panes; those in view highlighted (1, 2 or 4) | Go to that window |
| Layout | The layout loaded (`*`: changed since) | The Layouts panel |
| Sort, Spread, Pack | The view; highlighted while on | Toggle it |
| Slide | Whether the view slides when it moves | Toggle it (kept in the config) |
| Zoom, Lock | Highlighted while on, for the active pane | Toggle |
| `?` | | The keys |
| CPU, MEM, time | The machine's load and memory | |

Nothing passing is printed on or above the bar, so its layout never
changes: the prefix waiting or a mode lights the `?` button (in a mode, `?`
shows that mode's keys under its name); a notice (an error, or a result
with nothing else to show it) shows for three seconds in the blank part of
the active pane's name bar. Toggles print nothing: their button's colour
shows on or off. Why: printed text re-centered and shortened the buttons
each time it came and went, and a button's colour says the same thing
without moving anything.

Toggles have two looks, on and off. When the terminal is narrow, items take
short forms (the least useful first), then the least useful go (the clock,
Lock, Zoom, the machine's load), so what is left is always whole.

## Chat and display lifetime

Ctrl-Space c opens chat over the panes; when the active pane is an agent
harness, its conversation is the one shown. Chat lists agent harnesses only,
with each harness's name beside the process's (`reviewer  codex`). Esc hides
chat, as the prefix then c and its close button do. Chat is associated with
the person's inbox identity. See [Shell and chat](shell.md) for how a
harness is told and for Assist.
Opening the same chat in another terminal transfers the visible chat window
there. Conversation entries are recorded under the store's `chat/` directory
and replayed when the window opens. Unsent drafts and window geometry are
local to the active compositor; they are not a saved workspace layout.

The compositor displays one floating selection window or chat window at a
time. Opening the launcher or pane list hides chat. Hiding chat leaves
the managed programs running. See [Shell and chat](shell.md) for message
controls and delivery status.

When only one pane remains and no compositor interaction is active, Backmux
returns to the ordinary attach path - except in `backmux shell`, which keeps
its bar. Opening a split from an inline
terminal display switches to the alternate screen; leaving restores the
invoking terminal's screen. Pane arrangements are held in the attach client;
there is no command to save and restore a complete multiwindow workspace.
