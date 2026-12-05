# Interactive controls

[Docs index](index.md) | [Product model](backmux-identity.md) | [Shell and chat](shell.md) | [Glossary](glossary.md)

Backmux attaches one terminal process initially. Panes are added when you
start a terminal with Ctrl-Space Enter or attach a process from the Record
Manager. The attach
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
| Exit the workspace | Ctrl-Space x | Detach every pane at once and return to the invoking terminal. Every process keeps running; Backmux lists the ones it detached. |
| Open or hide chat | Ctrl-Space c | Open chat, focus it if visible, or hide it when it already has keyboard focus. Esc also hides it. |
| New terminal | Ctrl-Space Enter | Start your shell in the active pane's directory, as the next pane (see Placement). |
| Attach a pane | Ctrl-Space [ | Open the Record Manager at the first running terminal; Enter attaches the selected one as a pane. Ctrl-Space ] detaches a pane. |
| Record Manager | Ctrl-Space r | List every process record, log, and recording: attach a running process as a pane, launch an ended one, play a recording, export, set Keep Running and which logs and recordings purge keeps. |
| Save the layout | Ctrl-Space s | Save the screen into the slot: it is what `backmux shell` opens with next time. Nothing is named. |
| Save under a name | Ctrl-Space S | Keep the screen as a named layout as well. |
| Layouts | Ctrl-Space r, or Records on the bar | Named layouts are rows of the Record Manager, after the records: Enter loads one, s saves the screen over it, d makes it the one `backmux shell` opens with, n saves the screen as a new layout. |
| Command help | Ctrl-Space ? | Display the prefix-command reference. |
| Select adjacent pane | Ctrl-Space, then an arrow | Select the pane that way. The arrows keep selecting until Enter, Esc, or another key. |
| Move pane | Ctrl-Space m | The arrows move the active pane one place, and 1–9 send it to a window, until Enter, Esc, or another key. |
| Show a window | Ctrl-Space 1–9 | Show that window of the zone on screen, if it has panes. |
| Go to a pane | Ctrl-Space g | Open the list of panes and go to one by name. |
| Swap places | `backmux swap A,B` | Two places, names or ids. There is no key: Ctrl-Alt-arrows move a pane on the screen. |
| Zoom pane | Ctrl-Space z | Toggle the active pane between the window layout and full-screen zoom. Zoom stays on until this key or Zoom on the bar turns it off: selecting another pane zooms that pane, and Sort, Spread, Quadrants, and moving a pane keep it on. Zoom turns off when one pane is left. |
| Bottom bar | Ctrl-Space f | Hide or show the bar along the bottom. |
| Info | Ctrl-Space i | Hide or show every pane's name bar and stats. |
| Rename process | Ctrl-Space n | Rename the active pane's process. |
| Save process | Ctrl-Space ; | Save the active pane's process for reuse. On a saved process, update its saved launch record at once (the shell's folder and what runs in it), with no prompt. |
| Pane lock | Ctrl-Space \\ | With lock on, pass Alt-arrows, Ctrl-Alt-arrows, and Shift-PgUp to the pane's program. Prefix commands remain available. |
| Sort (view) | Ctrl-Space a | Show panes by name, in the base's places. Again: the base's order. |
| Spread (view) | Ctrl-Space w | Show panes over every window, as evenly as they go. Again: the base. |
| Quadrants (view) | Ctrl-Space q | Show one pane per quarter, up to four per window. Toggle again to restore the base arrangement. |

When space allows, `REC` on the bar shows the disk space allocated to
terminal recordings in the workspace's process store.

`--detach-keys` changes the detach sequence. A two-key sequence also supplies
the compositor's prefix and detach key. Other compositor command keys retain
their listed meanings.

## Playback and scrollback

