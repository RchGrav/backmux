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
| End process | Ctrl-Space k | End the active pane's process (`backmux end`) and close its pane; the process record stays. A shell waiting at its prompt ends at once. Any other program asks "End NAME? y/n" in the name box first. The × at the right end of a pane's name bar does the same for that pane. |
| Exit the workspace | Ctrl-Space x | Detach every pane at once and return to the invoking terminal. Every process keeps running; Backmux lists the ones it detached. |
| Open or hide chat | Ctrl-Space c | Open chat, focus it if visible, or hide it when it already has keyboard focus. Esc also hides it. |
| New terminal | Ctrl-Space Enter | Start your shell in the active pane's directory, at quad A of the zone's first empty window (see Placement). |
| Split | Ctrl-Space \|, -, / | Start your shell at the active pane's row neighbour (\|), column neighbour (-), or diagonal quad (/), in the same window. A taken quad is refused. |
| Attach a pane | Ctrl-Space [ | Open the Record Manager's Running tab at the first running terminal; Enter attaches the selected one in the active pane's place (see Placement). Ctrl-Space ] detaches a pane. |
| Record Manager | Ctrl-Space r | List every process record, log, and recording: attach a running process in the active pane's place, launch an ended one, play a recording, export, set Keep Running and which logs and recordings purge keeps. |
| Save the layout | Ctrl-Space s | Save the zone in view over its layout. In a zone with no layout, ask for a name, as Ctrl-Space S does. |
| Save under a name | Ctrl-Space S | Save the zone in view as a new layout. |
| Layouts | Ctrl-Space r, or Records on the bar | Layouts are rows on the Record Manager's Layouts tab: Enter loads one into the zone in view, s saves the zone in view over it, n saves the zone in view as a new layout, and d or Delete, pressed twice, deletes it (as `backmux layout rm`; no process is touched). |
| Command help | Ctrl-Space ? | Display the prefix-command reference. |
| Select adjacent pane | Ctrl-Space, then an arrow | Select the pane that way. The arrows keep selecting until Enter, Esc, or another key. |
| Move pane | Ctrl-Space m | The arrows move the active pane one quad, into the next zone at a zone's edge, and 1–9 send it to a window, until Enter, Esc, or another key. |
| Show a window | Ctrl-Space 1–9 | Show that window of the zone on screen, if it has panes. |
| Select a zone | Ctrl-Space 0 | Open the zone panel, or draw it on top with the keyboard; 1–9 goes to that zone. An empty zone gets a new terminal. A click on a window shows it. |
| Go to a pane | Ctrl-Space g | Open the list of panes and go to one by name. |
| Swap places | `backmux swap A,B` | Two labels, names or ids. There is no key: Ctrl-Alt-arrows and the windows panel move panes on the screen. |
| Zoom | Ctrl-Space z, Ctrl-Space Z | Ctrl-Space z goes from the 2 by 2 view to the zoom level set last, and back. The zoom level is one setting: 1 by 1 is the active pane alone on the screen (its name bar shows ZOOM), and 3 by 3 to 6 by 6 is how many quads the screen shows. Until a slider sets it, the level is 1 by 1, so Ctrl-Space z zooms the active pane. Ctrl-Space Z opens or closes the zoom panel, a small floating window in the lower right: Left and Right set the level, Esc closes it, and a drag on its title bar moves it. The windows panel's slider sets the same level. Zoom on the bar is green at every level but 2 by 2. At 1 by 1, selecting another pane zooms that pane, and Sort, Spread, Quadrants, and moving a pane keep it on. A temporary zoom (a new terminal joining a window; Zoom is yellow) ends when another pane is selected or the view moves. Zoom at 1 by 1 turns off when one pane is left. |
| Bottom bar | Ctrl-Space f | Hide or show the bar along the bottom. |
| Info | Ctrl-Space i | Hide or show every pane's name bar and stats. |
| Rename process | Ctrl-Space n | Rename the active pane's process. |
| Save process | Ctrl-Space ; | Save the active pane's process for reuse. On a saved process, update its saved launch record at once (the shell's folder and what runs in it), with no prompt. |
| tmux layouts | Ctrl-Space Alt-1 to Alt-5 | Arrange the active pane's window as tmux's preset layouts do, with the active pane as the main one: Alt-1 even-horizontal (2 panes side by side), Alt-2 even-vertical (2 stacked), Alt-3 main-horizontal (the main pane across the top, up to 2 below), Alt-4 main-vertical (the main pane on the left, up to 2 stacked on the right), Alt-5 tiled (up to 4). The window's dividers go to its middle. A pane stays in its window, so a window with more panes than the layout shows is left as it is, with a notice. Sort, Spread, and Quadrants must be off; zoom turns off. |
| Even sizes | Ctrl-Space = | Show every column and row of quads at even size; press again for the weights set by dragging dividers. |
| Pane lock | Ctrl-Space \\ | With lock on, pass Alt-arrows, Ctrl-Alt-arrows, and Shift-PgUp to the pane's program. Prefix commands remain available. |
| Sort (view) | Ctrl-Space a | Show each zone's panes by name, in the base's quads. Again: the base's order. |
| Spread (view) | Ctrl-Space w | Show each zone's panes over the zone's windows, as evenly as they go. Again: the base. |
| Quadrants (view) | Ctrl-Space q | Show one pane per quarter, up to four per window. Toggle again to restore the base arrangement. |

