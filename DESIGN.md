# Terminal design

Keep terminal content readable while the operator moves between panes.
Use the same visual cues in the workspace, the Windows panel and Terminal zones.

## Pane boundaries

Draw shared edges once. Give each arm of a junction the heavier of the
weights requested by its neighbors. Resolve the glyph with
`backmux_lines_piece` before drawing labels. Use one shade of gray for both
weights. The active pane has heavy edges.

Keep the address and split control on the left. Center the process name
and place `[x]` on the right. Separate controls with horizontal lines.

```text
─ [|] ─ 1A ─────┤ silent_tower ├──────[x]─┲━ 1B ━━━━━┥ selected_pane ┝━━━━━━[x]━
```

Use the program color for the process name. Show the foreground program in
the Windows panel. Keep CPU, memory and transient notices out of name bars.

## Maps

Use a bright green background for the selected quad. Preserve the letters
under the cursor. A program can occupy more screen space than its home
quad. Use one half block per home in Terminal zones. Use the same program
colors in both maps.

A click in the Windows panel selects a quad. Enter moves the view to it.
Drag ▛ to move the view or ▟ to resize it. Keep cut and paste on the same
cursor. A cut leaves the process running.

## Motion

Open a new terminal at its assigned zone. When the view moves one quad,
move and resize each pane over the same interval. Preserve the last
displayed rectangles when reversing direction. Check the sizes received by
the programs as well as the positions of the dividers.

## Closing a pane

Close an idle shell immediately. For running programs, center the question
and process names in the affected pane when space permits. Use a gray
Cancel button and a blue Terminate button. Enter confirms. Esc cancels.
