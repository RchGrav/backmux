# The view redesign

[Docs index](index.md) | [Glossary](glossary.md) | [The map](map-spec.md)

Status: being built in the order of section 11; steps 1 to 8 are built
(2026-12-09), and the map spec ([map-spec.md](map-spec.md)) and the
glossary describe them. The owner chose this design.

This page describes a simpler way to arrange panes: one key for a new
pane, a keyboard-driven windows panel, a view of any width and height,
panes that fill a larger view by fixed rules, and divider positions kept
for each view. Spread, Sort, Quadrants and the three split keys are
removed.

## 1. Terms

- **Terminal**: the window or tab of a terminal program (Windows
  Terminal, Terminal.app) in which `backmux shell` runs. A terminal shows
  one zone at a time and owns that zone. The glossary called it a
  **workspace** until section 10 renamed it.
- **View**: the rectangle of quads that a terminal shows, given by its
  top-left quad, its width and its height. Width and height are each 1 to
  6 quads, so a view can be 4 by 2 or 3 by 6.
- **Resident**: a pane whose home is in a given window.
- **Grow**: take free quads beside a pane's quads, so that the pane covers
  them on the screen.

## 2. Removed

1. Spread, Sort and Quadrants are removed: their keys (`prefix w`,
   `prefix a`, `prefix q`), their buttons on the bar, and their code.
   Reason: the owner tested them with the new fill and found that they no
   longer arrange panes usefully.
2. The split keys `prefix |`, `prefix -` and `prefix /` are removed.
   Reason: each one aims at one quad and fails with "position taken" when
   that quad holds a pane; the new-pane key in section 3 never fails while
   a free quad exists.
3. The windows panel's slider and the `3x3` in its title are removed. The
   view's size is shown on the bar (section 4).

## 3. A new pane: `prefix Enter`

`prefix Enter` is the only key that opens a new pane. The pane goes into
the selected window, in the first free quad of the order A, D, B, C:

1. A, then D, the diagonal, so that the window's `[|]` or `[-]` decides at
   once whether two panes stand side by side or lie one above the other.
2. B before C, so that under `[|]` the pane at A stays the full height of
   the window. Reason: screens are wide, so columns are plentiful.

When the selected window is full, the pane goes into the next window by
number, in the same order, wrapping from window 9 to window 1. When the
zone has no free quad, the pane goes to the next zone by number that no
other terminal shows, and the view goes with it. Reason: opening the
terminal is better than refusing it, and the person asked for it, so
they go to it.

## 4. The view's size and zoom

1. `prefix Z` opens the zoom bar. Left and Right change the view's width;
   Up and Down change its height.
2. `prefix z` toggles the selected pane between filling the screen and
   the view, as zoom did before the zoom levels.
3. The bar's Zoom button is replaced by a gray box at the far left of the
   bar that shows the view's size with a space on each side, such as
   ` 2x2 `. It is five characters wide, where the button was six.
4. In the windows panel, the bottom-right corner of the view's box is a
   drag handle, drawn as `◢` in place of the box's corner line, as on the
   chat window. A drag on it changes the view's width and height.

## 5. The windows panel

`prefix w` opens the windows panel. The panel takes keys as follows.

