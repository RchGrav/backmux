# Pane transitions and divider positions

I installed Backmux `eac74ff38559021f2f4aaf1c1113f5506929b4d8` at
`/home/rich/.local/bin/backmux`. The build and installed file had SHA-256
`a02f0d1e72f6ef3c605d1ede08b68bfab4176c6acd624c17a0a8ec0aa3a33d79`.
The installed file and processes 578094, 578095 and 578096 shared device
2096 and inode 209025. The libth revision remained
`3e9b553cfbe48d418de1286ae96c3d67719dcc80`.

## Changes

The previous layout key used the view position and dimensions. Rotating
a window reused the ratios from the previous arrangement. Each combination
of window orientations in a view now has separate divider positions.
Layout files and linked workspaces carry those settings.

With Slide on, Backmux moves the dividers to equal splits before rotating
the panes. Panes contract to their common area before they expand. Backmux
then applies the saved positions for the new arrangement. The active pane
passes in front during a swap. Panes can shrink during departure. The
destination adjusts after the view lands.

## Installed checks

I sent mouse input and keyboard commands through detached terminals in
isolated stores. Programs printed their terminal dimensions after each
resize. The following measurements use columns by rows.

- In a 100 × 30 terminal, the first pane moved from 70 × 28 to 49 × 28,
  49 × 13 and 100 × 13. After a drag, horizontal mode restored 100 × 8.
  Vertical mode restored 70 × 28. Both settings survived a layout reload.
- In a 4 × 2 view, I changed the controls for windows 1 and 2 and dragged
  the middle divider for each combination. After saving and reloading,
  all four programs reported the same dimensions as before the reload.
- In a 3 × 3 view at 120 × 36, panes occupied 1A, 1D and 5A.
  Clicking the control on 5A moved that pane to the full-width bottom row.
  Its control followed it. The control on 1A kept its vertical setting.
- During a horizontal swap the active pane remained visible while crossing
  the other pane. During a vertical swap the lower program lost one row
  before the upper program gained one. Each received one resize.
- Leaving a 4 × 2 view for window 9, I saw departing panes at 47 and 48
  columns. The destination still reported 29 × 13. It reached 100 × 28
  after arrival. The return trip restored a 49-column left pane.

The 102 selected integration tests and lint passed. I checked the installed
pane help. I used new sessions and left existing user workloads running.
These measurements cover live terminal behavior. They do not measure
animation timing during exported playback.

## Window proportions

The follow-up build is `3ebaaedc3903801ee092c540dfcd0e28fd5f30ed`.
The executable at the same path matched the build byte for byte.
Its SHA-256 was
`8e39d3bac0e9d6037db05b4d85f8a0ea09428c9725b0c229942ba9be38f27fc6`.
Processes 669847, 669848 and 669849 used the installed device and inode.

I inspected the running zone 1 with `backmux peek --mux` and checked
each program's dimensions with `backmux inspect`. In the 252 × 70
terminal, panes 1A, 1D and 4D had 15, 17 and 34 content rows.
I reproduced that distribution in a separate 2 × 4 view.

The old drag handler changed only the two parts touching the divider.
The layout also deducted the top name bar after allocating rows.
Backmux now reserves the bar first. A drag between windows scales each
side using the proportions at the start of the drag. Moving a divider
within a window changes its internal split. The saved layout still uses
thousandths. Resizing the terminal does not rewrite those values.

I used the same pane positions and horizontal setting for window 1.
From equal splits I dragged the divider above 4D to row 46, counting
from zero. The layout saved row weights of 333, 333, 167 and 167.
The table shows the sizes reported by the programs in the new sessions.

| Terminal | Operation | 1A | 1D | 4D |
| --- | --- | ---: | ---: | ---: |
| 252 × 70 | Drag the outer divider | 22 | 22 | 22 |
| 252 × 71 | Add one row | 22 | 22 | 23 |
| 252 × 72 | Add another row | 23 | 23 | 22 |
| 252 × 71 | Remove one row | 22 | 22 | 23 |
| 252 × 70 | Remove another row | 22 | 22 | 22 |
| 150 × 94 | Increase the height | 30 | 30 | 30 |
| 150 × 94 | Set the inner split to one third and two thirds | 20 | 40 | 30 |
| 150 × 94 | Give each window half the rows | 15 | 30 | 45 |
| 252 × 70 | Restore the original terminal size | 11 | 22 | 33 |
| 252 × 70 | Load the three equal shares | 22 | 22 | 22 |

I left the original interface running version `0.5.0-68edd4d`.
The checks used separate stores and did not save or load the user's
zone. The installed help describes both divider operations.

The installed rotation and four-combination layout checks passed again.
One test run overlapped an executable rebuild. The playback test could
not execute the test binary, and the linked session test lost its
connection. With the build complete, all 103 selected tests passed.
The layer and file size checks passed.

## Divider ownership

Build `f3e7d417b4ba67f33abdf99ba6ed8aafad123de3` supersedes the
rounding results above. The previous calculation deducted all divider
rows before dividing space between windows. Backmux now allocates space
to windows first. The divider between 1A and 1D takes one row from
window 1. Window 4 keeps its full allocation.

I repeated the 252-column test with the installed executable. The build
and installed SHA-256 matched at
`060bd6784d069c944f80041497a9448cd7d4f627a48c3b1508c3881652fc927b`.
I checked the executable identities of processes 718040 through 718042.

| Terminal rows | 1A | 1D | 4D |
| --- | ---: | ---: | ---: |
| 70 | 22 | 22 | 22 |
| 71 | 22 | 22 | 23 |
| 72 | 22 | 23 | 23 |
| 73 | 23 | 23 | 23 |

The return trip produced the same sizes. The row weights stayed at
336, 336, 164 and 164. The unequal split and layout reload checks
produced the same results as before. All 103 selected tests and lint
passed. I checked the installed pane help for the divider explanation.
