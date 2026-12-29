# The map: how processes are placed, shown and moved

The rules below are implemented in `src/console/mux_shape.c` (homes, labels,
how a pane is divided), `src/console/mux_layout.c` (the window, zoom, new
processes), `src/console/mux_view.c` (the window's size and the screen's grid),
`src/console/mux_band.c`, `src/console/mux_split.c` and `src/console/mux_adjust.c` (the dividers), `src/console/mux_nav.c`
(selecting, moving),
`src/console/mux_take.c` (attaching a process),
`src/console/mux_panels.c` (the panels as floating windows, with
`src/console/floatwin.c`), `src/console/mux_map_panel.c` (the Window Panel), `src/console/mux_pane_menu.c` (its menu for a process) and
`src/console/mux_zone_panel.c` (Terminal zones). Both
panels draw their lines with `src/screen/lines.c`. The map tests in
`tests/test_map.sh`, `tests/test_pane_menu.sh`, `tests/test_view_size.sh`,
`tests/test_backmux.sh` and `tests/test_screen.sh` exercise them. See [Interactive controls](backmux.md) for every key.

Lines marked **(filled in)** are details the design did not state. They
were chosen so that the rules give one answer in every case, and they are
not confirmed: check them first.

## 1. Zones, panes and subquads

1. The map has 9 **zones**, 3 by 3. A zone has 9 **panes**, 3 by 3. A
   pane has 4 **subquads**, 2 by 2. The map is therefore 18 by 18 subquads.
2. Zones and panes are numbered 1 to 9 in reading order. The subquads of a
   pane are A (top left), B (top right), C (bottom left) and D (bottom
   right).
3. A subquad has coordinates (x, y), counted from 0 at the top left. Why the
   top left: a mouse click's column and row already count that way.
4. Zones are separate. The screen never shows two zones at once, and no
   process is drawn across a zone border. Why: overlapping zones gave no use
   in practice, and positions that cross zones were hard to follow. The
   keys still cross from zone to zone (sections 6 and 9). Why: someone who
   uses only the keyboard must be able to reach and arrange every zone.
5. A new terminal can start in another zone when zone 1 is in use.

## 2. Labels

1. A process's **label** names its home subquad: the pane's number and the
   subquad (`2A`, `2B`, `2C`, `2D`). Why no `w`: the person's choice,
   2026-12-08. Why the subquad always, as a capital: a label is never read as
   a number, a size, a PID or a process ID (lowercase hex). Commands also
   take `w` first (`w2C`), with the subquad in either case.
2. A label refers to the zone on screen. `z` and a zone's number after it
   name another zone: `2Cz3` is zone 3, pane 2, subquad C.
3. The name bars, the Go to pane list (Ctrl-Space g), the Record Manager
   and every command's `<target>` use labels.
4. `w` and the pane alone (`w2`) name a process only when the pane has one
   process. For a split pane, `backmux` asks for the subquad: "w2 has more
   than one process: say 2A, 2B, 2C or 2D".
5. The Go to pane list and the Record Manager show a process in another zone
   with its zone: `w1Az3`.
6. Files that programs read store a subquad as its zone, pane and letter,
   as in `32C`. These files are layout files and `chat/mux.<pid>`. For the
   subquad (x, y):

   ```
   zone   = 1 + 3 * floor(y / 6) + floor(x / 6)
   pane   = 1 + 3 * floor((y mod 6) / 2) + floor((x mod 6) / 2)
   letter = "ABCD"[2 * (y mod 2) + (x mod 2)]
   ```

## 3. Processes and homes

1. Each attached process or shell has one **home** subquad. No two processes share a home.
2. A subquad is **free** when it is no process's home.
3. A layout stores each process with its home, the H or V setting of each
   pane that has one, the window position and size, and adjusted divider ratios.

## 4. How a pane is divided

A pane with at least one process is covered completely by its processes. Each
free subquad of the pane goes to one process of the same pane:

1. Its **row neighbour** is the other subquad in its row. Its **column
   neighbour** is the other subquad in its column.
2. When exactly one of those two is a home, that process takes the subquad.
3. When both are homes, the pane's setting decides. With V, the column
   neighbour takes it. With H, the row neighbour takes it.
4. When neither is a home, the process at the diagonal subquad takes it.

Every process then holds a rectangle. Examples, for a pane with homes at A,
B and D, where C is free:

