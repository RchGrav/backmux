# Pane movement verification, 2026-12-12

Backmux implementation `9eddcf2d4b3f4108352f1b7086c55f1307465de6`
uses the existing libth revision `3e9b553cfbe48d418de1286ae96c3d67719dcc80`.

## Behavior

The previous slide handler skipped views with saved divider positions
and views other than 2 × 2. Checking the departing view could produce
different behavior on the return trip. Pointer motion and button release
could also end an animation. The renderer now composes the visible areas
from current terminal screens on each frame. During travel, empty windows
remain empty and programs keep their sizes.

With Slide on, the viewport travels first. The destination terminals then
adjust from their current dimensions. Switching between equal and custom
splits, rotating splits and changing view size also send intermediate
dimensions to the programs. Rotation contracts panes before expansion.
With Slide off, the change is immediate.

At Medium, the viewport travels one terminal height in 600 ms. Two columns
count as one row. Diagonal distance uses the two perpendicular distances
in those units. Pane edges travel at half the viewport speed. The longest
edge movement sets each phase's duration so shared borders stay together.
Movement uses cubic easing.

## Observations

I used a detached 100 × 30 terminal running the installed Backmux
interface with an isolated store. Three programs reported their terminal
dimensions at startup and on SIGWINCH. The installed executable at
`/home/rich/.local/bin/backmux` matched the build by SHA-256 and the new
interface and brokers used its inode.

- I clicked windows 1 and 9 in the Windows panel. Both directions showed
  intermediate frames. The diagonal covered 200 columns and 58 content
  rows. The calculated travel time at Medium was 2.31 seconds. The first
  destination resize occurred 2.52 seconds after starting the click. The
  program grew from 29 × 13 to 100 × 28. A separate capture showed blank
  space between those windows with the bar still visible.
- I crossed window 2 going from window 1 to 3 and back. Window 2 was
  visible in transit. Its resize log remained unchanged.
- Ctrl-Space = moved the first divider from 70 to 49 columns and back.
  On rotation the left pane reached 70 × 13 before growing to 100 × 13.
  Dragging the view handle from 2 × 2 to 4 × 2 changed the left pane from
  70 to 24 columns through intermediate widths.
- Ctrl-Space p cycled through Fast, Slow and Medium. With Slide off,
  window 9 appeared within a 500 ms deadline.
- The 104 selected integration tests and lint passed. The console effects
  suite passed during development. I corrected two stale test assumptions
  about the welcome screen and agent reply help. The welcome screen also
  names the Record Manager, and an agent can address someone else's inbox.

The measurements cover live terminals. I did not measure the timing of
these transitions in exported playback. The tests used new sessions.
Existing user processes retained their previous executable.