Open the **Record Manager** with Ctrl-Space r, Records or a counter on the
bar, or `backmux manager`. In the workspace, Records on the bar closes it
again. A press outside it also closes it, except while its edit form is
open or a layout name is being typed. It shows a grid with a row for each process record, and
for each log or recording with no process record: running processes first,
then ended ones. In the workspace, named layouts follow, each with the state
`Layout`. The columns are the name, the state (`Pane 11A` when a pane here
shows the process, `Running`, `Ended`, or `No record`), and four cells:

| Column | `[X]` means | Cleared |
| --- | --- | --- |
| Launch Recipe | The process is saved. Purge never removes a saved process record. | The next purge removes the record once the process has ended. |
| Logs, Recordings | Kept. | The next purge removes the item once its process has ended. |
| Keep Running | `purge all` leaves the running process running. Only a running process has this cell. | `purge all` ends the process. |

A cell shows a dash when its row has no such item. A new process starts
with every cell cleared, except Keep Running for a process without a
console. A toggle deletes nothing. Under the grid, a line shows the
selected row's command and working directory, and a second line shows what
the cell under the cursor holds, or a message. The last line lists the keys
for that cell.

| Key | Operation |
| --- | --- |
| Up, Down | Select a row. |
| Left, Right | Select the name or a cell. |
| Space | On the name: tag or untag the row. On a cell: toggle it. When the row is tagged, every tagged row where the item exists gets the same value. |
| Shift-Up, Shift-Down | Tag the rows from the last row tagged to the cursor. |
| Ctrl-A | Tag every row the filter shows; press again to untag them. |
| `/` | Type a filter: the rows whose name holds the text. Enter keeps the filter, and Esc clears it. |
| Click | Select a row and the cell under the pointer. A click on the selected name does what Enter does; a click on the selected cell toggles it. Ctrl-click tags or untags the row. |
| Enter | Running terminal: attach it as a pane, or select the pane that shows it, and close. Running process without a terminal: open it in a viewer pane, and close. Ended process: launch it, as `r` does. Row with no process record: play its latest recorded run. On a tagged row: open or launch every tagged row. |
| `p` | Play the latest recorded run. `,` does the same. |
| `r` | Launch the process from its record, in the active pane's current directory unless the record's `working` setting names one. With `multi=on` (`backmux set NAME multi=on`), each launch starts a new process from the launch recipe, with a new Backmux ID and name. A terminal process is attached as a pane. |
| `e` | Edit the launch recipe in a form: Name, Program, Arguments, Working folder, Environment source, and Multiple instances. Up and Down (or Tab) move between fields, which take the text-field keys below. Space switches Multiple instances, Enter saves, and Esc closes the form without changes. An empty Working folder means the active pane's current directory at each launch. Arguments are split at spaces and tabs, as `backmux set NAME args=` splits them. Saving runs `backmux manager set` or `unset` for each field that changed. |
| `x` | Export: the part of the run (a recording), the file type, then the filename. |
| Wheel | Select the row above or below, as Up and Down do. |
| Esc, `q` | Clear the filter; with no filter, close. |

**Text fields.** The filter, the edit form's fields, the export filename, a
new layout's name, a pane's name, and your chat name take the same keys. Left and Right
move one character, and with Ctrl or Alt one word. Home and End move to the
start or the end. Backspace and Delete remove the character before or
after the cursor. Ctrl-W or Alt-Backspace removes the word before the
cursor, Ctrl-Delete the word after it, and Ctrl-U clears the field. Typed
or pasted text goes in at the cursor. While the filter is typed, Up, Down
and Space still act on the rows.

A viewer pane is a terminal process running `backmux attach` (a program on
pipes: its input too) or `backmux logs --view -f` (a server), named
`NAME-view` or `NAME-log`, started with `--rm` so it leaves no record once
closed. Attaching a terminal that is attached in another terminal
transfers its console here. `backmux manager` has no panes: there, Enter
always plays the latest run, and `r` launches without attaching, in the
directory that `backmux manager` was run from.

