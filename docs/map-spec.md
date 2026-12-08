# The map: how panes are placed, shown and moved

The rules below are implemented in `src/console/mux_shape.c` (homes, labels,
how a window is divided), `src/console/mux_layout.c` (the view, zoom, new
panes), `src/console/mux_view.c` (the view's size and the screen's grid),
`src/console/mux_adjust.c` (the weights), `src/console/mux_nav.c`
(selecting, moving, splitting),
`src/console/mux_take.c` (attaching into a pane),
`src/console/mux_panels.c` (the panels as floating windows, with
`src/console/floatwin.c`), `src/console/mux_map_panel.c` (the windows
panel), `src/console/mux_pane_menu.c` (its menu for a pane) and
`src/console/mux_zone_panel.c` (the zone panel and its magnifier). Both
panels draw their lines with `src/screen/lines.c`. The map tests in
`tests/test_map.sh`, `tests/test_pane_menu.sh`, `tests/test_view_size.sh`,
`tests/test_backmux.sh` and `tests/test_screen.sh` exercise them. See [Interactive controls](backmux.md) for every key.

Lines marked **(filled in)** are details the design did not state. They
were chosen so that the rules give one answer in every case, and they are
not confirmed: check them first.

## 1. Zones, windows and quads

1. The map has 9 **zones**, 3 by 3. A zone has 9 **windows**, 3 by 3. A
   window has 4 **quads**, 2 by 2. The map is therefore 18 by 18 quads.
2. Zones and windows are numbered 1 to 9 in reading order. The quads of a
   window are A (top left), B (top right), C (bottom left) and D (bottom
   right).
3. A quad has coordinates (x, y), counted from 0 at the top left. Why the
   top left: a mouse click's column and row already count that way.
4. Zones are separate. The screen never shows two zones at once, and no
   pane is drawn across a zone border. Why: overlapping zones gave no use
   in practice, and positions that cross zones were hard to follow. The
   keys still cross from zone to zone (sections 6 and 9). Why: someone who
   uses only the keyboard must be able to reach and arrange every zone.
5. A `backmux` or `backmux shell` workspace starts in zone 1, window 1.

## 2. Labels

1. A pane's **label** names its home quad: the window's number and the
   quad (`2A`, `2B`, `2C`, `2D`). Why no `w`: the person's choice,
   2026-12-08. Why the quad always, as a capital: a label is never read as
   a number, a size, a PID or a process ID (lowercase hex). Commands also
   take `w` first (`w2C`), with the quad in either case.
2. A label refers to the zone on screen. `z` and a zone's number after it
   name another zone: `2Cz3` is zone 3, window 2, quad C.
3. The name bars, the Go to pane list (Ctrl-Space g), the Record Manager
   and every command's `<target>` use labels.
4. `w` and the window alone (`w2`) name a pane only when the window has one
   pane. For a split window, `backmux` asks for the quad: "w2 has more
   than one pane: say 2A, 2B, 2C or 2D".
5. The Go to pane list and the Record Manager show a pane in another zone
   with its zone: `w1Az3`.
6. Files that programs read store a quad as its zone, window and letter,
   as in `32C`. These files are layout files and `chat/mux.<pid>`. For the
   quad (x, y):

   ```
   zone   = 1 + 3 * floor(y / 6) + floor(x / 6)
   window = 1 + 3 * floor((y mod 6) / 2) + floor((x mod 6) / 2)
   letter = "ABCD"[2 * (y mod 2) + (x mod 2)]
   ```

## 3. Panes and homes

1. Every pane has one **home**: a quad. No two panes share a home.
2. A quad is **free** when it is no pane's home.
3. A layout stores each pane with its home, the H or V setting of each
   window that has one, and the view's position. Nothing else is stored.

## 4. How a window is divided

A window with at least one pane is covered completely by its panes. Each
free quad of the window goes to one pane of the same window:

1. Its **row neighbour** is the other quad in its row. Its **column
   neighbour** is the other quad in its column.
2. When exactly one of those two is a home, that pane takes the quad.
3. When both are homes, the window's setting decides. With V, the column
   neighbour takes it. With H, the row neighbour takes it.
4. When neither is a home, the pane at the diagonal quad takes it.

Every pane then holds a rectangle. Examples, for a window with homes at A,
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

