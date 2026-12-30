# Interactive controls

[Docs index](index.md) | [Product model](backmux-identity.md) | [Shell and chat](shell.md) | [Glossary](glossary.md)

Backmux attaches one terminal process initially. Panes are added when you
start a shell with Ctrl-Space Enter, start `backmux interface` with
Ctrl-Space /, or attach a process from the Record Manager. The attach
client composes the panes, name bars, the bar along the bottom, help panels,
and the chat window; each process's broker continues to maintain its screen
and handle control requests.

`backmux shell` is the exception to "one process, plain attach": it opens on
a cleared screen of its own (the alternate screen, so the lines from before
come back on leaving). The first shell shows a shortcut guide.
Press `Ctrl-Space c` for chat, `Ctrl-Space /` for the agent interface,
or `Ctrl-Space r` to select a running ACP broker and attach with Enter.
These controls also work with brokers listed by linked machines.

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
| Paste image path | Ctrl-Space I | Save a clipboard image as a private PNG on the machine where the program runs and insert its path without pressing Enter. |
| Send Ctrl-V | Ctrl-Space v | Send Ctrl-V to the active program when the terminal emulator intercepts that key. The program handles clipboard access. |
| End process | Ctrl-Space k | Close the active pane and end its process. Click `[x]` for a specific pane. An idle shell exits immediately. For running programs, Enter confirms and Esc cancels. The process record stays. |
| Leave the panes | Ctrl-Space x | Detach every pane at once and return to the invoking terminal. Every process keeps running. |
| Open or hide chat | Ctrl-Space c | Open chat, focus it if visible, or hide it when it already has keyboard focus. Esc returns to the recipient list. Esc there hides chat. |
| New shell | Ctrl-Space Enter | Start your shell in the active process's directory, in the active process’s pane at its first free subquad in the order A, D, B, C, else in the next pane, else in the next zone no other terminal shows (see Placement). |
| New pane (interface) | Ctrl-Space / | Start `backmux interface` in the active pane's directory, placed the same way as Ctrl-Space Enter (see Placement). |
| Attach a pane | Ctrl-Space [ | Open the Record Manager's Running tab at the first running terminal; Enter attaches the selection (see Placement). Ctrl-Space ] detaches a pane. |
| Attach here | Ctrl-Space h | Select a running session and press Enter to bring it to this pane. Its old slot becomes free. The replaced process keeps running detached. Esc cancels. |
| Record Manager | Ctrl-Space r | List every process record, log, and recording: attach a running process, launch an ended one, play a recording, export, set Keep Running and which logs and recordings purge keeps. |
| Save the layout | Ctrl-Space s | Save the zone in view over its layout. In a zone with no layout, ask for a name, as Ctrl-Space S does. |
| Save under a name | Ctrl-Space S | Save the zone in view as a new layout. |
| Layouts | Ctrl-Space r, or Records on the bar | On the Layouts tab, Enter loads a layout, a sets or clears a startup default, and e edits a layout. Press s to save over it or n to save a new layout. Press d or Delete twice to delete the layout. |
| Command help | Ctrl-Space ? | Display the prefix-command reference. |
| Select adjacent pane | Ctrl-Space, then an arrow | Select the pane that way. The arrows keep selecting until Enter, Esc, or another key. |
| Move process | Ctrl-Space m | The arrows move the active process one subquad, into the next zone at a zone's edge, and 1–9 send it to a pane, until Enter, Esc, or another key. |
| Show a pane | Ctrl-Space 1–9 | Show that pane of the zone on screen, if it has processes. |
| Select a zone | Ctrl-Space t | Open or close Terminal zones; arrows go to the zone beside, and 1–9 to that zone. Click a zone to switch. An occupied zone asks for confirmation. |
| Go to a pane | Ctrl-Space g | Open the list of panes and go to one by name. |
| Open a pane | `backmux open [--name N] [--cwd DIR] CMD` or `backmux open TARGET` | Launch a terminal process or attach/relaunch an existing terminal record into the next free pane slot of the active terminal (works outside a pane too, targeting the only or primary terminal). |
| Swap places | `backmux swap A,B` | Two labels, names or ids. There is no key: Ctrl-Alt-arrows and the Window Panel move processes on the screen. |
| Zoom | Ctrl-Space z | Toggle between the active pane alone and the full view. Resizing the terminal keeps the zoomed pane in view. Zoom follows selection and stays on when you move a pane. Zoom turns off when one pane is left. |
| Window size | Ctrl-Space Z | Open or close the zoom bar, a small floating window in the lower right: Left and Right change the window's width, Up and Down its height, each 1 to 6 subquads; Esc closes it, and a drag on its title bar moves it. A change of size ends zoom. A terminal too small for the size chosen shows the largest window that fits and says "room for W×H at most". The bar's size box shows the size, such as ` 2x2 `. |
| Bottom bar | Ctrl-Space b | Hide or show the bar along the bottom. |
| Info | Ctrl-Space i | Hide or show every pane's name bar. |
| Animation speed | Ctrl-Space p | Drag the slider or use Left and Right. Backmux saves the percentage for the current zone. Each zone inherits `fx-speed` until you set its speed. |
| Effects menu | Ctrl-Space e | Ctrl-Space e opens Effects in a full-screen console built with effects. Press f, s, h or b for flurries, snow, heavy snow or a blizzard. Use Left and Right for 20–500% snowfall. Press r for rain, d for a thunderstorm, w to follow local weather, o to end precipitation, m for a snowman, t to thaw accumulated snow, l for Living Type, v to hide or show effects without clearing accumulated snow, or x to clear the scene. In a shell, drag settled snow with the right button to roll it. Esc or a click outside closes the menu. |
| Rename process | Ctrl-Space n | Rename the active pane's process. When the title shows a broker, Rename view changes the interface process name and leaves the broker name intact. |
| Save process | Ctrl-Space ; | Save the active pane's process for reuse. On a saved process, update its saved launch record at once (the shell's folder and what runs in it), with no prompt. |
| tmux layouts | Ctrl-Space Alt-1 to Alt-5 | Arrange the active process’s pane as tmux's preset layouts do, with the active process as the main one: Alt-1 even-horizontal (2 processes side by side), Alt-2 even-vertical (2 stacked), Alt-3 main-horizontal (the main process across the top, up to 2 below), Alt-4 main-vertical (the main process on the left, up to 2 stacked on the right), Alt-5 tiled (up to 4). The pane's dividers go to its middle. A process stays in its pane, so a pane with more processes than the layout shows is left as it is, with a notice. Zoom turns off. |
| Equal splits | Ctrl-Space = | Divide the expanded area of each pane evenly at its internal dividers. Press again to restore custom splits. |
| Pane lock | Ctrl-Space \\ | With lock on, pass Alt-arrows, Ctrl-Alt-arrows, and Shift-PgUp to the pane's program. Prefix commands remain available. |

