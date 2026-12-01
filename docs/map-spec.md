# The map: how panes are placed, shown and moved

See `src/console/mux_shape.c` and `src/console/mux_layout.c` for the placement
and viewport rules. `test_map_moves_and_zones` and the pane tests exercise
these rules. See [Interactive controls](backmux.md) for current shortcuts.

Lines marked **(filled in)** are details the design did not state, chosen
so that the rules give one answer in every case. They are not confirmed:
check those first.

The keys that drive it: Alt-arrows select and travel, Alt-Shift-arrows step
a zone, Ctrl-Alt-arrows move the active pane, and Ctrl-Alt-Shift-arrows
move it a zone. Navigate mode can move the active pane with plain arrows.

## 1. The map

1. The map is a grid of **places**, 18 wide and 18 high.
2. A place has coordinates (x, y). x counts from the left and y counts from
   the top, both from 0. Why from the top left: the rulers on a screenshot
   and the column and row of a mouse click already count that way.
3. A **window** is 2 by 2 places. A **zone** is 3 by 3 windows, which is 6
   by 6 places. The map is 3 by 3 zones.
4. Zones and windows are numbered 1 to 9 in reading order. The places of a
   window are lettered A (top left), B (top right), C (bottom left) and
   D (bottom right).
5. The **address** of a place is its zone, its window and its letter, as in
   `32C`. For the place (x, y):

   ```
   zone   = 1 + 3 * floor(y / 6) + floor(x / 6)
   window = 1 + 3 * floor((y mod 6) / 2) + floor((x mod 6) / 2)
   letter = "ABCD"[2 * (y mod 2) + (x mod 2)]
   ```

6. Zones and windows are only parts of an address. Nothing is contained in
   them: a pane can lie across a window border or a zone border. Why: one
   rule then covers every position of the view.

## 2. Panes

1. Every pane has one **home**: a place. No two panes share a home.
2. A place is **free** when it is no pane's home.
3. A pane's **own block** is its home, the place to the right of it, the
   place below it and the place diagonally below right. Places off the map
   are left out.
4. A layout is the list of panes with their homes. Nothing else is stored.

## 3. What a pane holds

A pane holds a rectangle of places inside its own block. The rectangle
depends only on where the homes are, not on the view. For a pane with its
home at (x, y):

1. It **holds below** when the place (x, y+1) is on the map and free.
2. It **holds right** when the place (x+1, y) is on the map and free, and no
   pane has its home at (x+1, y-1). Why: that pane is directly above the
   place and would grow taller into it, and taller wins over wider.
3. It **holds the diagonal** when it holds right, holds below, and the place
   (x+1, y+1) is on the map and free.