When space allows, `REC` on the bar shows the disk space allocated to
terminal recordings in the workspace's process store.

`--detach-keys` changes the detach sequence. A two-key sequence also supplies
the compositor's prefix and detach key. Other compositor command keys retain
their listed meanings.

## Playback and scrollback

Open the **Record Manager** with Ctrl-Space r, Records or a counter on the
bar, or `backmux manager`. In the workspace, Records on the bar closes it
again. A press outside it also closes it, except while an editor page is
open or a layout name is being typed. It shows a grid with a row for each process record, and
for each log or recording with no process record, on five tabs:

| Tab | Rows |
| --- | --- |
| Running | Running terminals and running processes without a terminal. |
| Ended | Ended processes, and logs and recordings with no process record. |
| Saved | Saved processes, running or ended; each also shows on Running or Ended. |
| Layouts | Named layouts, each with the state `Layout`. `backmux manager` has no Layouts tab. |
| Remotes | The remote machines (`backmux remote add`), then the machines that link this one, each with the state `Linked` or `Remote` and its command. Enter lists the machine's processes on Running; n and e open the remote machine page (below), l links or unlinks it, c checks it, o sets its next color, r renames it, and d, pressed twice, removes it. `backmux manager` has no Remotes tab. |

The tab row at the top shows how many rows of each tab the filter shows.
Ctrl-Space r opens the tab that holds the active pane's row, normally
Running; a counter on the bar opens the tab of its kind, and Ctrl-Space S
opens Layouts. The window is as tall as the fullest tab needs. The columns are the name, the command, the state (`Pane 1A`
when a pane shows the process, by its label, `Pane w1Az3` for a pane in
zone 3, `Running`, `Ended`, or `No record`), and four cells.
The command is what the process runs now, read again about once a second:
for a terminal, the foreground workload when a hosting shell runs one,
otherwise the terminal's program (an idle shell shows as `bash`, for
example); for a process without a terminal, its arguments; for an ended
process, its launch command, dimmed. On a screen narrower than 69 columns
the grid leaves the command out. The four cells:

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
| Tab, Shift-Tab | Open the next or the previous tab; they wrap around. The selected row stays selected when the new tab holds it, otherwise the first row is selected. A click on a tab opens it. |
| Left, Right | Select the name or a cell. |
| Space | On the name: tag or untag the row. On a cell: toggle it. When the row is tagged, every tagged row the open tab shows where the item exists gets the same value. |
| Shift-Up, Shift-Down | Tag the rows from the last row tagged to the cursor. |
| Ctrl-A | Tag every row the open tab and the filter show; press again to untag them. |
| `/` | Type a filter: the rows whose name holds the text. Enter keeps the filter, and Esc clears it. |
| Click | Select a row and the cell under the pointer. A click on the selected name does what Enter does; a click on the selected cell toggles it. Ctrl-click tags or untags the row. |
| Enter | Running terminal: attach it as a pane, or select the pane that shows it, and close. Running process without a terminal: open it in a viewer pane, and close. Ended process: launch it, as `r` does. Row with no process record: play its latest recorded run. On a tagged row: open or launch every tagged row the open tab shows. |
| `p` | Play the latest recorded run. `,` does the same. |
| `r` | Launch the process from its record, in the active pane's current directory unless the record's `working` setting names one. With `multi=on` (`backmux set NAME multi=on`), each launch starts a new process from the launch recipe, with a new Backmux ID and the record's name with the next free number (`NAME-2`, `NAME-3`). A terminal process is attached as a pane. |
| `e` | Open the process record page in place of the grid: Name, Shell, Program, Arguments, Working folder, Environment source, and Multiple instances, then the environment overrides by name and, for a process started with `--host`, its machine, which no field changes. Up and Down (or Tab) move between fields, which take the text-field keys below. Space switches Multiple instances, and steps Shell through Off and the installed shells (`/etc/shells`, then `pwsh` when it is on `PATH`). A field that fails its check shows why on the line under it, starting with `!`, and Enter saves nothing until it is corrected; Esc closes the page without changes. An empty Working folder means the active pane's current directory at each launch. Arguments are read as a shell reads them, without expansion: `"two words"` is one argument. Saving runs `backmux manager set` or `unset` for each field that changed, the name last. |
| `x` | Export: the part of the run (a recording), the file type, then the filename. |
| Wheel | Select the row above or below, as Up and Down do. |
| Esc, `q` | Clear the filter; with no filter, close. |