When space allows, `REC` on the bar shows the disk space allocated to
terminal recordings in the process store.

`--detach-keys` changes the detach sequence. A two-key sequence also supplies
the compositor's prefix and detach key. Other compositor command keys retain
their listed meanings.

## Playback and scrollback

Open the **Record Manager** with Ctrl-Space r, Records or a counter on the
bar, or `backmux manager`. In the terminal, Records on the bar closes it
again. A press outside it also closes it, except while an editor page is
open or a layout name is being typed. It shows a grid with a row for each process record, and
for each log or recording with no process record, on five tabs:

| Tab | Rows |
| --- | --- |
| Running | Running terminals and running processes without a terminal. |
| Ended | Ended processes, and logs and recordings with no process record. |
| Saved | Saved processes, running or ended; each also shows on Running or Ended. |
| Layouts | Saved layouts and their default zones. `backmux manager` has no Layouts tab. |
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
| `e` | Open the process record page in place of the grid: Name, Shell, Program, Arguments, Working folder, Environment source, and Multiple instances, then the environment overrides by name and, for a process started with `--host`, its machine, which no field changes. Up and Down (or Tab) move between fields, which take the text-field keys below. On Working folder, press Ctrl-O or click `[ Browse… ]` to open the Folder Browser (`Select Folder`). Space switches Multiple instances, and steps Shell through Off and the installed shells (`/etc/shells`, then `pwsh` when it is on `PATH`). A field that fails its check shows why on the line under it, starting with `!`, and Enter saves nothing until it is corrected; Esc closes the page without changes. An empty Working folder means the active pane's current directory at each launch. Arguments are read as a shell reads them, without expansion: `"two words"` is one argument. Saving runs `backmux manager set` or `unset` for each field that changed, the name last. |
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

In playback, click Search or press `f`. In a live pane, press **Ctrl-Space f**.
Right-click a scrolling region to search its history. Type a phrase with
spaces. Case and common punctuation are ignored. Insert or a click hides
similar rows. Delete or Ctrl-Z restores the last group. Backspace erases a
character, then restores a group when the query is empty. Enter jumps to
the matching frame. Ctrl-C closes search.

For a [chaptered HTML export](../player-demo/README.md), press `x`, mark a
range and press `a`. In HTML Chapters use `r` to rename, `+` or `-` to
move, Delete to remove or `c` to include the latest mux recording.
A blank title uses the chapter number. Press `a` to choose another
recording and repeat `x`, `a`. Use `l` in clip selection to reopen the
list. Enter in the list opens Save Export. The clips share a timeline.
The LCD, recorded pointer, live client and search are separate choices.
Ctrl-Space R cycles mux capture through screen, screen with effects, and
off. Open Ended in Record Manager to find `compositor_<pid>`.
For a demo with effects from the first frame, use `backmux shell --record-compositor-fx`.