**The setting.** Each window has its own H or V. V is the default, and a
window with no panes goes back to V. The name bar of a window's first pane
on screen shows the setting on its left, in a box of its own before the
label: `[|]` for V and `[-]` for H. A click on it switches the setting. The
setting shows only when that click would change the screen: when the
setting decides how the window is divided (rule 3). With Quadrants on it
never shows. Why only then: elsewhere a click on it
would change nothing. The setting is also not shown while Info (the name
bars) is off, or for the 3 seconds a message shows on that name bar when
the message would not fit beside it. Why one setting per window: the screen
can show parts of up to four windows, and each keeps its own shape.

## 5. The view

1. The view shows N by N quads, N from 2 to 6: 2 by 2, one window's worth,
   unless the zoom level (section 7, rule 3) chooses more; 6 by 6 is the
   whole zone. Its top-left quad is (vx, vy).
   It moves one quad at a time, which is half a window. A terminal too
   small for the size chosen shows the largest view whose quads are each
   at least 20 columns by 6 rows, and the size chosen comes back when the
   terminal grows. Each workspace has its own size; a layout saves it, and
   loading the layout chooses it again. Why: a large terminal has room for
   more panes at once, and each workspace shows its own zone.
2. The view stays inside one zone: vx and vy are each at most 6 − N quads
   past the zone's first column or row.
3. **Weights.** Each of a zone's 6 columns and 6 rows of quads has a
   weight. The columns in view share the screen's width by their weights,
   and the rows its height, each column at least 4 cells wide and each row
   2 high. The weights start equal, so the lines sit evenly. A drag on a
   line between two panes moves weight between the column (or row) on each
   side of it, their sum the same: no other line moves. Two presses on a
   line in quick succession give its two columns (or rows) even weights
   again. Ctrl-Space = shows every column and row at even size, and
   pressed again the weights; a drag while the sizes are even starts again
   from even weights. A layout saves the zone's weights as shown, and
   loading it brings them back. Why weights of the zone, not places on the
   screen: a smaller view shows its columns in proportion to each other,
   as the larger view did, so panes made narrow in a large view fill the
   screen in proportion when shown alone, and a view one quad on keeps the
   sizes. A weight belongs to a whole column or row of the zone, so a line
   runs the zone's full height or width: lines that met at different
   places would cross panes. Ctrl-Space Alt-1 to Alt-5 place the panes
   of the active pane's window as tmux's preset layouts do
   (even-horizontal, even-vertical, main-horizontal, main-vertical,
   tiled), the active pane as the main one, and give the window's two
   columns and two rows even weights (even-horizontal its columns only,
   even-vertical its rows only). A pane stays in its window, so a preset
   places at most 2 panes (the even layouts), 3 (the main layouts), or 4
   (tiled); a window with more is left as it is, with a notice
   (`src/console/mux_preset.c`).