4. Rules 1 to 3 are for V, the default: taller wins. The bar has a button
   reading V or H. With H, wider wins, and the rules are mirrored: a pane
   always holds the free place to its right, and holds the place below it
   only when no pane lives directly to the left of that place. (Why a
   direction at all: a pane that cannot have all four quadrants must grow
   one way, both ways are valid, and the person's setting decides.)
5. Its rectangle is then, for V (for H, read right for below and wide for
   high):

   | Holds | Rectangle |
   | --- | --- |
   | right, below and the diagonal | 2 wide, 2 high |
   | below (with or without right) | 1 wide, 2 high |
   | right only | 2 wide, 1 high |
   | neither | 1 wide, 1 high |

   Why the second row: a pane must stay a rectangle, so when it cannot have
   the diagonal it keeps one direction, and taller comes first.

No place can end up in two panes' rectangles under these rules.

## 4. The view

1. The view shows 2 by 2 places. Its top-left place is (vx, vy), and both
   can be any value from 0 to 16. Why any value: the view moves by one
   place, which is half a window, so the neighbour across a border is never
   more than half a screen away.
2. Each place in view is one quarter of the screen. The line between left
   and right and the line between top and bottom sit in the middle, and
   resize mode moves them. They are the screen's lines, not a window's,
   because a pane can lie across windows.
3. A pane is **visible** when its rectangle and the view share a place. Its
   **visible part** is those shared places.
4. A place in view that is in no pane's rectangle is **spare**. Spare places
   are shared out in two passes:
   With H the two passes run in the other order, wider first.
   - **Taller.** Take each visible pane whose visible part is one place
     high. Look at the places in the view's other row, in the columns of
     its visible part. If all of them are spare, the pane takes them.
   - **Wider.** Then take each visible pane whose visible part is one place
     wide. Look at the places in the view's other column, in the rows of
     its visible part. If all of them are spare, the pane takes them.
5. A pane is drawn whole, fitted to the places it has in view. It is never
   cropped. Its program is told its new size.
6. When no pane is visible, the view is empty.

Two panes never compete in a pass: inside a 2 by 2 view, a place has only
one neighbour above or below it and only one beside it.

## 5. Selecting and travelling

One visible pane is **selected**. Keys typed go to its program.

1. **An arrow, when a visible pane lies that way.** That pane becomes
   selected. **(filled in)** When two panes lie that way, the upper one
   wins for left and right, and the left one wins for up and down.
2. **An arrow, when the selected pane touches the edge of the view that
   way.** The view moves that way until a pane comes into view, and the
   pane that came in nearest to where the selection was becomes selected.
   If no pane lies that way, the view stays and the key goes to the
   program. This is how the view moves today, kept as it was.
3. **A zone step.** The view moves 6 places that way, whether or not
   anything is there. If that would leave the map, nothing happens. The
   pane in the same spot on the screen becomes selected. If the view is
   empty there, no pane is selected. A step back from empty ground selects
   the pane that was left. Why a zone step lands on empty ground: rule 2
   never does, so this is how a person reaches a zone to start it.

## 6. Adding and removing panes

1. Auto layout places each new or attached pane by its home, the pane's
   upper-left place. The first search requires the places immediately
   above, below, left and right to be free of other pane homes. Diagonal
   homes are allowed.
2. Of the places that rule leaves, the pane takes the one closest to the
   active pane's home. With no active pane, closest to the view's top-left
   place. **(filled in)** Closest is by straight-line distance, so a
   diagonal neighbour comes before a place two over; equally close, the
   lower address.
3. If no place meets that rule, auto layout looks for the nearest free place
   outside the panes' saved homes. If none exists, it uses the nearest free place.
4. The person is moved to the new pane: it is selected, and the view moves
   the fewest places needed to show it. The same holds for a pane picked
   from the list of terminals that is already on the map.
5. Ten panes added one after another from 11A land at 11D, 12A, 12D, 13A,
   13D, 16A, 15D, 15A and 14D: each diagonal to the one before.
6. A split puts the new pane's home in the place to the right of the
   selected pane's home, or below it. When that place is another pane's
   home, the split is refused and says so. If the new home is out of view,
   the view moves the fewest places needed to show it. A split, or moving
   a pane, is how panes are put side by side.
7. When a pane leaves, its home becomes free. Every rectangle is worked out
   again from section 3.

## 7. Moving a pane

A move takes the selected pane S one place in a direction. Let A be the
place S is leaving and B the place it is going to.

1. If B is off the map, nothing happens.
2. If B is free, S's home becomes B.
3. If B is the home of a pane Z, the two trade: S's home becomes B and Z's
   home becomes A.
4. **With a saved layout.** A pane's saved home is its home in the saved
   layout. If S's previous step pushed a pane Y off Y's saved home, and that
   saved home is A, then before rule 3 is applied Y goes back to A, and the
   place Y came from takes A's part in rule 3: Z goes there instead. Only
   the pane that S itself has just pushed goes back. A pane the person
   moved away on purpose stays where it was put. **(filled in: this is the
   exact form of "a pane that was passed over goes back". An earlier form
   returned any pane whose saved home was A, and a review showed it pulled
   back panes that had been moved on purpose.)**
5. A pane with no saved home, or any pane when no layout is saved, simply
   trades under rule 3.
6. **(filled in)** If S's home is no longer in view after the move, the
   view moves the fewest places needed to show it.
7. **A move by a zone** takes S 6 places, and the view moves the same 6
   places, so S stays where it was on the screen. Rules 1 to 5 apply with B
   six places away. No pane is passed over.
8. A move is shown. When the view moves, the screen slides. When the view
   stays, the pane glides from where it was to where it is.

A move changes the current layout only. The saved layout changes when the
person saves. The saved layout is the one last saved or loaded.

## 8. Worked examples

Each is a scene that can be animated. Addresses are in zone 1 and are
written without the zone digit.

**Scene 1. One pane seen from four positions.** A single pane has its home
at 1D. Its rectangle is 1D, 2C, 4B, 5A.

```
1A  1B | 2A  2B
1C [1D | 2C] 2D
-------+-------
4A [4B | 5A] 5B
4C  4D | 5C  5D
```

From any view that includes one of those four places, it is the only pane
visible, so it takes the spare places and fills the screen.

**Scene 2. Two panes, diagonal.** Homes at 1A and 1D. The pane at 1A holds
right and below but not the diagonal, so its rectangle is 1A, 1C. With the
view on window 1, the pane at 1D has one place in view, and 1B is spare. It
grows taller into 1B.

```
+--------+--------+
|        |        |
|  1A    |  1D    |
|        |        |
+--------+--------+
```

**Scene 3. Two panes, one above the other.** Homes at 1A and 1C. Neither
can hold below within the window, so the pane at 1A holds right.

```
+-----------------+
|       1A        |
+-----------------+
|       1C        |
+-----------------+
```

**Scene 4. A neighbour stays in sight.** Homes at 1D and 5D. Put the view
on window 5. The pane from 1D is visible through 5A. Places 5B and 5C are
spare. Each pane grows taller, and they stand side by side.

**Scene 5. A pane reaching in keeps its place.** Homes at 1C and 4C. The
pane at 1C holds 1C, 1D, 4A, 4B. With the view on window 4 it is shown
across the top, and the pane at 4C is shown across the bottom. The pane at
4C does not get 4A, because 4A is in the other pane's own block.

**Scene 6. Panes arriving, and panes put together.** Start with an empty
map and add four panes. Each takes a window of its own: 11A, 12A, 13A, 14A,
each filling the screen when the view is on it. Then put them together in
window 1, with a split each time or by moving them, at 11A, 11B, 11C, 11D:

```
one          two          three        four
+-------+    +---+---+    +---+---+    +---+---+
|       |    |   |   |    | 1 |   |    | 1 | 2 |
|   1   |    | 1 | 2 |    +---+ 2 |    +---+---+
|       |    |   |   |    | 3 |   |    | 3 | 4 |
+-------+    +---+---+    +---+---+    +---+---+
```

**Scene 7. Moving a pane along a row.** X is moved to the right twice.

```
             saved layout   no saved layout
start        X  Y  Z        X  Y  Z
one move     Y  X  Z        Y  X  Z
two moves    Z  Y  X        Y  Z  X
```

With a saved layout, Y is back at its saved home after the second move, and
only Z has traded with X.

**Scene 8. A zone step.** The view is on window 2 of zone 1. One zone step
to the right puts it on window 2 of zone 2. The zone map on the bar moves
one dot to the right and the window map does not change.

## 9. Consequences to know

- With three panes in a window, one is always tall beside two stacked. A
  pane across the full width beside two others cannot be made.
- Moving the view changes the size of the panes in it, and each change makes
  the program redraw.
- The same pane can be visible from up to nine positions of the view.

## 10. Not specified here

- **Zoom.** One pane fills the screen. How the arrows behave while zoomed is
  not decided.
- **The three views** (alphabetize, spread, quadrants) and whether they stay
  states laid over the layout.
- **A pane pushed out when another grows.** It should go to a free
  window that is not part of the saved layout. No growing action is defined
  here that could push a pane out.
- **Keys.** See [Interactive controls](backmux.md) or run `backmux help keys`.