Use `[` and `]` to switch runs in playback.
Press `x` to export. For a recording, the export starts on the playback
bar with all of the run chosen: `(S)tart` is at the left end of the
progress bar and `(E)nd` at the right, and the bar is filled between them.
`S`, or a click on `(S)tart`, moves the playhead to the start; `E`, or a
click on `(E)nd`, to the end. The playback keys, and a press or drag on the
bar, then move that end, which is highlighted; the start and end do not
cross. `[` and `]` change runs and choose all of the new run. Enter goes on;
Esc cancels the export. HTML and MP4 export the chosen part; an archive
holds every run, and an output log the whole log. Choose a file type with
Up or Down, then press Enter. The filename starts as the suggestion and
takes the text-field keys; Enter saves. Esc goes back a step. Use an
absolute path to save outside the displayed folder.
HTML and MP4 show a progress bar. Press Esc to hide the dialog while the
export continues.
See `backmux help manager` for CLI operations and export formats.

Press Ctrl-Space followed by `,` to open playback at the end of the active
pane's recording. It starts in reverse at 1×, because only the past is left
to see from the end. Space pauses, or plays forward at 1× from a pause.

`,` plays in reverse and `.` plays forward, in the speeds 1/8×, 1/4×, 1/2×,
1×, 2×, 4× and so on to 256×. From a pause the key starts at 1× in its
direction. While playback moves, the key for the current direction takes the
next speed up and the other key takes the next speed down. A step down from
1/8× pauses.

Left and Right give finer control. Left steps toward reverse playback and
Right toward forward playback, by a quarter of the current speed. From a
pause they start at 0.001×. The opposite key slows down to 0.001×, and the
next press pauses. Up increases the current speed by 10%. Down decreases it
by 10%, down to 0.001×. Up and Down apply only while playback is moving and
preserve the direction. Holding a key repeats its step.

Playback has one bar, on the pane's last row. From the left: the Rewind,
Play or Pause, and Forward buttons; the direction and speed, or `PAUSED`;
the timecode; in the Record Manager, the run number when there are several;
and the progress bar, which fills in eighths of a column. Rewind and
Forward do what `,` and `.` do. Play starts forward playback at 1×. A
click on the timecode, or `t`, switches it between elapsed and remaining
time. Press or drag on the progress bar to seek and pause. In pane
playback, the progress bar ends where the recording ended when playback
opened, and that end moves only when the playhead passes it. Seeking and
the remaining time use the same end. Why: a pane that goes on printing
makes its recording longer during playback, and a bar measured against the
whole recording jumped back each time playback read the recording again. A narrow pane
drops the run number, then the buttons, then the speed, then the timecode.
Home pauses at the start of the recording, and End at its latest moment.
Playing forward pauses when it reaches the latest moment, as does a drag
to the right end of the progress bar; playback stays open until Enter,
Esc, or q returns to the live pane. Why: leaving on its own took the
person out of playback while they were watching.

Playback shows the cursor at its recorded position when it fits above the
controls. A cursor hidden by the program stays hidden. A blinking cursor
switches phase every half-second of recording time. Its blink follows the
playback speed and freezes when playback pauses.

Press Ctrl-Space followed by PgUp to scroll back one page. Shift-PgUp also
works when pane lock is off. In the workspace, Shift-wheel scrolls back
even if the program has enabled mouse reporting. Scrollback reflows logical
lines at the current pane width. Drag the right edge while the scroll thumb
is visible to move through the history. Drag across text to copy it on
release, or press `v`, extend with the arrow keys, and press `y` to copy.

## Copy and paste

Drag across visible text in a live pane to copy it when the program is not
using the mouse. If the program uses the mouse, hold `Alt` or `Shift` while
dragging to copy within that pane. Backmux sends the copy to the system
clipboard: it sends an Operating System Command 52, `OSC 52`, request to your
terminal, and writes to `pbcopy`, `wl-copy`, `xclip`, or `xsel` when
available. Backmux keeps no copy of its own. It also forwards `OSC 52`
clipboard writes emitted by programs inside a pane.

Paste with your terminal's paste shortcut.

## Select and move panes

