# Screen effects

## Pane input, selection and display

A weather effect can read pane contents to simulate collisions. It cannot
change input routing, selection, clipboard text, scrollback or the pane recording.

- The input handler routes a mouse gesture to the application or to Backmux.
  A program that requests mouse events handles a plain drag. Alt-drag selects
  through Backmux. Shift-drag also works when the host terminal forwards it.
- Backmux freezes the pane cells at the start of a drag and tracks the range
  in pane coordinates. Scrollback anchors the range to history rows.
  Wheel events stay with a Backmux drag until release, even if the user
  lets go of Alt. The clipboard reads the selected cells, including wrapped text.
- The compositor paints weather on a copy. After each persistent layer it
  restores borders, the cursor and application reverse video. An application
  can keep its own selection after release. Starting a Backmux selection
  in another pane must leave that appearance unchanged.
- Backmux draws its selection from the source cells over weather and the
  watermark, before menus and dialogs. Only the selected range gets the
  copy highlight. A screenshot of the whole terminal includes these layers.
  A screenshot of the process shows the program screen.

## Storm controls

Click Effects (FX on a narrow bar) or press Ctrl-Space e.
Screen effect covers all visible panes in the active zone. Choose ripple,
storm, fog, breeze, snow, sand or sun. Animation starts immediately and
continues when another application has keyboard focus. Hidden zones keep
their state until you return. Detached programs run without a compositor.
Each layer reads the original terminal cells. Sand reads water depth directly and sinks through the pool.
The compositor paints the result on a copy. Pane recordings keep the original program output.

With Storm or Snow running, press R in Effects to watch the scene with the menu
out of the way. Left and Right change the intensity. Esc returns to the
menu. Varying changes automatically. Drizzle through Torrential hold a
steady rate. Changing intensity keeps the water already collected.

Storm intensity changes the number of drops entering each column per simulation step.
Varying alternates quiet and heavy rain. Choose a steady intensity from Drizzle to Torrential,
or select Weather report to follow the most recent observation or current hourly forecast.
Weather always follows the report. Location off, missing data and expired reports produce no automatic rain.
The controls use relative rates for display. They do not measure local rainfall or predict flooding.
Each zone stores its own storm intensity. With Snow selected, the fixed
settings are Dusting, Light, Moderate, Heavy and Blizzard. Higher settings
increase both the number of flakes and accumulation. Snow lands on exposed
letters and dividers. Scrolling text and sweeping the pointer lift loose snow
and carry it along with nearby flakes. Weather supplies wind and, when a
current temperature is available above 32 °F, gradually melts the snowpack.
Without a temperature reading, the simulation skips thermal melting.

## Water and its inhabitants

Underwater keystrokes make ripples. Bubbles slide left under
B–M and right under N–Z, following the first consonant until a space,
vowel or punctuation mark lets them through.

With Inhabitants on, fish school in deep water and ducks land on calm pools.
An octopus can visit a pool at least nine cells deep with space to swim.
It turns tentacles first to catch a fish. After a catch it releases two bubbles.

A dolphin can swim in from the edge when the water is about eight rows deep. It breathes at
the surface, dives and leaps. A leap goes as high as its speed carries it, and the water it
throws up comes out of the pool. It passes behind text. Moving DRAIN near a swimmer can pull it into the whirlpool. The dolphin
tries to turn away, but strong circulation can spin it around and leave
it unsteady for a few seconds. It heads for the edge as the water gets
shallow. Without water it hops to the edge.

## Water budget

One raindrop owns one Braille dot of water in every speed and brightness layer.
Wind carries drops across the side edges. Each drop transfers its unit once on impact.
Foreground rain lands at the lower edge of exposed glyphs. More distant drops can fall
behind one line of text and catch the next. Punctuation and box drawing
characters also hold water.
Drops accelerate under gravity toward a terminal speed. Wind changes their
horizontal velocity gradually. A moving drop leaves a short trail. The renderer never feeds its dots back into the solver.
A fast impact sends up two small droplets using incoming water and part of the top two dots of standing water.
Foam, lightning, bubbles and trails carry no additional water.

