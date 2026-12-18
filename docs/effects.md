# Screen effects

## Water budget

One raindrop owns one Braille dot of water in every speed and brightness layer.
A drop leaves the viewport through a side or transfers its unit once on impact.
Text can hide a drop. The renderer never feeds its dots back into the solver.
Splashes, stream trails, foam, lightning and bubbles show motion and light. They carry no additional water.

Each terminal cell holds two samples of four dots each.
Two full samples produce a solid block on empty cells, with wildlife and bubbles drawn over the water.
Text retains its glyph and shows depth through its background.

The water balance for a running storm is

    emitted = airborne + side exits + stored + drained + overflow

Stored water includes falling streams. Between steps the solver stores each stream parcel in the depth grid.
It withdraws that volume before advancing the parcel.
The solver carries fractional depth through flow, seepage and resizing.
It reconciles the samples against a double-precision volume each step and carries sub-sample roundoff forward.
Water above the available capacity spills out, including after a resize.
Only the outlets remove water from an unsaturated viewport.
Hiding a zone pauses its clock. Clearing the simulation ends its budget.

The default flow crosses pane dividers. Per pane seals them.
Punctuation wets sooner than ordinary text. Pressure accelerates seepage.
An open drain bypasses the delay but limits seepage per half-column per step.
The limit is 0.34 dots for small glyphs and 0.24 dots for other text and bars.