| Keys | Operation |
| --- | --- |
| Alt-arrows | Select the adjacent pane; at the screen's edge, move the view one place and select the pane that comes into view. |
| Ctrl-Alt-arrows | Move the active pane one place; a pane in the way trades homes with it (base layout only). |
| Ctrl-Space, then arrows | Select as Alt-arrows do, until Enter, Esc, or another key. |
| Ctrl-Space m, then arrows | Move as Ctrl-Alt-arrows do, until Enter, Esc, or another key. 1–9 send the pane to that window of the zone on screen, if it has a free place. |
| Ctrl-Space 1–9 | Show that window of the zone on screen. An empty window is not shown. |

Selecting works in every view (Sort, Spread, Quadrants) and with zoom on.
Selecting never turns zoom off: the pane selected is the pane zoomed.
Moving works in the base layout only: a view is computed from the base, so
a pane moved there would have nowhere to stay; a notice says to turn the
view off.

Why two ways to the same arrows: some desktops and terminals take
Ctrl-Alt-arrows for themselves, and stock macOS Terminal does not send
Alt-arrows. After the prefix, Enter and Esc end selecting or moving and are
not sent to the program. Any other key ends it and is handled as usual:
typing after selecting a pane goes to that pane. A mouse press also ends
selecting. While the arrows move the pane, Move on the bar is lit. With the
bar hidden, the active pane's name bar shows NAVIGATE while the arrows
select, or MOVE while they move the pane. Arrows with Shift held go to the program.

When the active pane is locked, Alt-arrows and Ctrl-Alt-arrows go to its
program. Alt-arrows also go to the program at the map's edge. The terminal
must encode an Alt-arrow sequence recognized by Backmux. Backmux passes
Escape-b and Escape-f to the program.

The view's two dividers are in the middle of the screen: a pane's size
follows from the places it holds in view. Drag a divider with the mouse to
resize the panes beside it, in any view; drag where the two cross to move
both. The adjustment is for the screen as it is and is not saved: it ends
when the screen shows other panes (the view moves, a pane moves, opens or
closes, a view is turned on or off, a layout is loaded). Selecting another
pane and zoom keep it. Press a divider twice to put it back in the middle.
A press on a name box renames; it does not drag.

## Add and select panes

Ctrl-Space Enter starts your shell as a new pane. The Record Manager
(Ctrl-Space r, or a counter on the bar) attaches a running process as a
pane; see Playback and scrollback above.

Clicking a pane focuses it. Ctrl-Space g opens a list of the panes already
attached; Up/Down and Enter select one, and Esc cancels.

## Placement: the map, homes and the base

**The base layout is where panes really are.** Every attach, new terminal,
swap and move changes it, and nothing else does. What the screen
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

**V and H.** A pane that cannot have all four quadrants grows one way. The
bar's V button means taller (the default): two diagonal panes stand side
by side. A click makes it H, wider: one above the other.

**Moving a pane.** Ctrl-Alt-arrows (or the arrows after Ctrl-Space m)
move the active pane one place. A pane in the way trades homes with it. With a
layout saved or loaded, a pane that was only passed over goes back to its
saved home when the moving pane leaves it, so only the pane where the move
ends has traded. Why: saving is what says where things belong. A move is
shown, not jumped: the screen slides when the view moves, and the pane glides when the
view stays.

**Swap.** Two places: panes there trade homes, and a pane sent to a free
place makes it its home. `backmux swap` takes places, names or ids (see
below).

**Zones.** A zone is part of an address. No key steps a whole zone: the
view reaches another zone by moving one place at a time, or by selecting a
pane there (Ctrl-Space g).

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
size when the view lines up with one window again. The dividers sit
halfway unless dragged.