**Text fields.** The filter, an editor page's fields, the export filename, a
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
bar with all of the run chosen, the bar filled between the start and the
end, `Trim` at its left and `Enter` at its right. A press on the bar takes
the part's start or end, whichever is closer to the press, moves it there,
and a drag goes on moving it: with the part at 85% to 95% of the run, a
press at 80% moves the start. The start and end do not cross. From the keyboard, `S` moves the playhead to
the start and `E` to the end, and the playback keys then move that end. `[` and `]` change runs and choose all of the new run. Enter goes on;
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
| Alt-arrows | Select the adjacent pane; at the screen's edge, move the view one quad (half a window), even onto an empty window; at a zone's edge, onto the window across the border in the next zone; and select the pane that comes into view. |
| Ctrl-Alt-arrows | Move the active pane one quad, into the next zone at a zone's edge; a pane in the way trades homes with it (base layout only). |
| Ctrl-Space, then arrows | Select as Alt-arrows do, until Enter, Esc, or another key. |
| Ctrl-Space m, then arrows | Move as Ctrl-Alt-arrows do, until Enter, Esc, or another key. 1–9 send the pane to that window of the zone on screen, if it has a free quad. |
| Ctrl-Space 1–9 | Show that window of the zone on screen. An empty window is not shown. |
| Ctrl-Space 0 | Open the zone panel; 1–9 goes to that zone, and Esc closes the panel. |

Selecting works in every view (Sort, Spread, Quadrants) and with zoom on.
Selecting never turns Ctrl-Space z's zoom off: the pane selected is the
pane zoomed. It ends a temporary zoom.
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
program. Alt-arrows also go to the program when no pane lies that way in
the zone. The terminal
must encode an Alt-arrow sequence recognized by Backmux. Backmux passes
Escape-b and Escape-f to the program.

