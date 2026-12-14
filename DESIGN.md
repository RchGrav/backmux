# Terminal design

Keep terminal content readable while the operator moves between panes.
Use the same visual cues in the workspace, the Window Panel and Terminal zones.

## Pane expansion

Expand the whole pane. Divide its expanded area among its residents
using the internal split ratios. A process gains no advantage from
touching the expanding edge. A pane with a home inside the window gets
first choice of neighboring space.

Follow [Residency and pane expansion](docs/map-spec.md#residency-and-pane-expansion)
for the order of operations, diagrams and regression tests.

## Pane boundaries

Draw shared edges once. Give each arm of a junction the heavier of the
weights requested by its neighbors. Resolve the glyph with
`backmux_lines_piece` before drawing labels. Use one shade of gray for both
weights. The active pane has heavy edges.

During movement, draw each pane as a complete box with the active pane
in front. Place the side borders one column outside the content. Clip
them at the terminal edges so they take no space from the program.

Keep the address and split control on the left. Center the process name
and place `[x]` on the right. Separate controls with horizontal lines.

```text
─ [|] ─ 1A ─────┤ silent_tower ├──────[x]─┲━ 1B ━━━━━┥ selected_pane ┝━━━━━━[x]━
```

Use the program color for the process name. Keep CPU, memory and
transient notices out of name bars.

## Maps

The Window Panel shows nine panes with four subquads each. Heavy lines
outline the window. Keep the program strip and name inside the portion
of the process area bounded by that outline. When only the name fits,
fill that portion with the program color, including blank cells.

Use the same green for the selected subquad, the half block in Terminal
zones and the active map buttons on the bar. Preserve the label and
highlight the entire subquad, including spaces. Use the same program
colors in both maps.

Click a subquad to select it. Enter moves the window to the selection.
A cut leaves the process or shell running.

Use two adjacent full blocks at each corner to resize the window. Keep
the opposite corner fixed. Center three full blocks on the top edge to
move the window. Leave at least one border cell on either side of the
move handle. At 1×1 the top edge reads `██━███━██`. Keep split controls
clear of the handles. Hide the handles while zoomed.

In Terminal zones, flash the free destination in the dragged program’s
color. Release commits the drop without switching zones. Center a rounded
confirmation over Terminal zones when selecting a zone in use. Show both
terminal dimensions when available.

## Motion

Open a new terminal at its assigned zone. Switch zones immediately.
Before animating a layout change, resize each visible pane to its final
dimensions once. Move panes at those dimensions, including during zoom
and changes between equal and custom splits. Keep hidden panes at their
last size. Reverse direction from the last displayed positions. Check the
sizes received by programs and the positions of dividers.

## Closing a pane

Close an idle shell immediately. For running programs, center the question
and process names in the affected pane when space permits. Use a gray
Cancel button and a blue Terminate button. Enter confirms. Esc cancels.