**The slide.** When the view moves, it travels over the map for about
250 ms instead of jumping, on both axes when the move is diagonal, and the
windows on the way pass by. Only where the view is going changes. On the
way, each pane is drawn as it is in its own window: its shape there follows
from what shares the window and from the taller-or-wider preference. No
program is resized while the view travels. Where the view lands, panes take
the room they have there, and a pane whose size ends as it began is not
resized at all, so its program does not redraw and its recording holds no
shrink and regrow. With zoom on, the screen left and the screen arrived at
slide past each other instead. Turning zoom on or off moves the pane's
edges between its place and the whole screen. Why: a jump reads as
everything changing at once; the travel shows which way it went and what
was passed. A key pressed mid-slide ends it at once and acts;
held keys move at full speed. It is drawn from the panes' screens as they are (the
programs are not asked anything); over a slow link, turn it off with
`backmux config set slide off` or Slide on the bar.

**Layouts and the slot.** `backmux shell` opens with the layout in
`~/.config/backmux/slot`. Ctrl-Space s writes the current workspace there.
Ctrl-Space S or `backmux layout save <name>` writes a named layout under
`~/.config/backmux/layouts/`. Saving a view makes its pane positions the
base layout.

A layout records pane positions and the view. A layout saved by an
earlier version can hold divider positions; they are ignored. A saved pane
contributes its process ID. Backmux attaches to that process or relaunches
the same ID with its retained terminal state. Loading clears references to
removed saved processes. An unsaved pane contributes its launch recipe at
save time. Each load starts the recipe with a fresh name and ID. Save the
layout again to update the recipe.

The Record Manager (Ctrl-Space r, or Records on the bar) lists named
layouts after the records. A layout's row also names the layout last
loaded or saved and says whether panes have been added, removed or moved
since. `backmux layout default <name>` copies one into the slot; its row
says "opens with backmux shell", and `backmux layout default` prints its
name, until Ctrl-Space s saves a different screen into the slot. Loading a
named layout detaches panes outside it and leaves their processes running.
See `backmux help layout`.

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

Click the name box or press Ctrl-Space n to edit the process name. The
name shows as it is: a character typed first replaces it, and the keys of
a text field (see the Record Manager) edit it in place. Press Enter to
apply the name or Esc to close the prompt. Ctrl-Space ;
opens the save prompt and retains the process through ordinary cleanup. On
a process already saved, Ctrl-Space ; updates its saved launch record at
once, with no prompt.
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
| `[N]` green | Running terminal processes | The Record Manager, at the first running terminal |
| `[N]` blue | Running processes without a terminal (`-i`, servers) | The Record Manager, at the first of them |
| `[N]` red | Ended processes | The Record Manager, at the first ended process |
| Your chat name | Chat: highlighted while open, red with a count while messages wait | Open or put away chat. Right-click: type a new chat name (a text field); Enter renames you at once, and messages to the old name still arrive until the workspace ends. |
| Info | Highlighted while name bars are on | Name bars on or off |
| Maps | Two maps of 3 by 3 dots next to Info: the windows in view of that zone, then the zones in view | |
| Active pane | Shown when Info is off: the active pane's address and name | |
| Window numbers | Windows with panes; those in view highlighted (1, 2 or 4) | Go to that window |
| Records | Highlighted while the Record Manager is open | Open or close the Record Manager |
| Sort, Spread, Pack | The view; highlighted while on | Toggle it |
| Slide | Whether the view slides when it moves | Toggle it (kept in the config) |
| Zoom, Lock | Highlighted while on, for the active pane | Toggle |
| Move | Highlighted while the arrows move the active pane | Start or end moving |
| `?` | Highlighted while keyboard help is shown | Show or close keyboard help |
| CPU, MEM, time | The machine's load and memory | |

Nothing passing is printed on or above the bar, so its layout never
changes: a notice (an error, or a result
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
time. Opening the Record Manager or the pane list hides chat. Hiding chat leaves
the managed programs running. See [Shell and chat](shell.md) for message
controls and delivery status.

When only one pane remains and no compositor interaction is active, Backmux
returns to the ordinary attach path - except in `backmux shell`, which keeps
its bar. Adding a pane from an inline
terminal display switches to the alternate screen; leaving restores the
invoking terminal's screen. Pane arrangements are held in the attach client;
there is no command to save and restore a complete multiwindow workspace.