The dividers sit evenly across the screen: a pane's size follows from the
quads it holds in view. Each of a zone's 6 columns and 6 rows of quads has
a weight, and the columns and rows in view share the screen by their
weights. Drag a divider with the mouse to move weight between the column
(or row) on each side of it; no other divider moves, and the divider runs
across the whole zone. Drag where two cross to move both. The weights stay
until changed, and a layout saves them. A smaller view shows its columns in
proportion to each other, so panes made narrow in a large view fill the
screen in proportion when shown alone. Press a divider twice to even out
its two sides. Ctrl-Space = shows even sizes, and pressed again the
weights.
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

**The map.** Panes live on one map, specified in
[map-spec.md](map-spec.md). The map has nine zones; a zone has nine
windows, numbered 1–9 in reading order; a window has four quads: A top
left, B top right, C bottom left, D bottom right. The screen shows one zone
at a time, and no pane reaches into another zone. Why separate zones:
overlapping zones gave no use in practice and made positions hard to
follow.

**Labels.** A pane's label is its window's number and its quad (`2C`).
Commands also take `w` first (`w2C`), and `w` with the window alone
(`w2`) for a pane alone in its window. Labels refer to the zone on
screen; `z` and a zone's number after a label name another zone
(`2Cz3`). The name bars show them, and every command takes
them as targets. Why `w` first: a label is never read as a number, a size
or a PID, and `w` is not a hex digit, so a label is never an ID. Layout files and `chat/mux.<pid>`,
which programs read, store a quad as zone, window and quad: `32C`.

**Homes.** Each pane has one home quad, and the panes of a window cover all
of it. A free quad goes to its row neighbour or its column neighbour when
only one of them is a pane's home. When both are, the window's setting
decides: V gives it to the column neighbour, H to the row neighbour. When
neither is, the pane at the diagonal quad takes it. So one pane fills its
window, and no shape is stored. Why homes and not stored shapes: a split, a
pane leaving and a move are then one rule, and a layout is a list of panes
and their quads.

**V and H.** Each window has its own setting. V (the default) makes
full-height columns, and H full-width rows: with panes at A, B and D, V
gives C to A, and H gives it to D. The name bar of the window's first pane
on screen shows `[|]` for V or `[-]` for H in a box before the label, while
Info is on; a click switches it. It shows only where that click changes how
the panes are divided: for most windows, when the window has two panes on a
diagonal, or three; never with Quadrants on. A window with no panes goes
back to V.

**The view.** The screen shows 2 by 2 quads, or up to the whole zone (6
by 6) as chosen with the zoom level's slider, and moves one quad at a
time, which is half a window, within one zone. A terminal too small for
the size chosen shows the largest view whose quads are at least 20 columns
by 6 rows. In a 2 by 2 view, a quad that belongs to an empty window goes
to the pane beside it on screen, so the panes in view fill the screen. In
a larger view, a column or row of quads with no pane drops out, and the
panes grow into the free quads left: the view's own `[|]` (V) puts them
side by side, `[-]` (H) one above another. That `[|]` or `[-]` is on the
first pane on screen, in place of the windows' own, and a layout keeps
it. Only a screen with no pane on it says "No panes here";
with Quadrants on, each empty quad says so. A pane is drawn whole, fitted
to the quads it has in view. While no
pane is on screen, typed keys reach no program.