```
V: A takes C          H: D takes C
+-----+-----+         +-----+-----+
|     |  B  |         |  A  |  B  |
|  A  +-----+         +-----+-----+
|     |  D  |         |     D     |
+-----+-----+         +-----------+
```

With homes at A and D only, V gives two columns (A and C, B and D) and H
gives two rows (A and B, C and D).

**Split direction.** Each pane has its own setting. Vertical `[|]` is the
default. Horizontal `[-]` favors the neighbor in the same row. Click the
control to switch. The control appears when switching can change an
internal split or the direction of [pane expansion](#residency-and-pane-expansion).
Even a pane with one resident can have a useful direction control.
The Window Panel shows the control on the pane’s top border. With Info
on, the first visible name bar also shows it when space permits.

## 5. The window

1. The window shows W by H subquads, each from 1 to 6: 2 by 2, one pane's
   worth, unless the zoom bar (section 7, rule 3) chooses another size;
   6 by 6 is the whole zone. Its top-left subquad is (vx, vy).
   It moves one subquad at a time, which is half a pane. A terminal too
   small for the size chosen shows the largest window whose subquads are each
   at least 20 columns by 6 rows, and the size chosen comes back when the
   terminal grows. Each terminal has its own size; a layout saves it, and
   loading the layout chooses it again. Why: a large terminal has room for
   more processes at once, and each terminal shows its own zone.
2. The window stays inside one zone: vx is at most 6 − W subquads past the
   zone's first column, and vy at most 6 − H past its first row.
3. **Dividers.** Divider positions belong to the window (its top-left subquad,
   width and height), not to the zone: each window keeps a ratio for each
   subquad column and row, and a window never adjusted has even ratios
   (docs/view-redesign.md, section 8). The subquads in the window are cut along
   every line no process crosses, into bands of rows first, then each band
   into columns, and so on down; each band has its own dividers. The parts
   of a cut share its space by the ratios of the columns (or rows) they
   own: a column counts where a process held a subquad of it before any process
   grew, so a pane that grew keeps its split, and a column with no process
   in the band drops out, its ratio kept for when a process returns. Each process
   gets at least 4 cells across and 2 down. A drag on a divider changes the
   ratios of the columns (or rows) on either side, their sum the same, in
   this window only: no other divider of its cut moves. Two presses on a
   divider in quick succession give its two sides even shares. Ctrl-Space
   = switches between equal and custom splits. Equal splits bisect each
   expanded pane at its internal dividers. Dragging a divider restores the
   custom ratios before applying the drag. A
   layout saves the ratios of every adjusted window in the zone, one `split`
   line each, and loading it brings them back. Why per window: a drag in one
   window leaves every other window as it was, and a band's divider can sit
   off a subquad boundary without crossing a process.
4. [Residency and pane expansion](#residency-and-pane-expansion) determine
   which pane gets unused space. An empty window displays “No processes here”.
5. Backmux fits each visible process to its assigned rectangle. A process
   that leaves the window keeps its last size.

### Residency and pane expansion

**The pane expands as a rectangle. Its residents share the expanded area
according to the pane’s internal splits.** Touching the expanding edge
gives a process no extra share.

A process or shell is a **resident** of the pane containing its **home**
subquad. The window can include part of a pane while excluding a resident’s
home. Occupying another subquad leaves the home and address unchanged.

1. **Fill each pane internally.** Assign free subquads to residents using
   the rules in section 4. A resident whose home lies outside the window
   can still occupy the visible part of its own pane.
2. **Determine priority from home positions.** A pane with at least one
   home inside the window gets first choice of adjacent empty space.
   Such panes try both axes before panes with all homes outside the window.
3. **Expand whole panes.** Each turn adds one row or column of empty
   panes along a complete edge, clipped to the window. Within each
   priority group, try every pane’s preferred axis before the other axis.
   Vertical tries up then down. Horizontal tries left then right.
   Panes with a single resident whose home is visible start the turn
   order, followed by the other panes. Each group starts in pane number
   order. After a successful expansion, resume with the next pane.
   Try another arrangement if a choice would leave an unfillable gap.
4. **Divide the resulting area.** In equal mode, each internal divider
   bisects its expanded span, allowing one terminal cell for rounding.
   In custom mode, scale the saved split ratios to the expanded area.
   Dragging a divider changes the custom ratios. Ctrl-Space = switches
   between equal and custom splits.

**Example 1. Two residents share an expansion.** A 4×2 window starts at
1A. Pane 1 holds two shells at 1A and 1B. Pane 2 is empty. Both shells
keep half the available width in equal mode, even though only 1B touches
pane 2. The numbers below are process addresses.

```text
Before expansion         After expansion
+----+----+---------+    +---------+---------+
| 1A | 1B |  empty  |    |   1A    |   1B    |
+----+----+---------+    +---------+---------+
```

**Example 2. A visible process can have a home outside the window.**
A 3×3 window starts at 1D. Each position below represents one visible
subquad. Repeated addresses show the area occupied by the same process.

```text
After internal fill      After pane expansion
1D   2A   2A             1D   2A   2A
4B    .    .             4B   4B   4B
4B    .    .             4B   4B   4B
```

The home at 2A lies above the window. Its process still fills the
visible bottom half of pane 2. The home at 4B lies inside the window,
so pane 4 gets pane 5. The top band spans one row of subquads and the
bottom band spans two. Equal splits preserve that 1:2 height ratio.

**Regression tests.** The console assigns subquads in
[`mux_shape.c`](../src/console/mux_shape.c) and reports visible homes in
[`mux_view_fill.c`](../src/console/mux_view_fill.c). Rust assigns pane
rectangles in [`fill.rs`](../crates/backmux-app/src/fill.rs).
[`mux_band.c`](../src/console/mux_band.c) calculates terminal dimensions.
The following tests in [`test_view_size.sh`](../tests/test_view_size.sh)
check the sizes received by processes.

| Test | Expected result |
| --- | --- |
| `test_view_fill` | Two residents keep equal widths when their pane expands. |
| `test_view_four_equal` | All four residents keep equal splits as the window grows from 2×2 to 6×6. |
| `test_view_pane_expansion` | Pane 5 can expand up or left. Pane 1 retains its splits in either arrangement. |
| `test_view_clipped_home` | Pane 4 gets the lower two-thirds of the window while 2A remains visible. |
| `test_view_bands` | An expanded pane preserves a custom 2:1 width ratio. |
| `test_view_worker_stack` | The lead at 1A stays full height beside five or six evenly stacked workers. |

## 6. Selecting processes and panes

1. **Alt-arrow, when a process on screen lies that way.** That process becomes
   the active process.
2. **Alt-arrow at the screen's edge.** The window moves one subquad that way,
   whether that subquad holds a process or not. The process that came into view
   beside the active process becomes active. When none came in, the active
   process stays if it is still in the window, else the process in the window nearest to it
   becomes active. At a zone's edge the window goes on into the next zone,
   onto the pane across the border: two subquads, since it never straddles
   two zones. At the map's edge it stays, and a notice says "the map ends
   there". Why one subquad, empty or not: the screen moves as
   far as asked, so it never jumps a gap between panes.
   **(filled in)** While no process is on screen, typed keys reach no
   program, and a notice says "no process on screen". Why: the active process is
   out of sight, and keys sent to it would land unseen.
3. **Custom Layouts (Separate Layout Panel — target contract, see [SPEC-STATUS.md](SPEC-STATUS.md)).**
   Ctrl-Space 1–9 selects a custom layout slot in the current zone;
   Ctrl-Space 0 restores the base arrangement (Layout 0).
   - **Two separate windows (non-negotiable):** The **Window Panel**
     always displays **Layout 0** (where every process actually lives,
     with process names and agent colors) and MUST NEVER be replaced or
     taken over by the Layout Panel. The **Layout Panel** is a separate
     floating window so both can remain open side-by-side while
     arranging screen positions and splits.
   - **Positions, splits, and per-pane detach:** Each custom layout maps
     Layout 0 home positions onto screen positions, preserves pane split
     affinities (`[|]`/`[-]`) and divider ratios (`columns`/`rows`), and
     supports detaching/removing individual positions from the custom
     layout without ending those processes or deleting the whole layout.
   - **Consistent new-pane placement:** Opening a new pane while in a
     custom layout must never exile it off-screen or yank the viewport
     using mismatched Layout 0 vs. projected coordinates.
   - **UI and CLI reachability:** Custom Layouts 1–9 must be reachable
     both by keyboard (`Ctrl-Space 1–9`) and by mouse UI controls (not
     only after a slot has already been saved). Saved slots appear
     between the map buttons; deleting the active slot returns to
     layout 0 and leaves all processes running.
4. **Ctrl-Space t.** Terminal zones opens (section 10). Arrows select
   an adjacent zone. Digits select a numbered zone. Switching restores
   that zone’s window, or keeps the current window on a first visit.

## 7. New processes

1. **Ctrl-Space Enter** opens a new process (the person's shell) in the
   selected pane: the active process's, else the one at the window's top
   left. It takes the pane's first free subquad in the order A, D, B, C;
   with the pane full, the next pane's, by number, round to pane 1.
   With the zone full, the next zone by number that no other terminal
   shows, at its pane 1 in the same order, and the window goes there. When
   no zone has room, the notice says so. Why: opening the terminal
   somewhere is better than refusing it; the person asked for a new
   terminal, so the window goes to it. Why A, then D: the
   second process goes on the diagonal, so the pane's H or V decides at
   once whether two processes stand side by side or one above the other; B
   before C keeps A the pane's full height under V, since screens are
   wider than tall (the person's design, 2026-12-08; the zone rollover,
   2026-12-09).
2. The new process becomes active, and the window goes to its pane.
3. **Zoom and the window's size.** Ctrl-Space z toggles zoom: the active
   process fills the screen, its name bar showing ZOOM, and the window comes
   back. Zoom stays on while other processes are selected, and it ends when
   one process is left. Ctrl-Space Z opens or closes the zoom bar, a small
   floating window in the lower right: Left and Right change the window's
   width, Up and Down its height (section 5), Esc closes it, and a drag on
   its title bar moves it. A change of size ends zoom. The bar's size box,
   at its far left, shows the window's size (` 2x2 `); it is green while
   zoomed, and a click on it opens or closes the zoom bar. Why always on
   the bar: an item that came and went moved the items beside it, and the
   box shows where a zoom can be undone (the person's report, 2026-12-08;
   docs/view-redesign.md, section 4) (`src/console/mux_zoom_panel.c`).
4. **The process limit.** The map holds at most 96 processes, for all the
   terminals that share it ([linked-workspaces.md](linked-workspaces.md)).
   A new process past that (a terminal, or an attach that adds one) is
   refused with "all 96 processes are open: detach one (Ctrl-Space ]) to open
   another". A layout with more is opened up to the limit, and the rest
   are reported. Why 96: the map has room for 324, more than a person
   uses.

## 8. Record Manager placement

For a process outside the window or on another machine, check visible
free homes first, then the remaining homes in this zone. Each pass visits
panes 1–9 and tries A, D, B, C in each. An offscreen placement displays
its address and preserves window position and focus. A full zone refuses
the pull. A linked stream checks for room again when it connects.

A local attachment or launch uses the same free subquads as a new
terminal (section 7). Each tagged process that opens a pane follows
the same order. Existing processes and idle shells keep their places.
Selecting a visible process gives it keyboard focus in its current pane.

The Window Panel cursor does not set the destination. If you open an
empty window before attaching, Backmux uses its first free subquad.

When a process leaves, its home becomes free and its pane is divided again
by section 4.

## 9. Moving a process

A move takes the active process S one subquad in a direction (Ctrl-Alt-arrows,
or arrows after Ctrl-Space m). Let A be the subquad S leaves and B the subquad
it goes to.

1. If B is off the map, nothing moves, and a notice says "the map ends
   there". B in the next zone is allowed: S crosses the border.
2. If B is free, S's home becomes B.
3. If B is the home of a process Z, the two trade: S's home becomes B and Z's
   home becomes A.
4. **With a saved layout.** A process's saved home is its home in the layout
   last saved or loaded. If S's previous step pushed a process Y off Y's saved
   home, and that saved home is A, Y goes back to A first. The subquad Y came
   from then takes A's part in rule 3. Only the process that S itself has
   just pushed goes back: a process the person moved away on purpose stays
   where it was put.
5. After Ctrl-Space m, 1–9 sends S to the first free subquad of that pane
   in the zone on screen.
6. When S's home is no longer in the window, the window moves the fewest subquads
   needed to show it, inside S's zone; after S crosses a border, into its
   new zone. The window switches zones immediately. Within a zone, Slide
   animates the window or the process when its position changes.

A move changes the current screen only. A saved layout changes when the
person saves it.

## 10. The Window Panel and Terminal zones

The bar shows two small braille maps after Info: the left one for the
panes of the zone on screen, the right one for the zones. A click on a
map opens its panel, and a second click closes it.

**Floating panes.** Both panels are floating windows over the processes, as
chat's pane is. Both can be open at once, beside chat. Why: the person
can click through panes and zones and watch the screen follow, or drag
a process from one panel into the other.

- Each panel has a title bar: "Window Panel · zone N" and "Terminal zones". A
  drag on the title bar moves the panel. A click on the × at its right end
  closes it.
- A panel closes only with a click on its map, a click on its ×, or Esc
  while it has the keyboard. Clicks inside a panel leave it open.
- A press on a panel draws it over the other panel and chat, and gives it
  the keyboard. A press on chat draws chat over the panels.
- The title bar has chat's colors: blue while the panel has the keyboard,
  gray otherwise.
- A panel with the keyboard takes 1–9 and Esc. **(filled in)** Any other
  key goes to the active process, and the keyboard goes back to that process. A
  press on a process also takes the keyboard back. Why: typing means the
  person is back at work in the process.
- The Window Panel opens above the bar, its left edge under the left map.
  **(filled in)** It opens further left when that leaves no room for the
  Terminal zones beside it. Terminal zones opens to the right of the panes
  panel.
- **(filled in)** A panel the person moved opens where it was put, until
  the terminal ends. A panel stays whole on the screen, above the bar.
- The process list and the Record Manager close the panels when they open,
  and opening a panel or chat closes them. The panels and chat can be up
  together, but never with the process list or the Record Manager.
  **(the person's request, 2026-12-08)** Why: the bar opens each, and the
  one clicked last is the one the person wants to see.

**The Window Panel** shows the nine panes of a zone. Each pane contains
four subquads. Heavy lines outline the window or the zoomed process.
The green selection covers one full subquad, including blank cells.
The program strip and name stay within the window outline when it
crosses a process area. When only the name fits, the program color fills
that clipped area, including the space after the name.
A generated name shows as its adjective over its noun
when it does not fit on one line; a name too long for its space is cut
with "…". **(filled in)** While a process or pane is dragged, each process
shows on its home, the subquad it is placed at, with its name; the dragged
process's home is shaded in its color, and the dragged process shows on the
subquad it would land on. Why: the person's design, 2026-12-08; a process
spread over several subquads hid which subquad it was placed at. A process that
the window's box crosses has its text in the part inside the box; any other
process has it centered in its whole box, even beside, above or below the
window. Why: the box's lines are drawn over the processes, and a name written
across one would lose the letter under it; only a process inside the box on
both axes is crossed. A pane has its `[|]` or `[-]` on its top border when
a click on it would change the screen, by the rule for the name bar
(section 4): for most panes, when it has two processes on a diagonal, or
three. A click on it switches the setting. The control moves along the
pane border to leave room for the window handles.

- Click a subquad to select it. Press Enter to move the window there.
- Drag the three blocks centered on the top edge to move the window
  without resizing it. The smallest window has a top edge of `██━███━██`.
- Drag either block at any corner to resize the window in subquad steps.
  The opposite corner stays fixed. The window stays within the zone.
  Zoom hides all five handles. Click **Zoom off** on the Window Panel title bar to restore the window and its handles.
- A process dragged onto a subquad moves there. A process already there trades
  places with it.
- A pane dragged by its top border onto another pane trades places
  with it: processes, subquads and setting.
- Drag over the right map to open Terminal zones while holding the button.
- A right click on a process opens its menu at the pointer, titled with the
  process's name. Each item acts on that process, active or not:
  - **Zoom**: the process alone on the screen, as Ctrl-Space z. On the
    zoomed process it reads **Zoom off**.
  - **Info**: the Record Manager, on the process's row.
  - **Edit**: the Record Manager's process record page, on the process's launch record.
  - **Save**: saves the launch record, as Ctrl-Space ; (the name is typed
    on the process's name bar).
  - **Detach**: the process detaches and keeps running, as Ctrl-Space ].
  - **Kill**: the process leaves and `backmux kill` sends SIGKILL at once,
    with no question. Ctrl-Space k and the name bar's `[x]` end the process
    instead (SIGHUP or SIGTERM first), asking first when it is busy.

  Up and Down select an item, Enter runs it, and its first letter runs it.
  Esc, any other key, or a press off the menu closes it. Info, Edit, Save
  and Kill are dimmed for a process with no process record, and Edit for
  another machine's process. Why a menu: each action had only a key for the
  active process; the panel shows every process of the zone, so the pointer can
  pick the process and the action together.
- The panel's keys move a cursor over the subquads (docs/view-redesign.md,
  section 5): arrows; 1–9, then a–d, typed as a label reads; Enter moves
  the window's top-left corner to the cursor, as close as the zone allows;
  Shift+arrows change the window's size; / toggles the pane's [|] or [-],
  | or \ sets [|], - sets [-]; ] cuts the process under the cursor (halftone
  blocks on its subquad while it keeps running) and [ pastes it at the cursor;
  z or t goes to Terminal zones; Esc cancels a cut, else closes the panel;
  ? shows the panel's keys, as on Terminal zones (`keys/windows`,
  `keys/terminal`; `src/console/mux_map_keys.c`). The title bar holds
  "(?) Help" in the Window Panel and "(?)" in Terminal zones.

**Terminal zones** opens with a click on the right map, with
Ctrl-Space t, with z or t on the Window Panel, or from a drag (above).
Each zone is owned by one terminal, so the panel is named for them.
Ctrl-Space w and Ctrl-Space t toggle a panel as its map on the bar does.
The keys between the panels (z or t on the Window Panel; 1–9, Enter or w
on Terminal zones) open a closed panel as a temporary one: its map
stays dark, and it closes when the keys go back. An open panel only takes
the keys. A click on a temporary panel or its map pins it. Why: a panel the
person opened is a reference and a drop target, and stays; one a key
opened for a quick pick goes away after it (`mux_panel_switch` in
`src/console/mux_panels.c`). It draws the 9 zones, 3 by 3,
between light lines, with no numbers. The zone on screen is drawn in heavy
lines. A zone is 6 columns by 3 rows: a column for each subquad across, a row
for each pane down. A cell's top half is a subquad of its pane's top row
(A or B), and its bottom half a subquad of the bottom row (C or D). Each occupied home uses the program color from the Window Panel.
The green cursor marks the selected subquad. Empty subquads inside the window have a lighter background.

- Clicking a pane in the current zone selects its A subquad. A double
  click also opens the Window Panel. Enter in that panel moves the window.
- Selecting a zone displayed in another terminal asks for confirmation.
  The rounded dialog shows both terminal sizes when available. Enter
  accepts the highlighted choice. Y confirms and N or Esc cancels.
- A process dragged into Terminal zones previews the first free home in
  the target pane, in A, D, B, C order. Its half block alternates between
  the program color and the empty background every 250 ms. Release moves
  the process. A full pane accepts no drop. For a whole pane, the target
  must be empty and the preview shows each occupied home.
- The Window Panel retains the drag until release. The pointer can return
  there for an exact drop. A drop in Terminal zones never switches zones.

## 11. Worked examples

Labels are in the zone on screen.

**Scene 1. Terminals arriving.** From one shell at 1A, Ctrl-Space Enter
opens terminals at 1D, 1B and 1C; under V, 1D first stands beside 1A, and
1A keeps the full height until 1C arrives. The fifth goes to 2A.

**Scene 2. Attaching into a new process.** One process at 1A runs a program.
Ctrl-Space Enter opens a shell at 2A. Ctrl-Space r, then Enter on a
running terminal puts it at 2A and ends the shell that was there.

**Scene 3. The window across panes.** Processes at 1A and 2A (each alone in its
pane). Alt-Right at the screen's right edge moves the window half a
pane: the right column of pane 1 and the left column of pane 2 share
the screen. Each process is fitted to its half.

**Scene 4. Moving a process along a row.** X is moved right twice in a row of
X, Y, Z.

```
             saved layout   no saved layout
start        X  Y  Z        X  Y  Z
one move     Y  X  Z        Y  X  Z
two moves    Z  Y  X        Y  Z  X
```

With a saved layout, Y is back at its saved home after the second move,
and only Z has traded with X.

## 12. Consequences to know

- Moving the window changes the size of the processes in it, and each change
  makes their programs redraw.
- A process can be visible from several positions of the window, but never from
  another zone.

## 13. Ending a process

1. Ctrl-Space k ends the active process. The `[x]` control at the right end of
   a process's name bar does the same for that process.
2. A shell waiting at its prompt ends at once.
3. For running programs, Backmux opens a centered dialog. Enter or Terminate confirms.
   Esc or Cancel dismisses the dialog. Clicking the close control again leaves the dialog open.
4. Ending is `backmux end`: a hang-up, then SIGKILL after five seconds.
   The terminal removes it from the screen and selects the next process.
   The process record stays. The terminal does not wait for the process
   to go.
5. Ending the last process closes the terminal, as detaching it does.