4. In a 2 by 2 view, a quad in view that belongs to an empty window goes to the pane beside
   it on screen, as a free quad goes to its neighbour within a window:
   across the line into the empty window first, then the other way, then
   diagonally. So whenever a pane is in view, the panes fill the screen.
   Only a screen with no pane on it says "No panes here"; with no pane on
   screen at all, the message also names Ctrl-Space r. With Quadrants on,
   each quad is its own, and an empty quad says "No panes here". Why: an
   empty half of the screen holds nothing, and the pane beside it can use
   the room. The cost: one quad into an empty window, the screen can look
   the same as before; the maps on the bar show where the view is. No
   slide is drawn for such a move, because the slide draws whole windows
   and would show the empty half that the panes then cover. The slide is
   drawn only for a 2 by 2 view at even sizes, since it draws each window
   at the screen's size.
   **(the person's design, 2026-12-08)** A larger view is filled by its
   panes too. A column or row of quads in view with no pane drops out: it
   gets no width and no line. The panes then grow into the free quads
   left, each staying a rectangle, as the view's own H or V says: V up and
   down first (panes side by side), H left and right first (panes one
   above another). With panes at 1A, 1B and 5A in a 3 by 3 view, V gives
   three side by side; H gives 1A and 1B the top two thirds and 5A the
   bottom third. The screen is shared by the columns (and rows) between
   two lines a pane ends on, each by the quads its panes had before they
   grew, so 1A and 1B get half the width each. The view's H or V shows as
   `[|]` or `[-]` on the name bar of the first pane on screen, in place of
   the windows' own, when a click on it changes the screen; each zone has
   one, and a layout keeps it (`view X Y N H`). The windows panel still
   shows each pane on its quads, and each window's own `[|]` or `[-]`.
   Why: empty windows in view took the screen from the panes
   (`src/console/mux_view_fill.c`).
5. A pane is drawn whole, fitted to the cells it has in view, and never
   cropped. Its program is told the new size.
6. **Sort, Spread and Quadrants** arrange each zone's panes within that
   zone, so a pane is never shown in another zone than its home's. Sort
   puts the zone's panes in name order into the quads that are homes.
   Quadrants puts them four to a window from window 1, one to a quad.
   Spread puts them one to a window, at quad A; **(filled in)** with more
   than nine panes in the zone, the tenth and later go round again at
   quad B, then C, then D. Why within the zone: zones are separate (1.4).

## 6. Selecting panes and windows

1. **Alt-arrow, when a pane on screen lies that way.** That pane becomes
   the active pane.
2. **Alt-arrow at the screen's edge.** The view moves one quad that way,
   whether that quad holds a pane or not. The pane that came into view
   beside the active pane becomes active. When none came in, the active
   pane stays if it is still in view, else the pane in view nearest to it
   becomes active. At a zone's edge the view goes on into the next zone,
   onto the window across the border: two quads, since it never straddles
   two zones. At the map's edge it stays, and a notice says "the map ends
   there". Why one quad, empty or not: the screen moves as
   far as asked, so it never jumps a gap between windows.
   **(filled in)** While no pane is on screen, typed keys reach no
   program, and a notice says "no pane on screen". Why: the active pane is
   out of sight, and keys sent to it would land unseen.
3. **Ctrl-Space 1–9.** The view goes to that window of the zone on screen,
   and its first pane becomes active. For an empty window, a notice says
   "window N is empty".
4. **Ctrl-Space 0.** The zone panel opens (section 10). Pressing 1–9
   goes to that zone: to its lowest-numbered window with a pane. **(filled in)** An empty zone gets a new terminal at window 1,
   quad A. Why: the screen always shows a pane, and a person who picks an
   empty zone means to work there.

## 7. New terminals and splits

1. **Ctrl-Space Enter** opens a new terminal (the person's shell) in the
   zone on screen:
   1. at quad A of the lowest-numbered empty window;
   2. else at quad D of the lowest-numbered window whose only pane is at A;
   3. else **(filled in)** at the first free quad, in reading order.

   A full zone is refused with "this zone is full".
2. The new pane becomes active, and the view goes to its window. A pane
   alone in its window fills the screen. A pane that joins another (case
   2 or 3) is shown with a **temporary zoom**, so it also fills the
   screen. Why: a new terminal is always seen full screen first.
3. **Zoom.** The zoom level is one setting: 1 by 1, the active pane
   filling the screen, its name bar showing ZOOM; 2 by 2, the usual view;
   and 3 by 3 to 6 by 6, the view's size (section 5). Ctrl-Space z (or the
   bar's Zoom button) goes from 2 by 2 to the level set last other than 2
   by 2, and back. That level is 1 by 1 until a slider sets another, so by
   default Ctrl-Space z zooms the active pane. Ctrl-Space Z opens or closes
   the zoom panel, a small floating window in the lower right that holds
   the level's slider: Left and Right step it, Esc closes it, and a drag on
   its title bar moves it. The windows panel's slider is the same setting
   (section 10). The Zoom button is always on the bar, green at every
   level but 2 by 2. Why always: a button that came and went moved the
   buttons beside it, and with it gone a zoom could not be undone from the
   bar (the person's report, 2026-12-08). At 1
   by 1, zoom stays on while other panes are selected. During a temporary
   zoom the Zoom button is yellow. A temporary zoom ends when another pane
   becomes active or the view moves, and Ctrl-Space z also ends it,
   leaving the level z goes to as it was. Zoom at 1 by 1 of either kind
   ends when one pane is left (`src/console/mux_zoom_panel.c`).
4. **Splits.** Ctrl-Space `|` opens a new terminal at the active pane's row
   neighbour, Ctrl-Space `-` at its column neighbour, and Ctrl-Space `/` at
   its diagonal quad. From a pane at A, these give AB, AC and AD. The new
   pane becomes active, without a temporary zoom: a split is made to see
   both panes. A split is refused when the quad is taken ("1B is taken").
   **(filled in)** It is also refused while Sort, Spread or Quadrants is
   on, because those views do not show the base's quads.
5. **The pane limit.** The map holds at most 96 panes, for all the
   workspaces that share it ([linked-workspaces.md](linked-workspaces.md)).
   A new pane past that (a terminal, a split, an attach that adds one) is
   refused with "all 96 panes are open: detach one (Ctrl-Space ]) to open
   another". A layout with more is opened up to the limit, and the rest
   are reported. Why 96: the map has room for 324, more than a person
   uses.

## 8. Attaching and launching into the active pane

An attach or launch from the Record Manager or the bar's counters (a
viewer of a server's log, a relaunch) takes the active pane's place. What
happens to the pane that was there depends on what it runs:

1. A shell waiting at its prompt is ended (`backmux end`). Its process
   record and launch recipe stay. Backmux reads this from the kernel: the
   process is a shell started without a command, its terminal's foreground
   process group is the shell's own, and it has no child processes. Why:
   that shell holds no work, and it is what a split leaves; a split and
   then an attach puts the process into the split.
2. Any other pane keeps running. When the incoming process is already a
   pane in this workspace, the two trade places. Otherwise the pane that
   was there is detached, and its process keeps running.
3. With no active pane, the incoming pane goes where a new terminal goes
   (section 7).
4. With no pane on screen (an empty window shown from a map panel, or the
   view moved onto empty quads), the incoming pane goes into the first
   free quad on screen, and the active pane, out of sight, stays where it
   is. A process already a pane in this workspace moves there. Why: the
   person is looking at that empty window, so it is the place they chose.

When a pane leaves, its home becomes free and its window is divided again
by section 4.

## 9. Moving a pane

A move takes the active pane S one quad in a direction (Ctrl-Alt-arrows,
or arrows after Ctrl-Space m). Let A be the quad S leaves and B the quad
it goes to.

1. If B is off the map, nothing moves, and a notice says "the map ends
   there". B in the next zone is allowed: S crosses the border.
2. If B is free, S's home becomes B.
3. If B is the home of a pane Z, the two trade: S's home becomes B and Z's
   home becomes A.
4. **With a saved layout.** A pane's saved home is its home in the layout
   last saved or loaded. If S's previous step pushed a pane Y off Y's saved
   home, and that saved home is A, Y goes back to A first. The quad Y came
   from then takes A's part in rule 3. Only the pane that S itself has
   just pushed goes back: a pane the person moved away on purpose stays
   where it was put.
5. After Ctrl-Space m, 1–9 sends S to the first free quad of that window
   in the zone on screen.
6. When S's home is no longer in view, the view moves the fewest quads
   needed to show it, inside S's zone; after S crosses a border, into its
   new zone. A move is shown: the screen slides
   when the view moves, and the pane glides when the view stays.
7. Moving needs the base layout. While Sort, Spread or Quadrants is on, a
   notice says to turn it off first.

A move changes the current screen only. A saved layout changes when the
person saves it.

## 10. The windows panel and the zone panel

The bar shows two small braille maps after Info: the left one for the
windows of the zone on screen, the right one for the zones. A click on a
map opens its panel, and a second click closes it.

**Floating windows.** Both panels are floating windows over the panes, as
chat's window is. Both can be open at once, beside chat. Why: the person
can click through windows and zones and watch the screen follow, or drag
a pane from one panel into the other.

- Each panel has a title bar: "Windows panel · zone N" and "Zone panel". A
  drag on the title bar moves the panel. A click on the × at its right end
  closes it.
- A panel closes only with a click on its map, a click on its ×, or Esc
  while it has the keyboard. Clicks inside a panel leave it open.
- A press on a panel draws it over the other panel and chat, and gives it
  the keyboard. A press on chat draws chat over the panels.
- The title bar has chat's colors: blue while the panel has the keyboard,
  gray otherwise.
- A panel with the keyboard takes 1–9 and Esc. **(filled in)** Any other
  key goes to the active pane, and the keyboard goes back to that pane. A
  press on a pane also takes the keyboard back. Why: typing means the
  person is back at work in the pane.
- The windows panel opens above the bar, its left edge under the left map.
  **(filled in)** It opens further left when that leaves no room for the
  zone panel beside it. The zone panel opens to the right of the windows
  panel.
- **(filled in)** A panel the person moved opens where it was put, until
  the workspace ends. A panel stays whole on the screen, above the bar.
- The pane list and the Record Manager close the panels when they open,
  and opening a panel or chat closes them. The panels and chat can be up
  together, but never with the pane list or the Record Manager.
  **(the person's request, 2026-12-08)** Why: the bar opens each, and the
  one clicked last is the one the person wants to see.

**The windows panel** draws the zone's 9 windows, each with its 4 quads,
and a line wherever two panes or two windows meet. The view is drawn in
heavy lines, as one closed box; while zoomed, the box goes around the
zoomed pane's quads instead. The panel is gray, and the active pane's
quads green. Text is centered.
A pane shows what it runs on its top line, then its name: below an empty
line with 3 rows or more, on the next line with 2 when the name fits on
one line. An agent harness's top line is a strip in its selected style
(docs/backmux.md, "Name bars and prompts"). A pane with no room for both
shows only its name, and an agent's whole box is in its selected style. A generated name shows as its adjective over its noun
when it does not fit on one line; a name too long for its space is cut
with "…". **(filled in)** While a pane or window is dragged, each pane
shows on its home, the quad it is placed at, with its name; the dragged
pane's home is shaded in its color, and the dragged pane shows on the
quad it would land on. Why: the person's design, 2026-12-08; a pane
spread over several quads hid which quad it was placed at. A pane that
the view's box crosses has its text in the part inside the box; any other
pane has it centered in its whole box, even beside, above or below the
view. Why: the box's lines are drawn over the panes, and a name written
across one would lose the letter under it; only a pane inside the box on
both axes is crossed. A window has its `[|]` or `[-]` on its top border when
a click on it would change the screen, by the rule for the name bar
(section 4): for most windows, when it has two panes on a diagonal, or
three. A click on it switches the setting. Where a light line meets the
view, the piece carries both (as ╃ at a corner). Why heavy lines: Unicode
has a piece for every mix of light and heavy lines, so the box never
breaks; double lines have no mixed corner pieces, and fonts draw their
junctions with gaps.

- A click on a pane shows its window and makes the pane active.
  **(filled in)** A click on an empty window shows that window. Why: the
  screen can show an empty part of a zone (section 5, rule 4).
- A pane dragged onto a quad moves there. A pane already there trades
  places with it.
- A window dragged by its top border onto another window trades places
  with it: panes, quads and setting.
- A drag into the zone panel, or onto the right map on the bar, carries
  the pane or window on to the zone panel's magnifier, with the button
  still held. The right map opens the zone panel when it is closed.
- With Sort, Spread or Quadrants on, the panel shows the zone as that view
  arranges it, with the `[|]` or `[-]` that apply there (none with
  Quadrants, where each quad is its own). A click on a pane still shows
  it. A drop on a quad is refused with the notice of section 9, rule 7.
  The zone panel still sends a pane or a window's shown panes to another
  zone. Why: moving within the zone needs the base, which the panel does
  not show then; sending to another zone does not.
- A right click on a pane opens its menu at the pointer, titled with the
  pane's name. Each item acts on that pane, active or not:
  - **Zoom**: the pane alone on the screen, as Ctrl-Space z. On the
    zoomed pane it reads **Zoom off**.
  - **Info**: the Record Manager, on the pane's row.
  - **Edit**: the Record Manager's process record page, on the pane's launch record.
  - **Save**: saves the launch record, as Ctrl-Space ; (the name is typed
    on the pane's name bar).
  - **Detach**: the pane lets go and its process runs on, as Ctrl-Space ].
  - **Kill**: the pane leaves and `backmux kill` sends SIGKILL at once,
    with no question. Ctrl-Space k and the name bar's × end the process
    instead (SIGHUP or SIGTERM first), asking first when it is busy.

  Up and Down select an item, Enter runs it, and its first letter runs it.
  Esc, any other key, or a press off the menu closes it. Info, Edit, Save
  and Kill are dimmed for a pane with no process record, and Edit for
  another machine's pane. Why a menu: each action had only a key for the
  active pane; the panel shows every pane of the zone, so the pointer can
  pick the pane and the action together.
- 1–9 shows that window, as Ctrl-Space 1–9 does. 0 opens the zone panel.
- The title bar carries the zoom level's slider (section 7, rule 3), the
  zoom panel's too, with the size shown beside it ("3×3"): a click or drag
  on it chooses 1 (zoom) to 6, and + and - step it while the panel has the
  keyboard. The steps the
  terminal has no room for are dotted; choosing one shows the largest view
  that fits and says "room for N×N at most".

**The zone panel** opens with a click on the right map, with
Ctrl-Space 0, or from a drag (above). It draws the 9 zones, 3 by 3,
between light lines, with no numbers. The zone on screen is drawn in heavy
lines. A zone is 6 columns by 3 rows: a column for each quad across, a row
for each window down. A cell's top half is a quad of its window's top row
(A or B), and its bottom half a quad of the bottom row (C or D). The quads
show the panes as the screen arranges them, as on the windows panel. The
panel is dark; a pane's home is light gray, and the active pane's home is
green. **(filled in)** The 4 quads on screen are a shade lighter. Why: the
panel then shows where the screen is within its zone.

- A click on a window shows that window, empty or not: the view's top-left
  quad goes to the window's quad A. Why: the person browses by clicking,
  and an empty window is a place to move to.
- A double click on a window (a second left click on it within 400 ms)
  also opens the windows panel. Why: from the zone, the next step is
  often that window's panes.
- 1–9 goes to that zone (section 6, rule 4).

**The magnifier** moves a pane or window carried from the windows panel to
a quad of any zone. It is out only during that drag. It shows the 4 quads
of one window, A and B over C and D, each 2 cells wide and 1 high, side by
side inside heavy lines. A taken quad is light gray, the carried pane's
own home green, and a free quad dark. The magnifier shows homes, which are
what it moves.

- While the button is held, the magnifier follows the pointer, which is on
  quad D's left cell. It shows the window under the pointer. Over a line
  between zones it stays where it is **(filled in)**.
- When the button is released over the magnifier, the magnifier stays.
  Released anywhere else, the drag ends and nothing moves.
- A free quad flashes while the pointer is on it.
- A left click on a free quad moves the terminal there. The screen stays.
- A right click on a free quad moves the terminal there, and the screen
  follows: the pane becomes active.
- After a move the magnifier closes. Why: one drag moves one terminal
  once, and the next drag starts on the windows panel.
- A click on a taken quad does nothing, and no notice shows.
- When the pointer leaves the magnifier with no button held, the
  magnifier closes and nothing moves.
- A press on the magnifier and a drag carry it on.

**(filled in)** A window goes only to an empty window. Its panes go to the
same quads there, and its setting goes with them. A click on any quad of
an empty window sends the window, and all 4 quads flash together. With
Sort, Spread or Quadrants on, a move within the terminal's own zone is
refused with the notice of section 9, rule 7. A move to another zone
works. Why: the same as for the windows panel.

The magnifier's lines join the panel's lines where they cross. A light
line that reaches its edge shows as a light arm on the heavy edge (as `┷`),
and the lines under it are hidden. The magnifier reaches up to 2 columns
past the panel's left side, 1 past its right side, and up over its title
bar. While the magnifier is out, Backmux asks the terminal to report
pointer motion with no button held. Why: the magnifier closes when the
pointer leaves it.

## 11. Worked examples

Labels are in the zone on screen.

**Scene 1. Terminals arriving.** From one shell at window 1, Ctrl-Space
Enter eight times opens terminals at 2A, 3A, 4A, 5A, 6A, 7A, 8A and 9A,
each filling the screen. The ninth goes to 1D, beside the first shell. It is
shown with a temporary zoom until the person moves on.

**Scene 2. Splits.** One pane at 1A. Ctrl-Space `|` opens 1B: the window is
two columns, 1A and 1B. Ctrl-Space `-` from 1A opens 1C: with V, 1B takes
1D and stays full height; with H, 1C takes 1D and spans the bottom.

**Scene 3. Attaching into a split.** One pane at 1A runs a program. Ctrl-Space
`|` opens a shell at 1B. Ctrl-Space r, then Enter on a running terminal
puts it at 1B and ends the shell that was there.

**Scene 4. The view across windows.** Panes at 1A and 2A (each alone in its
window). Alt-Right at the screen's right edge moves the view half a
window: the right column of window 1 and the left column of window 2 share
the screen. Each pane is fitted to its half.

**Scene 5. Moving a pane along a row.** X is moved right twice in a row of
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

- Moving the view changes the size of the panes in it, and each change
  makes their programs redraw.
- A pane can be visible from several positions of the view, but never from
  another zone.

## 13. Ending a pane's process

1. Ctrl-Space k ends the active pane's process. The × at the right end of
   a pane's name bar does the same for that pane.
2. A shell waiting at its prompt (section 8, rule 1) ends at once.
3. Any other program asks first: the name box reads "End NAME? y/n". y,
   or a second click on the ×, ends it; any other key or click keeps it,
   and a notice says "not ended". Why ask: a stray click on a small × would
   otherwise end running work, such as an agent's session.
4. Ending is `backmux end`: a hang-up, then SIGKILL after five seconds.
   The pane closes at once, and the next pane on screen becomes active.
   The process record stays. The workspace does not wait for the process
   to go.
5. Ending the last pane closes the workspace, as detaching it does.