**Where a new pane goes.** Ctrl-Space Enter puts a new terminal at quad A
of the zone's first empty window, so it fills the screen. With no empty
window, it goes to quad D of the first window whose one pane is at A, then
to the first free quad. A terminal that joins another pane is zoomed until
the person moves on (a temporary zoom; the bar's Zoom button is yellow). A
split (Ctrl-Space `|`, `-` or `/`) puts the new terminal at the active
pane's row neighbour, column neighbour or diagonal quad. The map holds at
most 96 panes, for all the workspaces that share it; past that, a new pane
is refused with "all 96 panes are open: detach one (Ctrl-Space ]) to open
another".

**Attach and launch take the active pane's place.** A pane attached or
launched from the Record Manager takes the active pane's quad. A shell
waiting at its prompt there is ended; Backmux reads that from the kernel:
the shell has no command, its terminal's foreground process group is its
own, and it has no child processes. A pane already on the screen trades
places with the active pane. Any other pane there is detached and keeps
running. With several tagged rows, the first takes the place and the rest
go where a new terminal goes. With no pane on screen, for example an
empty window shown from the windows panel, the pane goes into the window
on screen instead, and the active pane stays where it is. Why: a split
and then an attach puts the process into the split, and running work is
never lost.

**Moving a pane.** Ctrl-Alt-arrows (or the arrows after Ctrl-Space m)
move the active pane one quad. At a zone's edge the pane crosses into the
next zone, and the screen follows it there. A pane in the way trades
homes with it. Only the map's outer edge stops a move. With a layout saved or loaded, a pane that was only passed
over goes back to its saved home when the moving pane leaves it, so only
the pane where the move ends has traded. Why: saving is what says where
things belong. A move is shown, not jumped: the screen slides when the view
moves, and the pane glides when the view stays.

**Swap.** Two labels: panes there trade homes, and a pane sent to a free
quad makes it its home. `backmux swap` takes labels, names or ids (see
below).

**The map panels.** The two braille maps on the bar open the windows panel
(left) and the zone panel (right); a second click closes a panel. Both are
floating windows with a title bar, as chat is, and both can be open at
once beside chat. Drag a title bar to move a panel, and click its × to
close it. A moved panel opens where it was put until the workspace ends.
Clicks inside a panel leave it open, so you can click through windows and
zones and watch the screen follow. A press on a panel draws it on top and
gives it the keyboard: 1–9 and Esc are then the panel's, and any other key
goes to the active pane, which takes the keyboard back.

**The windows panel.** The zone's windows and quads, with the screen's part
boxed in heavy lines. The panel is gray, and the active pane is green. A
pane shows what it runs on its top line, an agent harness as a strip in
its colors, then its name; a pane with no room for both shows its name,
an agent's whole box in its colors.
While a pane is dragged, each pane shows with its name on the quad it is
placed at, the dragged pane's own quad shaded, and the dragged pane on
the quad it would land on.
A window's `[|]` or `[-]` shows on its top border
where it shows on the name bar: where a click on it changes how the panes
are divided. A click on a pane shows its window and makes the pane active;
a click on an empty window shows that window. A pane dragged onto a quad
moves there, and a window dragged by its top border trades places with
another window. 1–9 shows a window, and 0 opens the zone panel. The
slider on the title bar sets the zoom level, from 1 by 1 (zoom) to the
whole zone (6 by 6), as the zoom panel's does; + and - step it. Sizes the terminal has no room for
are dotted. While zoomed, the heavy box goes around the zoomed pane. With Sort,
Spread or Quadrants on, the windows panel shows the panes as the view
arranges them. A drop on a quad is then refused, and the zone panel still
sends the pane, or the panes shown in the window, to another zone.

A right click on a pane in the windows panel opens its menu, for that
pane whether it is active or not: **Zoom** (or **Zoom off** on the zoomed
pane), **Info** (the Record Manager on its row), **Edit** (the process
record page for its launch record), **Save** (as Ctrl-Space ;), **Detach** (as
Ctrl-Space ]), and **Kill**, which sends SIGKILL at once with no question;
Ctrl-Space k ends the process more gently. Up, Down and Enter, or an
item's first letter, also choose; Esc or a press off the menu closes it.

**The zone panel.** Ctrl-Space 0, or a click on the right braille map,
opens it to the right of the windows panel. Each zone shows as 6 columns by
3 rows: a column per quad across, a row per window down, each cell's halves
the two quads above each other. A pane's home is light gray, the active
pane's green, and the quads on screen a shade lighter; the zone on screen
is boxed in heavy lines. A click on a window shows it, empty or not, and
a double click also opens the windows panel. Pressing 1–9 goes to a zone,
and an empty zone gets a new terminal.

