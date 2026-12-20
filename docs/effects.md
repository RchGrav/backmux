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
Screen effect covers the active zone. Active pane adds an independent effect in the focused pane.
Press F to move the focused pane’s effect to all panes. When Active pane is Off, F moves the screen effect into the focused pane.
Choosing a screen effect clears matching copies in this zone. The pane selector skips the running screen effect.
Different effects can still run together. Zoom pauses effects on hidden panes.
Returning to the split resumes them. Screen effects continue across the visible area.
Both rows offer ripple, storm, fog, breeze, snow, sand, sun, flock and ocean.
Each layer reads the original terminal cells. Sand reads water depth directly and sinks through the pool.
The compositor paints the result on a copy. Pane recordings keep the original program output.

With Storm running, press R in Effects to watch the rain with the menu
out of the way. Left and Right change the intensity. Esc returns to the
menu. Varying changes automatically. Drizzle through Torrential hold a
steady rate. Changing intensity keeps the water already collected.

Storm intensity changes the number of drops entering each column per simulation step.
Varying alternates quiet and heavy rain. Choose a steady intensity from Drizzle to Torrential,
or select Weather report to follow the most recent observation or current hourly forecast.
Weather always follows the report. Location off, missing data and expired reports produce no automatic rain.
The controls use relative rates for display. They do not measure local rainfall or predict flooding.
The zone shares one intensity preference across manual screen and pane storms.

## Ocean

Select Ocean in Screen effect or Active pane for a standing sea. Water fills the bottom
third and swells arrive from the right. Ocean uses daylight and wind. Its island
squall is an animation, independent of local weather reports.
Text passes in front of the island and swimmers without displacing them. Underwater
keystrokes still make ripples. In Ocean and Storm, bubbles slide left under
B–M and right under N–Z, following the first consonant until a space,
vowel or punctuation mark lets them through. Gulls fly above the crests. DRAIN empties the sea. Select another effect and return
to Ocean to start a fresh sea. The automatic drain and soil settings apply to Storm.

Screen Ocean follows the angler into clear space in any pane. Each pane running
its own Ocean has an independent camera, water and drain. Focus a pane to
control its camera or drain. Resizing the window or a local sea pushes a swell
through the water. The camera tracks the angler as he swims. It pans horizontally more readily than vertically.
The octopus can leave the view. Press C in Effects and use the arrow keys
to pan. Esc holds the view and A resumes tracking. The camera holds still
while draining. The drain favors open water in view, away from the island
when space permits. Panning needs at least 40 columns and 13 rows.

The island needs at least 31 columns and 13 rows, with room for the palm above the water.
With Inhabitants on, the angler casts and reels in. A minnow approaching
the lure can tug the line, release bubbles and dart away.
After two casts the angler sets down the rod, paces, looks for ships and
throws a bottle into the sea. He digs in the sand, dives to spear a passing
fish, rests and returns to the rod. The bottle floats with the waves.

After another cast, the angler shelters under a palm leaf. Rain can put out the
fire and push the ball off the wet sand. In Ocean, each impact displaces water
back to the open sea. The angler looks for the ball and swims after it. An
approaching octopus makes him swim faster. On alternate trips he kicks the
ball into the water himself. Turn Inhabitants off to keep the island quiet.

An octopus can tug the line or turn tentacles first to catch a fish. After a catch
it releases two bubbles. A drain startles the angler and sends the swimmers away.
The octopus can also visit a storm pool at least nine cells deep with space to swim.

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
absorbs the drops. Moderate, Heavy and Torrential build a pool. Manual holds
standing water until you open DRAIN, even if you turn the rain down.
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
Camera motion leaves the water undisturbed. Per pane seals the dividers for Storm.
Screen Ocean always shares one sea across the zone.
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
Active pane adds a separate effect in one pane. When Storm and Ocean overlap,
Storm drops enter the sea. Screen Ocean takes rain from the selected storm panes.
Screen Storm passes drops to each pane running Ocean as they enter it.
DRAIN controls the water in the focused pane. A screen-wide Ocean has one
shared drain. The button shows OPEN while draining, even between drops.
The funnel prefers a clear span away from a vertical split.
A preview spans the workspace. Attach, detach, close and TUI transitions run once.
Typing sends ripples through water and across the Ripple scene.
A horizontal rule passes about half the peak wave height in either direction.
Vertical walls block the wave. Reflections change the background while the text stays in place.
Ripple rests between keystrokes. Sand responds to pointer reports that the console
already receives, including clicks and drags.

Sand sinks through water and settles on the floor or on terminal text.
Snow melts out of the snow layer on contact with the pool. It adds no rain units.
Leaves drift on the surface. The flock banks above the water and drifts with the wind.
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