| Keys | Effect |
|---|---|
| Arrows | Move the cursor over the quads. |
| `1`–`9`, then `a`–`d` | Move the cursor to that window, then to that quad; a pane's label (`3D`) is typed as it is shown. |
| Enter | Move the view's top-left corner as close to the cursor as the zone allows. |
| Shift+arrows | Change the view's size. Shift+Right always widens the view: against the zone's right edge, it widens to the left. Shift+Down does the same for height. |
| `/` | Toggle the window's `[|]` or `[-]`. |
| `|` or `\` | Set the window's control to `[|]`. |
| `-` | Set the window's control to `[-]`. |
| `]` | Cut the pane under the cursor. Its quad fills with halftone blocks; the process keeps running. |
| `[` | Paste the cut pane at the cursor. The pane moves there, also into a zone that another terminal owns. |
| `z` | Open the terminal panel (section 6). |
| Esc | With a cut held, cancel the cut. Otherwise close the panel. |

The control keys act on the window typed just before them, or on the
window under the cursor when no number was typed. `1/5/` toggles windows 1
and 5; `1|5-` sets window 1 to `[|]` and window 5 to `[-]`.

`]` and `[` match `prefix ]` (detach, keeps running) and `prefix [`
(attach a pane): a cut takes a pane off its quad without ending its
process, and a paste attaches it at another quad.

Example: `]z23d[z1` cuts the pane under the cursor, switches the terminal
to zone 2, moves the cursor to quad 3D, pastes the pane there, and returns
the terminal to zone 1.

## 6. The terminal panel

Today's zone panel is renamed the **terminal panel**, because each zone it
shows is owned by a terminal. `prefix T` opens it, and `z` opens it from
the windows panel. `prefix 0` is removed.

1. Arrows move the selection from zone to zone, and `1`–`9` select a zone
   directly. The terminal switches to the selected zone at once.
2. A digit, Enter, or `w` returns to the windows panel, which then shows
   the selected zone.
3. A zone is owned by one terminal on one machine; zones are not shared
   between machines. Layouts are shared over the link: loading a layout
   that another machine saved moves its panes into this terminal.

## 7. How panes fill a view larger than one window

A view larger than 2 by 2 often holds free quads. The panes cover them in
three steps:

1. **Residents fill their own window**, as each window's `[|]` or `[-]`
   says (map spec, section 4). No pane takes a quad of a window that has a
   resident in view. A pane that covers more than its home quad within
   the view has **grown**.
2. **Panes that have not grown go next**, in the order of their labels
   (window number, then quad). Such a pane grows into free quads that it
   lines up with, first in its window's direction (`[|]` up and down,
   `[-]` left and right), then in the other direction.
3. **The remaining free quads are taken in turn**, starting again at
   window 1: the panes of each window, in label order, each grow by one
   row or column of quads per turn, first in the window's direction,
   until no free quad remains.

A window grows as one unit. When window 1 grows into free quads, all of
its residents stretch over them, and the split between them inside the
window stays as it was (section 8).

The position of a pane in its window decides whether it claims free space
in step 2. Example: in a 3 by 3 view at the zone's top left, window 4 is
empty and window 5 holds one pane.

| The pane in window 5 | Result |
|---|---|
| At 5A, the quad in view | It has not grown, so it takes window 4 in step 2, in its window's direction. |
| At 5B, 5C or 5D | It grew into 5A in step 1, so window 1 takes window 4 in step 3. |

Both layouts are reachable by moving the pane, without another control.

**The control shows where it matters.** A window shows its `[|]` or `[-]`,
on its first pane's name bar and on its top border in the windows panel,
whenever switching it would change the screen. A pane at 5A with free
space both above it and beside it therefore shows a control, though it is
the only pane in its window.

## 8. Divider positions kept for each view

A view keeps divider positions by top-left quad, width, height and the
combination of window orientations within the view. Each combination
starts with equal ratios. Dragging a divider saves the adjusted ratios.

1. **A pane's share comes from the columns it owns**, scaled to the space
   that its window grew into. Example: a 3 by 3 view with column ratios
   0.5, 0.25, 0.25. If the pane at 5A grows left along the bottom, window 1
   stretches over column 2, and its two panes keep their ratio of 0.5 to
   0.25: two thirds and one third of the full width.
2. **Each band of panes has its own dividers.** The divider in the example
   is at two thirds of the width, which is not a quad boundary, and the
   bottom band has no divider. Dragging a divider between windows scales
   both windows and preserves the split within each. For example, a view
   with panes at 1A, 1D and 4D can show three full-width panes.
   Backmux divides the space between windows first. Window 1 uses one
   row of its share for the divider between 1A and 1D. Window 4 has
   no internal divider. With 45 rows for window 1 and 22 for window 4,
   each program gets 22 rows. With one extra row, the last window gets
   that row. With two extra rows the programs get 22, 23 and 23 rows.
3. **A column or row that drops out** (no pane in it) is left out of the
   shares; its ratio is kept for when a pane returns.
4. **`prefix =` toggles the grid**: even quad columns and rows, with every
   divider on a quad boundary. The adjusted ratios are kept and return
   with the next `prefix =`.
5. **Layouts save the ratios** of every adjusted view in the zone, one line
   for each adjusted combination of view and window orientations.

   ```
   split 0 0 1 2 cols 1000 rows 350 650
   split 0 0 3 3 cols 500 250 250 rows 400 400 200
   ```

   The four numbers are the top-left quad's column and row within the
   zone, then the width and height. Lines for other orientations end in
   `wide MASK`. Each set bit marks a window using full-width rows.
   Bit zero represents window 1. The current combination uses the original
   layout 7 syntax and follows the other combinations.

## 9. The bar

The bar keeps its other buttons. Records stays; Sort, Spread and Quadrants
go (section 2); Zoom becomes the size box (section 4).

## 10. Terms renamed

1. **Terminal** replaces **workspace** in the glossary, documentation,
   help, and messages. Reason: what owns a zone is the terminal on the
   screen, and a second name for it adds nothing.
2. Wording that uses "terminal" for a new pane ("New terminal (shell)",
   "a new terminal goes to") says **pane**. "Terminal process" stays: it
   names a managed process on a PTY.

## 11. Build order

Each step builds, passes both test suites, and is installed and pushed
before the next one starts.

1. Remove Spread, Sort, Quadrants and the split keys.
2. The fill rule of section 7, with each window's control shown where it
   matters; the view-wide control is removed.
3. `prefix Enter` placement (section 3).
4. Views of any width and height; the zoom bar's two axes; the size box;
   `prefix z`.
5. Divider ratios kept for each view, banded dividers, and `prefix =`
   (section 8).
6. The windows panel's keys, cut and paste, and the corner handle.
7. The terminal panel and `prefix T`.
8. The renaming of section 10.