**The magnifier.** Drag a pane, or a window by its top border, from the
windows panel into the zone panel, or onto the right map, which opens it.
The magnifier shows the window under the pointer as four quads, A and B
over C and D, and follows the pointer while the button is held. Let go over
it and it stays; let go elsewhere and nothing moves. A left click on a free
quad moves the pane there, and a right click moves it and the screen
follows. Then the magnifier closes. A click on a taken quad does nothing,
and moving the pointer off the magnifier closes it with nothing moved.

**The views.** Sort shows panes by name in the base's quads; Spread shows
them one to a window; Quadrants four to a window from the first (Sort and
Spread or Quadrants combine). Each view arranges a zone's panes within that
zone: Spread gives each window of the zone one pane, and with more than
nine panes it puts the next ones at quad B, then C, then D. Each is a
toggle on its key and on the bar, and none writes to the base.

**The grid.** The nine windows of a zone form a 3×3 grid, read in order (1
2 3 / 4 5 6 / 7 8 9), and the screen is a view of 2 by 2 quads (or more,
as chosen) onto it that moves in half-window steps: on one window, between two side by side, between two
stacked, or where four meet. Why half steps: the neighbor across a window's
edge is never more than half a screen away, and moving keeps what was beside
you in view. Between windows a pane is fitted to what is in view: side by
side only tall panes keep their height, stacked only wide ones keep their
width, where four meet every pane is one quadrant; each goes back to its
size when the view lines up with one window again. The dividers sit by the
zone's weights, evenly unless dragged.

**The slide.** When the view moves, it travels over the map for about
250 ms instead of jumping, on both axes when the move is diagonal, and the
windows on the way pass by. Only where the view is going changes. On the
way, each pane is drawn as it is in its own window: its shape there follows
from what shares the window and from the window's V or H. No
program is resized while the view travels. Where the view lands, panes take
the room they have there, and a pane whose size ends as it began is not
resized at all, so its program does not redraw and its recording holds no
shrink and regrow. With zoom on, the screen left and the screen arrived at
slide past each other instead. Turning zoom on or off moves the pane's
edges between its quads and the whole screen. Why: a jump reads as
everything changing at once; the travel shows which way it went and what
was passed. A key pressed mid-slide ends it at once and acts;
held keys move at full speed. It is drawn from the panes' screens as they are (the
programs are not asked anything); over a slow link, turn it off with
`backmux config set slide off` or Slide on the bar.

**Layouts.** A layout holds one zone: the zone in view when it was saved.
It records each pane's place, name and process ID, each window's H or V,
the view's position and size, and the zone's weights when they are set.
Saving a layout saves every pane's launch record, as `backmux save` does,
so each pane is a saved launch record and the layout holds its ID. Why: a
load must find each pane's process by its ID and name, and never start a
second copy. A process unsaved since (`backmux manager unsave`) goes back
into the layout with its whole record, its launch recipe and ID, and
`backmux save` takes that record out again. `backmux rm` and `backmux delete` take the process out of every
layout, its pane and its record, and name those layouts on stderr; purge
removes no pane from a layout. Ctrl-Space S or `backmux layout save <name>` writes a layout to
`~/.config/backmux/layouts/<name>`. Ctrl-Space s saves the zone over the
layout it holds. Saving a view makes its pane positions the base layout.

A load replaces the zone in view and changes no other zone. It finds each
pane's process by its ID, else by its name, and never starts a second
copy of a process, except for a record with `multi=on`. A running process
is taken from where it is shown, also from the zone of another workspace.
A saved process that ended starts again with its retained terminal state.
An unsaved process that ended starts again under its ID; a shell starts
with nothing typed into it. When purge has removed its record, the record
comes back from the layout first. A saved process with `multi=on` that
another zone shows starts a new process from its launch recipe, named
`NAME-2`, `NAME-3`, and so on; a load again takes that process. A name
with no process becomes a new shell with that name. Panes in the zone that
are not in the layout detach and keep running.

