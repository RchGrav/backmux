# The view redesign

[Docs index](index.md) | [Glossary](glossary.md) | [The map](map-spec.md)

This December 2026 design proposal uses earlier terminology. Its view,
window and quad correspond to the window, pane and subquad in the
[current map specification](map-spec.md).

This page describes a simpler way to arrange panes: one key for a new
pane, a keyboard-driven Window Panel, a view of any width and height,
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
- **Resident** means a process or shell whose home lies in a particular pane.
  See [Residency and pane expansion](map-spec.md#residency-and-pane-expansion)
  for current product terms and allocation rules.

## 2. Removed

1. Spread, Sort and Quadrants are removed: their keys (`prefix w`,
   `prefix a`, `prefix q`), their buttons on the bar, and their code.
   Reason: the owner tested them with the new fill and found that they no
   longer arrange panes usefully.
2. The split keys `prefix |`, `prefix -` and `prefix /` are removed.
   Reason: each one aims at one quad and fails with "position taken" when
   that quad holds a pane; the new-pane key in section 3 never fails while
   a free quad exists.
3. The Window Panel's slider and the `3x3` in its title are removed. The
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
4. In the Window Panel, drag the top center handle to move the view or a
   corner handle to resize it. Double-click a pane to zoom or unzoom it.
   The same action is available in the pane’s right-click menu.

## 5. The Window Panel

`prefix w` opens the Window Panel. The panel takes keys as follows.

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
| `z` | Open Terminal zones (section 6). |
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

## 6. Terminal zones

Press `prefix t` to open Terminal zones. From the Window Panel, press `z`.

1. Arrows move the selection from zone to zone, and `1`–`9` select a zone
   directly. The terminal switches to the selected zone at once.
2. A digit, Enter, or `w` returns to the Window Panel, which then shows
   the selected zone.
3. A zone is owned by one terminal on one machine; zones are not shared
   between machines. Layouts are shared over the link: loading a layout
   that another machine saved moves its panes into this terminal.

## 7. How panes fill a window

[Residency and pane expansion](map-spec.md#residency-and-pane-expansion)
defines how the window clips a pane, which pane can claim adjacent
space and how its residents share the expanded area.

## 8. Divider positions kept for each window

Backmux saves custom ratios by window position, size and the orientation
of each visible pane.

1. **Internal splits scale with the pane.** When pane 1 expands across
   the screen, two processes with column weights of 500 and 250 receive
   two thirds and one third of its width after subtracting the divider.
2. **Each band has its own dividers.** Backmux allocates space to panes
   before subtracting their internal dividers. With 45 rows for pane 1
   and 22 for pane 4, two stacked processes in pane 1 get 22 rows each.
3. **Unused columns and rows keep their ratios.** A column or row without
   an original occupant in the band contributes no weight to its split.
4. **Ctrl-Space = switches between equal and custom splits.** Equal
   splits divide the expanded area evenly at each internal divider.
   The next Ctrl-Space = restores the custom ratios.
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
6. The Window Panel's keys, cut and paste, and the corner handle.
7. Terminal zones and `prefix t`.
8. The renaming of section 10.