Each terminal cell holds two samples of four dots each.
A single layer on a letter leaves its background unchanged. A surface dot
can appear in an empty cell just above the letter. Background shading begins
when both halves reach two dots and deepens as the cell fills.
Full cells use a solid background so bubbles and wildlife remain visible.
Text retains its glyph and shows depth through its background.

The water balance for a running storm is

    emitted = airborne + runoff in flight + stored + absorbed + drained + overflow

Runoff divides into droplets that follow curved paths under gravity and wind.
Each droplet holds its share until it lands. Only settled water contributes to pool depth.
The solver carries fractional depth through flow, seepage and resizing.
It reconciles the samples against a double-precision volume each step and carries sub-sample roundoff forward.
Water above the available capacity spills out, including after a resize.
On a dry floor, Drizzle and Light leave damp dots that fade as the ground
absorbs the drops. Moderate, Heavy and Torrential build a pool. Stopping Storm or turning Weather off leaves collected water in place.
Manual holds standing water until you open DRAIN. Turning Special effects
off clears the simulation. Wider pools feed the outlet from the sides
so a seven-cell button can drain a large workspace.
Soil also absorbs standing water at the floor.
Each half-column takes up to 0.018 dots per step when dry and 0.006 when saturated.
Light rain averages 0.0044 dots per half-column per step. Torrential rain averages 0.022.
The difference determines whether puddles shrink or grow. These are simulation units.

To see the ground, select Storm, Light, Soil and Inhabitants in the Effects menu.
Grass bends with wind and impacts. Crickets hop in dim light and shelter in heavier rain
or on saturated ground. These are atmospheric details. Water absorption continues
with Inhabitants off.
Hiding a zone pauses its clock. Clearing the simulation ends its budget.

The default flow crosses pane dividers. Moving a divider through a shared pool sends waves to both sides.
Per pane seals the dividers.
Letters hold shallow puddles. Water spills around their edges onto the next line.
Water can flow sideways and overflow immediately. After 60 simulation seconds,
each retained dot has a chance to seep through once per simulation second.
The chance is 30% on punctuation, 10% on ordinary text and 5% on bars.
Through text bypasses the wait.
Opening DRAIN lets individual drops pass through sooner. Water runs toward
these openings. Vowels and punctuation release drops more often than
consonants and solid bars. A pane wall stays closed.

## Shared surfaces and light

The active zone draws weather and its screen effect across the workspace.
Pane controls, the bottom bar and floating windows stay accessible.
DRAIN controls the water in the focused pane. The button shows OPEN while draining, even between drops.
The hole and the funnel open above the button. Drag DRAIN along the bar to put them
under a clear path to the surface. The other buttons keep their places. An open whirlpool
slides along the floor after the button and keeps its spin. Each zone remembers the place.
Set fx-drain-at to auto to return the button to its row.
Letters above the button let the water through. Puddles that cannot reach
the button drain where they stand.
A preview spans the workspace. Attach, detach, close and TUI transitions run once.
Typing sends ripples through water and across the Ripple scene.
A horizontal rule passes about half the peak wave height in either direction.
Vertical walls block the wave. Reflections change the background while the text stays in place.
Ripple rests between keystrokes. Sand responds to pointer reports that the console
already receives, including clicks and drags.

Sand sinks through water and settles on the floor or on terminal text.
Snow melts out of the snow layer on contact with the pool. It adds no rain units.
Leaves drift on the surface.
The weather layer supplies one sky and one population when a screen effect runs over it.
A rainbow can appear in sunlight during light rain and for up to 20 simulation seconds
after rain. Clear nights can show a meteor or a passing pair of navigation lights.

## Local weather

Press Ctrl-Space e, then W to open Local weather. Press L to enter a US city, ZIP code,
coordinates, auto or off. Enter saves the location for all zones. Auto uses an IP location
estimate. Off stops requests and uses the local clock for light.
The report distinguishes an observation from an hourly forecast and labels unavailable
or expired data. Alert checks can continue after you turn off the visuals.

The bottom bar shows Weather or WX while weather effects run. An urgent warning
or an urgent severe or extreme alert also shows a flashing button when effects are off.
Esc closes the pane and leaves the alert unread. A acknowledges the displayed alert.
The button stays marked until the alert ends. Each new alert needs its own acknowledgment.
Use weather.gov for official updates and safety instructions.