Each zone remembers the layout last loaded or saved in it. When `backmux
shell` starts as the machine's first workspace, it loads each zone's
layout into that zone, and that shell joins the layout of its zone. A
workspace that starts later loads no layout. Why: a second workspace that
loaded a layout would take the first workspace's processes or start
copies of them. Why the zone and not a setting: the person loads a layout
by going to a zone and loading it there, so the zone says where it goes
(2026-12-08).

The Record Manager (Ctrl-Space r, or Records on the bar) lists the layouts
on its Layouts tab, with the zone each one is loaded in, and the zone that
loads it at start when that zone shows another layout now. A linked machine's layouts follow, as `name@machine`:
Enter or `backmux layout load <name>@<machine>` attaches that machine's
running terminals into the zone in view and starts nothing. Saved here,
such a pane is this machine's own pane of that name, and the layout file
names the process it came from in a `from` line. Its status line says which layout the zone in view holds
and whether panes were added, removed or moved since the save. See
`backmux help layout`.

**One way to name a pane.** Every command takes a label as a target
(`backmux msg 2C "..."`, `backmux peek 1B`, `backmux peek w2`), read from the terminal it runs
in or the only one showing panes, as well as a process name or id by the
shortest prefix that is unique (`backmux help targets`); `backmux swap` and
the compositor's requests resolve the same way. An exact name or id wins; anything that could mean
two things is refused, naming both. Ids start with a letter, so a word
starting with a digit is never an id. A window's number alone names a pane
only while it is alone in its window; for a split window the error names
the labels to use. Outside every workspace, with several running, a label
must name its zone (`w2Cz3`); see `backmux help swap`.

**backmux NAME.** A lone word is, in this order, a command, a process by
its whole name or ID prefix, a linked machine's process by its whole name
(no machine after it), a program on PATH, a remote machine (its login
shell), a saved layout (loaded into the zone in view), then the unique
start of a command, process, linked process or machine name
(`backmux help targets`). A program wins over a machine of its name, since
a machine can be renamed and a program cannot. Typed in a pane that a
workspace shows, `backmux NAME`, or a program with its arguments, opens in
a new pane, in that pane's current folder, and becomes the active pane;
the pane it was typed in stays. When it ends, the focus goes back to that
pane. Why: typing `backmux` before a command asks for a pane of its own; to
run it in the same pane, run it without `backmux`. A process already shown
becomes the active pane where it is. In a pane of a linked machine's
process, `backmux NAME` starts on that machine and opens in a new pane of
the workspace that shows the pane, over the link; a layout of that machine
loads there as `NAME@MACHINE` loads.

**backmux connect ADDRESS.** `backmux connect [USER@]ADDRESS [-u USER] [-k]
[-p PASSWORD]` signs in with ssh to a host name, domain name, or IP address,
saves the machine as a remote machine under the host name it reports (`-2`
after a name another machine has), and opens its login shell as `backmux
NAME` does. One connection signs in, and stays open for a minute as a
shared ssh connection, so the password is asked once. It adds this
machine's public key (made first when `~/.ssh` has none) to the machine's
`~/.ssh/authorized_keys`, with the comment `backmux:USER@HOST`, unless
`backmux config set autokey off`; `-k` adds it even then. Why by default:
without a key, backmux cannot start processes on the machine. When a key signs in, the shell is a terminal
process on the machine (`--host NAME`); otherwise it is a plain ssh session
here. `-p` answers ssh's password question through `SSH_ASKPASS` and
accepts a new host key without asking. Why a command of its own:
`backmux NAME` never tries a word as an address, so a mistyped name is not
sent to ssh.

**Several workspaces.** A workspace is a terminal that shows panes:
`backmux shell`, or an attach after a Ctrl-Space key, until it is a plain
attach again. The workspaces on a machine share one map. A workspace that
starts while another runs moves its panes to an empty zone and shows that
zone. Two workspaces never show the same zone: a move into a zone that
another workspace shows takes it, and that workspace moves to the zone this
one left, with a notice. A zone's panes, sizes and layout are the same in
every workspace. Processes in a zone that
no workspace shows keep running. When a workspace exits, another workspace
can show its zone and connects to the panes there. If every zone is in use,
a new workspace keeps a map of its own.