To replay effects independently of the screen capture, start an effects-enabled
console with `BACKMUX_BEHAVIOR_SIDECAR=/private/path/demo.pinot`. Backmux appends
to `demo.fbeh` and uses that file for native playback. Choose a private location
because the track includes text from the displayed console. Set the variable to
`1` for live following without a disk writer and native playback from each pane's
own track. Leave it unset for ordinary terminal playback. Web operators can add
`behavior=1` to the query string to follow a recording in the store.
Scrubbing requests the selected frame and its timing information. Returning
to live playback resumes updates as new effects arrive.
See [FluiTTY recording and HTTP access](fluitty/integration.md#behavioral-recording-and-playback).

For an ACP conversation, select the broker in Running or Ended.
Press `p` to play the masked prompts, replies and tool titles.
Press `x` to export. For a recording, the export starts with clip
selection on the playback bar: all of the run is chosen, the bar filled
between the clip's start and end, and the Clip Selection window in the
middle of the screen lists the keys. The first key or press hides the
window; `?` shows it again. A press on the bar takes the clip's start or
end, whichever is closer to the press, moves it there, and a drag goes on
moving it: with the clip at 85% to 95% of the run, a press at 80% moves the
start. From the keyboard, Space switches between moving the start and the
end; the start moves first. Left and Right move it slowly, as in playback:
a press starts it moving that way, another press speeds it up, and the
other key slows and stops it. Up moves it back one block, a column of the
bar, and Down forward one block. The start and end do not cross. `[` and
`]` change runs and choose all of the new run. Enter confirms the clip and
goes on; Esc cancels the export. HTML and MP4 export the clip; an archive
holds every run, and an output log the whole log. Choose a file type with
Up or Down, then press Enter. On Save Export, edit Filename and Destination
or open the reusable Folder Browser (`Select Folder`) with `[ Browse… ]`.
`Select Folder` supports pasted paths, `Tab` path completion, `Left` or
`Backspace` for parent folder, `PgUp`/`PgDn` scrolling, hidden folders, and
`New Folder`. For HTML exports, Save Export configures initial playback
speed (`0`, or `0.0001` to `100` forward or reverse), initial font size
(`Fit` or `8` to `128`), CRT view, Autoplay, and Loop playback. It also
toggles each of the seven Visible Player Controls (`Playback controls`,
`Scrubbing bar`, `Playback speed`, `Jog control`, `Font size`, `Time
display`, `CRT control`). A successful save updates the remembered
destination and preferences (`export-dest`, `export-crt`, `export-speed`,
`export-font-size`, `export-autoplay`, `export-loop`, `export-controls`).
Esc goes back a step. Use an absolute path in Filename to save outside
Destination. HTML and MP4 show a progress bar. Press Esc to hide the dialog
while the export continues.
See `backmux help manager` for CLI operations and export formats.

Press Ctrl-Space followed by `,` to open playback at the end of the active
pane's recording. Playback opens paused. Press comma again to rewind at
1×. Space pauses or plays forward at 1×. At the end, Space plays from the
beginning. Esc returns to the live pane.

`,` plays in reverse and `.` plays forward. From a pause either key starts
at 1× in its direction. Left and Right start at 1/128×. Each press in
the current direction doubles the speed up to 1024×. The opposite key
halves the speed, then pauses after 1/128×.

Press `?` to rewind at 8×. At the beginning it rewinds from the end. Up pauses one
progress bar column earlier and Down pauses one column later, as in clip
selection. Press `h` in pane playback for controls.

Click Jog or press `j` to open the speed control. Drag left of center
to rewind or right to play forward. The center pauses playback. The first
position on either side plays at 1/128×. Jog uses exactly 37 columns. The
18 positions on either side double up to 1024×. Each 1× mark sits eight
columns from the center. Use the keys in narrower panes. Press Esc to close Jog.

IdleSkip starts Off. Open Jog and drag the IdleSkip slider or use `-` and
`+` to choose 1/16, 1/8, 1/4, 1/2, 1, 2, 4, 8 or 15 seconds. Drag to the
right end to turn it off. In the HTML player, open Settings and use the
IdleSkip slider under Jog. If the time between recorded updates exceeds
the setting, playback skips all intervening empty beats in either direction.
At 2s a two-second gap plays in full. A longer gap jumps directly to the
next update after the active beat. At 1/16s every empty beat is skipped.
Seeking and the timecode still use the original timeline.

The bottom row shows playback controls, the direction and speed or
`PAUSED`, the timecode, the progress bar, Jog and Search. Record Manager
also shows the run number when there are several runs. The progress bar
fills in eighths of a column. Rewind and Forward do what `,` and `.` do.
Play starts forward playback at 1×. A
click on the timecode, or `t`, switches it between elapsed and remaining
time. Press or drag on the progress bar to seek and pause. In pane
playback, the progress bar ends where the recording ended when playback
opened, and that end moves only when the playhead passes it. Seeking and
the remaining time use the same end. Why: a pane that goes on printing
makes its recording longer during playback, and a bar measured against the
whole recording jumped back each time playback read the recording again.
Narrow panes omit some controls. The keyboard shortcuts still work.
Jog needs 37 columns and four rows. The IdleSkip slider uses a fifth row.
Home pauses at the start of the recording, and End at its latest moment.
Playing forward pauses when it reaches the latest moment, as does a drag
to the right end of the progress bar; playback stays open until Enter,
Esc, or q returns to the live pane. Why: leaving on its own took the
person out of playback while they were watching.

Playback shows the cursor at its recorded position when it fits above the
controls. A cursor hidden by the program stays hidden. A blinking cursor
switches phase every half-second of recording time. Its blink follows the
playback speed and freezes when playback pauses.

In an interface pane, enter `/help` for the interface guide.
Use `/help keys` for shortcuts or `/help cli` for command-line help.
PgUp and the mouse wheel scroll the interface transcript.
Home moves to the beginning while reading. End or Esc returns to live output.
Typing returns to the prompt and keeps any draft.

In a shell pane, press Ctrl-Space followed by PgUp to scroll back one page. Shift-PgUp also
works when pane lock is off. In the terminal, Shift-wheel scrolls back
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

Paste with your terminal's paste shortcut. In Windows Terminal, use Ctrl-V
if it is bound to Paste. For an image without text, Windows Terminal can
[send an empty bracketed paste](https://github.com/microsoft/terminal/blob/main/src/cascadia/TerminalApp/TerminalPage.cpp).

Backmux then reads the clipboard image on this machine, saves it as a PNG
where the pane's program runs, and pastes the path. Claude Code and Codex
attach an image from its path. Gemini CLI gets `@path`. The program must have
bracketed paste enabled. Codex on this machine gets Ctrl-V instead and reads
the clipboard itself. Text pastes keep their contents.

The program can run:

- on this machine
- on a [linked machine](remote.md#linked-machines), or on a remote machine
  after `--host`. Backmux copies the image with the machine's command, or over
  the link when this machine has no command for it. The copy over a link needs
  this version of Backmux on both machines.
- on the host of an `ssh` session you typed in the pane. Backmux connects to
  the same destination with the same connection options. The host must accept
  a sign-in without a password prompt.

A second `ssh` typed inside that session, and a container, are not reached:
the path then names a file on the first host. A plain `backmux attach`
outside a Backmux terminal passes pastes through unchanged.

If the clipboard has no image, Backmux says so, and a program on this machine
gets the empty paste. If the terminal sends no event, press **Ctrl-Space I**
(uppercase I). It pastes an image path in any pane, including a shell.
Ctrl-Space v sends Ctrl-V to the program. Backmux does not press Enter.
Changing focus or the foreground program cancels a pending paste.

On WSL, Backmux tries Windows PowerShell first. Linux clipboard readers
require `wl-paste` or `xclip` with PNG data and `timeout`. Images go to a
private directory under `/tmp` on the program's machine. The next image paste
there removes images at least 24 hours old. Paths may appear in recordings.

## Open links

Ctrl-click a web address (`http://` or `https://`) in a pane to open it in your
browser, also when the program uses the mouse. A link a program made with
OSC 8 opens the address it gave, whatever its text. Otherwise an address in
the text is read whole when it wraps onto the next row, and brackets and a
full stop around it are left out. On
WSL, Windows opens it through interop
(`/mnt/c/Windows/System32/rundll32.exe`, by its full path, not from `PATH`);
on macOS, `open`; elsewhere, `xdg-open`. With one pane, the terminal shows the
program directly, so your terminal's own link handling applies
(`src/console/mux_url.c`, `src/screen/links.c`, `src/platform/open_url.c`).

## Select and move processes

| Keys | Operation |
| --- | --- |
| Alt-arrows | Select the adjacent process; at the screen's edge, move the window one subquad (half a pane), even onto an empty pane; at a zone's edge, onto the pane across the border in the next zone; and select the process that comes into view. |
| Ctrl-Alt-arrows | Move the active process one subquad, into the next zone at a zone's edge; a process in the way trades homes with it (base layout only). |
| Ctrl-Space, then arrows | Select as Alt-arrows do, until Enter, Esc, or another key. |
| Ctrl-Space m, then arrows | Move as Ctrl-Alt-arrows do, until Enter, Esc, or another key. 1–9 send the process to that pane of the zone on screen, if it has a free subquad. |
| Ctrl-Space 1–9 | Show that pane of the zone on screen. An empty pane is not shown. |
| Ctrl-Space t | Open or close Terminal zones, as its map on the bar does; arrows and 1–9 go to a zone, and Esc closes the panel. |
| Ctrl-Space w | Open or close the Window Panel, as its map on the bar does. |

Selecting also works with zoom on.
Selecting never turns Ctrl-Space z's zoom off: the process selected is the
process zoomed.

Why two ways to the same arrows: some desktops and terminals take
Ctrl-Alt-arrows for themselves, and stock macOS Terminal does not send
Alt-arrows. After the prefix, Enter and Esc end selecting or moving and are
not sent to the program. Any other key ends it and is handled as usual:
typing after selecting a process goes to that process. A mouse press also ends
selecting. While the arrows move the process, Move on the bar is lit. With the
bar hidden, the active process's name bar shows NAVIGATE while the arrows
select, or MOVE while they move the process. Arrows with Shift held go to the program.

When the active process is locked, Alt-arrows and Ctrl-Alt-arrows go to its
program. Alt-arrows also go to the program when no process lies that way in
the zone. The terminal
must encode an Alt-arrow sequence recognized by Backmux. Backmux passes
Escape-b and Escape-f to the program.

The dividers sit evenly across the screen until dragged: a process's size
follows from the subquads it holds in the window. Each window (its place and size)
keeps its own divider positions, as a ratio for each column and row of
subquads. Each band of processes has its own dividers, and a pane that grew
keeps the split between its processes. Drag a divider with the mouse to change
the ratios on each side of it, in this window only; no other divider of the
band moves. Drag where two cross to move both. The positions stay until
changed, and a layout saves them. Press a divider twice to even out its
two sides. Click `=` or press Ctrl-Space = to switch between equal and custom splits.
Equal splits divide the full width or height of each expanded pane at its internal dividers.
A press on a name box renames; it does not drag.

## Add and select processes

Ctrl-Space Enter starts a shell. Ctrl-Space / starts `backmux interface`.
Use the Record Manager (Ctrl-Space r) to attach a running process.

Click a process or shell to focus it. Ctrl-Space g lists attached
processes. Use Up or Down to select one and Enter to focus it.
Esc closes the list.

## Placement: the map, homes and the base

The **window** is the part of a zone the terminal shows. Each of the
nine zones has nine **panes** numbered 1–9 in reading order. Each pane
has four **subquads** arranged A and B above C and D.

Each process or shell has a home subquad. Its label combines the pane
number and subquad letter. For example, `2C` is the bottom left of pane
2 in the current zone. Use `2Cz3` for that position in zone 3. Commands
also accept `w2C` and, for the only process in pane 2, `w2`. Layout files
store the zone first, as in `32C`. See [Map rules](map-spec.md).

**Homes.** Each process has one home subquad, and the processes of a pane cover all
of it. A free subquad goes to its row neighbour or its column neighbour when
only one of them is a process's home. When both are, the pane's setting
decides: V gives it to the column neighbour, H to the row neighbour. When
neither is, the process at the diagonal subquad takes it. So one process fills its
pane, and no shape is stored. Why homes and not stored shapes: a split, a
process leaving and a move are then one rule, and a layout is a list of processes
and their subquads.

**V and H.** Each pane has its own setting. V (the default) makes
full-height columns, and H full-width rows: with processes at A, B and D, V
gives C to A, and H gives it to D. The name bar of the pane's first process
on screen shows `[|]` for V or `[-]` for H in a box before the label, while
Info is on; a click switches it. It shows only where that click changes how
the processes are divided: for most panes, when the pane has two processes on a
diagonal, or three. A pane with no processes goes back to V.

**The window.** The screen shows 2 by 2 subquads, or any width and height up
to the whole zone (6 by 6) as chosen with the zoom bar, and moves one subquad at a
time, which is half a pane, within one zone. A terminal too small for
the size chosen shows the largest window whose subquads are at least 20 columns
by 6 rows. Processes fill their own pane first. Each pane then expands as
a rectangle into empty panes. Panes with a home inside the window get
first choice of empty space. The `[|]` control prefers vertical expansion
and `[-]` prefers horizontal expansion. The control appears when switching
directions would change the layout. For example, in a 3×3 window with
processes at 1A, 1B, 1D and 5A, pane 5 can expand up or left.
When pane 5 expands left, pane 1 expands across the top. Its internal
split uses the full width, so 1A and 1B get equal widths in equal mode.
See [Residency and pane expansion](map-spec.md#residency-and-pane-expansion)
for the expansion order and examples.
Only a screen with no process on it says "No processes here". A process is drawn whole, fitted
to the subquads it has in the window. While no
process is on screen, typed keys reach no program.

**Where a new process goes.** Ctrl-Space Enter and Ctrl-Space / put a new process
in the selected pane: the active process's, else the one at the window's top left.
It takes the pane's first free subquad in the order A, D, B, C, and with
the pane full, the next pane's, by number, round to pane 1. With
the zone full, it goes to the next zone by number that no other terminal
shows, and the window goes with it. Why A,
then D: the second process goes on the diagonal, so the pane's `[|]` or
`[-]` decides at once whether the two stand side by side or one above the
other; B before C keeps A the pane's full height under `[|]`. The map holds at
most 96 processes, for all the terminals that share it; past that, a new process
is refused with "all 96 processes are open: detach one (Ctrl-Space ]) to open
another".

**Bring a process into your zone.** Press Ctrl-Space r, select the running
process in Record Manager and press Enter. For a process outside the
window or on a linked machine, Backmux checks visible free subquads,
then the rest of the zone. Both passes visit panes 1–9 in order and
try A, D, B, C in each pane. An offscreen placement shows the address
and leaves your window and keyboard focus in place. If all 36 homes
are occupied, the process stays where it was.

**Local attachments.** Backmux checks free subquads in the active
pane in A, D, B, C order, then tries the next pane. Existing processes
and shells keep their places. If you open an empty window, the new
attachment goes there. Selecting a visible process gives it keyboard
focus in its current pane.

**Moving a process.** Ctrl-Alt-arrows (or the arrows after Ctrl-Space m)
move the active process one subquad. At a zone's edge the process crosses into the
next zone, and the screen follows it there. A process in the way trades
homes with it. Only the map's outer edge stops a move. With a layout saved or loaded, a process that was only passed
over goes back to its saved home when the moving process leaves it, so only
the process where the move ends has traded. Why: saving is what says where
things belong. Slide animates moves within a zone. The window switches
zones immediately.

**Swap.** Two labels: processes there trade homes, and a process sent to a free
subquad makes it its home. `backmux swap` takes labels, names or ids (see
below).

**The map panels.** The two braille maps on the bar open the Window Panel
(left) and Terminal zones (right); a second click closes a panel. Both are
floating windows with a title bar, as chat is, and both can be open at
once beside chat. Drag a title bar to move a panel, and click its × to
close it. A moved panel opens where it was put until the terminal ends.
Click a panel to give it the keyboard. Both panels can stay open.

**Window Panel.** Heavy lines outline the window or the zoomed process.
Click a subquad to highlight it in green.
The program strip and name stay inside the outline when it crosses a
process area. When only the name fits, the program color fills that
area even for a short name.

Press Enter to move the window to the selection. Drag the three blocks
at the top center to move the window. Drag the pair of blocks at any
corner to resize it while keeping the opposite corner fixed. Zoom hides
these handles. Drag a process or shell to another subquad
to move it. Drag a pane by its top border onto another pane to swap
their contents.

| Keys | Effect |
|---|---|
| Arrows | Move the cursor over the subquads. |
| `1`–`9`, then `a`–`d` | Move the cursor to that pane, then to that subquad; a process's label (`3D`) is typed as it is shown. |
| Enter | Move the window's top-left corner as close to the cursor as the zone allows. |
| Shift+arrows | Change the window's size. Against the zone's edge, the window grows the other way. |
| `/` | Toggle the pane's `[\|]` or `[-]`. |
| `\|` or `\` | Set the pane's control to `[\|]`. |
| `-` | Set the pane's control to `[-]`. |
| `]` | Cut the process under the cursor. Its subquad shows halftone blocks; the process keeps running. |
| `[` | Paste the cut process at the cursor; a process there trades places with it. |
| `z` or `t` | Go to Terminal zones. |
| Esc | With a cut held, cancel the cut. Otherwise close the panel. |
| `?` | Show the panel's keys. On Terminal zones, `?` shows its keys too. A click on **(?) Help** on the Window Panel's title bar, or **(?)** in Terminal zones, does the same. |

The control keys act on the pane under the cursor: `1/5/` toggles
panes 1 and 5, and `1|5-` sets pane 1 to `[|]` and pane 5 to `[-]`.

A right click on a process in the Window Panel opens its menu, for that
process whether it is active or not: **Zoom** (or **Zoom off** on the zoomed
process), **Info** (the Record Manager on its row), **Edit** (the process
record page for its launch record), **Save** (as Ctrl-Space ;), **Detach** (as
Ctrl-Space ]), and **Kill**, which sends SIGKILL at once with no question;
Ctrl-Space k ends the process more gently. Up, Down and Enter, or an
item's first letter, also choose; Esc or a press off the menu closes it.

**Terminal zones.** Ctrl-Space t, a click on the right braille map, or
`z` or `t` on the Window Panel opens it to the right of the Window Panel.
Each zone shows as 6 columns by
3 rows: a column per subquad across, a row per pane down, each cell's halves
the two subquads above each other. Each occupied home uses the program color from the Window Panel.
The bright green half block marks the selected subquad. Heavy lines outline the current zone.
Click a zone to switch to it. Clicking within the current zone moves
the cursor to a pane. Double-clicking also opens the Window Panel.
Press Enter in the Window Panel to move the window to the selection.
The arrow keys switch zones. A digit selects a zone and returns to the
Window Panel.

Selecting a zone in use opens a confirmation in Terminal zones. Check
the terminal dimensions. Press Y to swap or N or Esc to cancel. Enter
accepts the highlighted choice. A known local terminal defaults to Yes.
If its dimensions are unavailable, the default is No.

**Switching between the panels.** Ctrl-Space w and Ctrl-Space t turn a
panel on and off, as its map on the bar does. The keys that go from one
panel to the other (`z` or `t` on the Window Panel; 1–9, Enter or `w` on
Terminal zones) open the other panel as a temporary one if it is
closed: its map on the bar stays dark, and it closes when the keys go back.
A panel that is already open only takes the keys, and stays open. A click
on a temporary panel, or on its map, keeps it open.

**Move a process between zones.** Drag from the Window Panel into
Terminal zones. Dragging over the right map opens Terminal zones.
The first free subquad of the pane under the pointer flashes in the
program color, in A, D, B, C order. Release there to move the process.
A full pane accepts no drop. Dragging a pane by its top border moves
its contents together to an empty pane. You can drag back into the
Window Panel before releasing. The terminal stays in its zone.

**The grid.** The window moves one subquad at a time. At the default
size of 2×2 subquads, it can show one pane, parts of two adjacent panes,
or one subquad from each of four panes. Divider positions depend on the
window’s location and size.

**The slide.** Within a zone, Backmux applies the destination sizes before
moving the processes. This also applies to zoom, rotation and switching between
equal and custom splits. Hidden processes keep their last size. Dragging a
divider resizes the processes as you drag.

Ctrl-Space p opens the animation speed slider. Drag it or press Left and
Right to change the speed in the current terminal. Backmux saves the
percentage for future terminals. The logarithmic slider runs from
20% to 500%. The midpoint and default are both 100%.
The older names `slow` and `fast` select 50% and 100%. Backmux treats
saved values from 10 to 19 as 20 without rewriting the file.
Typing ripples run at three quarters of the storm speed. Use Slide on the bar or
`backmux config set slide off` to make changes immediate.

**Layouts.** A layout stores the current zone’s process names, IDs and
home positions, each pane’s split direction, the window’s position and
size, and adjusted divider ratios. Saving a layout also saves each
process’s launch record. A process unsaved since (`backmux manager unsave`) goes back
into the layout with its whole record, its launch recipe and ID, and
`backmux save` takes that record out again. `backmux rm` and `backmux delete` take the process out of every
layout and list the affected layouts on stderr. Purging a process record
leaves the layout intact. Ctrl-Space S or `backmux layout save <name>` writes a layout to
`~/.config/backmux/layouts/<name>`. Ctrl-Space s saves the zone over the
layout it holds. Saving a layout records the current home positions.

**One lead and a stack of workers.** The [team5](layouts/team5) and
[team6](layouts/team6) examples put the lead at 1A in the left half of the
terminal. Workers occupy 2A, 2C, 5A, 5C and 8A on the right. The sixth
worker occupies 8C. The window covers 4×5 or 4×6 subquads. Use a terminal
large enough to show the entire window.

Copy the example to `~/.config/backmux/layouts/` and edit the names to
match your processes. Run `backmux layout load team5` or
`backmux layout load team6`. Backmux moves running processes with matching
names into the layout. For each unknown name it opens a shell.
Loading the layout detaches other processes in the current zone.

A load replaces the zone in view and changes no other zone. It finds each
process by its ID, else by its name, and never starts a second
copy of a process, except for a record with `multi=on`. A running process
is taken from where it is shown, also from the zone of another terminal.
A saved process that ended starts again with its retained terminal state.
An unsaved process that ended starts again under its ID; a shell starts
with nothing typed into it. When purge has removed its record, the record
comes back from the layout first. A saved process with `multi=on` that
another zone shows starts a new process from its launch recipe, named
`NAME-2`, `NAME-3`, and so on; a load again takes that process. A name
with no process becomes a new shell with that name. Processes in the zone that
are not in the layout detach and keep running.

**Startup defaults.** Backmux starts with a shell. Saving or loading a layout
leaves the startup settings unchanged. Only the first terminal on this machine
loads the default layouts. Its shell joins the layout in its zone.
Each zone can have one default. Choosing another layout replaces that
default. A layout can be the default for only one zone.

1. Press Ctrl-Space r to open the Record Manager.
2. Open Layouts and select a local layout.
3. Press a or click the Default column. Backmux proposes the current zone for a new default or Off for an existing default.
4. To choose a different zone, press Space until the zone appears.
5. Press Enter to save or Esc to cancel.

Run `backmux layout default work 1` to set the default for zone 1.
Run `backmux layout default work off` to clear it. Both commands leave
the current panes in place. Check the AT START column in `backmux layout list`.

Older versions wrote `autoload-<zone>` whenever you saved or loaded a layout.
Backmux ignores those entries. Select any intended defaults again after upgrading.

A linked machine's layouts follow, as `name@machine`:
Enter or `backmux layout load <name>@<machine>` attaches that machine's
running terminals into the zone in view and starts nothing. Saved here,
such a pane is this machine's own pane of that name, and the layout file
names the process it came from in a `from` line. Its status line says which layout the zone in view holds
and whether panes were added, removed or moved since the save. See
`backmux help layout`.

**One way to name a pane.** Every command takes a label as a target
(`backmux msg 2C "..."`, `backmux screenshot 1B`, `backmux screenshot w2`), read from the terminal it runs
in or the only one showing panes, as well as a process name or id by the
shortest prefix that is unique (`backmux help targets`); `backmux swap` and
the compositor's requests resolve the same way. An exact name or id wins; anything that could mean
two things is refused, naming both. Ids start with a letter, so a word
starting with a digit is never an id. A window's number alone names a pane
only while it is alone in its window; for a split window the error names
the labels to use. Outside every terminal, with several running, a label
must name its zone (`w2Cz3`); see `backmux help swap`.

**backmux NAME.** A lone word is, in this order, a command, a process by
its whole name or ID prefix, a linked machine's process by its whole name
(no machine after it), a program on PATH, a remote machine (its login
shell), a saved layout (loaded into the zone in view), then the unique
start of a command, process, linked process or machine name
(`backmux help targets`). A program wins over a machine of its name, since
a machine can be renamed and a program cannot. Typed in a pane that a
terminal shows, `backmux NAME`, or a program with its arguments, opens in
a new pane, in that pane's current folder, and becomes the active pane;
the pane it was typed in stays. When it ends, the focus goes back to that
pane. Why: typing `backmux` before a command asks for a pane of its own; to
run it in the same pane, run it without `backmux`. A process already shown
becomes the active pane where it is. In a pane of a linked machine's
process, `backmux NAME` starts on that machine and opens in a new pane of
the terminal that shows the pane, over the link; a layout of that machine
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

**Several terminals.** A terminal that shows panes is
`backmux shell`, or an attach after a Ctrl-Space key, until it is a plain
attach again. The terminals on a machine share one map. A terminal that
starts while another runs moves its panes to an empty zone and shows that
zone. Each zone remembers its window position, requested size, grid
setting and pane layout while the shared map is running. A terminal
fits the window to the space available. A first visit to a zone without
a saved window uses the current window. Processes in unviewed zones
keep running. When a terminal exits, another terminal
can show its zone and connects to the panes there. If every zone is in use,
a new terminal keeps a map of its own.

The terminal that has run longest is the primary. Its map is the machine's
map. `backmux swap` and `backmux layout`, run outside every terminal while
several run, act on the primary. A `backmux shell` that starts while another
terminal runs joins the shared map and loads no layout. The design, and
what is not built yet, is in
[linked-workspaces.md](linked-workspaces.md).

## Name bars and prompts

Press Ctrl-Space i to toggle name bars. Each bar shows the pane label and state on the left.
The window split control appears when it can change the layout.
The process name sits in the center. The close control is on the right.
A heavier gray line marks the active pane.

The name uses the program colors from the Window Panel. Ordinary programs use white on dark green.
The table lists agent colors from `src/console/mux_agent_color.c`.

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

Click `[x]` or press Ctrl-Space k to end the process and close its pane.
An idle shell exits immediately. For running programs, Backmux shows a confirmation in the pane.
The dialog lists available program names. Press Enter or click Terminate to confirm.
Press Esc or click Cancel to keep the processes running.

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

The bar along the bottom (Ctrl-Space b hides it) is the mouse's way to what
the keys do. From the left:

| Item | Shows | Click |
| --- | --- | --- |
| Size box | Window size, such as `2x2`. Green while zoomed. | Open or close the zoom bar |
| `[N]` green | Running terminal processes | The Record Manager's Running tab, at the first running terminal |
| `[N]` blue | Running processes without a terminal (`-i`, servers) | The Record Manager's Running tab, at the first of them |
| `[N]` red | Ended processes | The Record Manager's Ended tab, at the first ended process |
| Your chat name | Chat: highlighted while open, red with a count while messages wait | Open or put away chat. Right-click: type a new chat name (a text field); Enter renames you at once, and messages to the old name still arrive until the terminal ends. |
| Info | Highlighted while name bars are on | Name bars on or off |
| Maps | Visible panes and the current zone | Open or close the Window Panel or Terminal zones |
| Active process | Address and name when Info is off and space permits | |
| REC | Recording size when space permits | |
| Records | Highlighted while the Record Manager is open | Open or close the Record Manager |
| Move | Highlighted while the arrows move the active process | Start or stop moving the process |
| Lock | Highlighted while the active process has pane lock enabled | Toggle pane lock |
| Slide | Highlighted when slides are enabled | Toggle slides and save the setting |
| `=` | Highlighted while equal splits are active | Switch between equal and custom splits (Ctrl-Space =) |
| `?` | Highlighted while keyboard help is shown | Show or close keyboard help |
| CPU, MEM, time | The machine's load and memory | |

Backmux shows notices for five seconds near the bottom of the active pane.
The bar keeps its layout while a notice is visible.

Toggles have two looks, on and off. When the terminal is narrow, items take
short forms (the least useful first), then the least useful go (the clock,
Lock, the machine's load), so what is left is always whole.

## Chat and display lifetime

Ctrl-Space c opens chat over the panes; when the active pane is an agent
harness, its conversation is the one shown. Chat lists terminal agents and running ACP brokers,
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
there is no command to save and restore a complete multiwindow terminal.