The workspace that has run longest is the primary. Its map is the machine's
map. `backmux swap` and `backmux layout`, run outside every workspace while
several run, act on the primary. A `backmux shell` that starts while another
workspace runs joins the shared map and loads no layout. The design, and
what is not built yet, is in
[linked-workspaces.md](linked-workspaces.md).

## Name bars and prompts

With Info on (Ctrl-Space i, or Info on the bar), each pane has a name bar on
the line above it: the window's `[|]` or `[-]` (on the window's first pane
on screen, when a click on it changes the screen; in a view larger than 2
by 2, the view's, on the first pane on screen), its label in the base (`1A` - the same in every view) and state (LOCKED, ZOOM, the active mode)
at the left, its name in a box in the middle, and at the right what it runs,
with its CPU and memory (its terminal's foreground job: a harness started
from a shell is what is busy, not the shell). What it runs is the agent
harness, in its color (below); else the program its terminal runs in the foreground, in
grey (`nano` started from bash shows `nano`, and `bash` again when it exits);
else the program it was launched with. The bar sits on the split line where there is one, so it costs a row
only at the top of the screen. Why: the name is what `msg`, `attach` and every
agent take, and status belongs in one steady place per pane; nothing else
puts names on the screen (no names on attach, focus or click).

An agent harness's name shows in its color; on the active pane's name
bar it shows in its selected style, bold on its color. The windows panel
uses the selected style for an agent pane's top line, or for its whole box
when it has room only for its name (`src/console/mux_agent_color.c`). A program that
is not an agent keeps the default colors.

| Agent harness | Text color | Selected (text on background) |
|---|---|---|
| claude | 208 | 16 on 208 |
| gemini, agy, antigravity | 39 | 231 on 27 |
| codex | 42 | 16 on 35 |
| copilot | 141 | 231 on 92 |
| cursor, cursor-agent | 45 | 231 on 24 |
| aider | 178 | 16 on 178 |
| opencode | 203 | 231 on 160 |
| goose, cline | 51 | 16 on 51 |
| any other agent (pi, hermes, crush, one named with `--agent`) | 226 | 16 on 220 |

The colors are indexes in the 256-color palette.

The × at the right end of a name bar ends that pane's process, as
Ctrl-Space k does for the active pane. A shell waiting at its prompt ends
at once. Any other program asks "End NAME? y/n" in the name box first: y,
or a second click on the ×, ends it, and any other key or click keeps it.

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
| `[N]` green | Running terminal processes | The Record Manager's Running tab, at the first running terminal |
| `[N]` blue | Running processes without a terminal (`-i`, servers) | The Record Manager's Running tab, at the first of them |
| `[N]` red | Ended processes | The Record Manager's Ended tab, at the first ended process |
| Your chat name | Chat: highlighted while open, red with a count while messages wait | Open or put away chat. Right-click: type a new chat name (a text field); Enter renames you at once, and messages to the old name still arrive until the workspace ends. |
| Info | Highlighted while name bars are on | Name bars on or off |
| Maps | Two maps of 3 by 3 dots next to Info: the windows in view of that zone, then the zones in view | |
| Active pane | Shown when Info is off: the active pane's address and name | |
| Window numbers | Windows with panes; those in view highlighted (1, 2 or 4) | Go to that window |
| Records | Highlighted while the Record Manager is open | Open or close the Record Manager |
| Sort, Spread, Pack | The view; highlighted while on | Toggle it |
| Slide | Whether the view slides when it moves | Toggle it (kept in the config) |
| Zoom, Lock | Always shown; highlighted while on, for the active pane | Toggle |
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
there, with its unsent draft. Conversation entries are recorded under the
store's `chat/` directory and replayed when the window opens. A draft is
lost when its compositor ends. Window geometry is local to each compositor.
Neither is saved in a layout.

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
