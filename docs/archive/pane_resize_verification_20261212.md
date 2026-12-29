# Bash pane resize verification, 2026-12-12

Backmux `8ac30b37b548c00ac603a40a6ffa64bbe9006688` keeps the existing
libth revision `3e9b553cfbe48d418de1286ae96c3d67719dcc80`.

## Reproduction and repair

In a 100 × 24 detached terminal, I started the installed Backmux interface,
split the window, and ran `tree -C canopy` in Bash with 60 long filenames.
I sent SGR mouse presses, drags and releases to the interface, moving the
divider from column 50 to 23, then 16 and back to 50. The pane widths
were 49, 22, 15 and 49 columns.

With build `81e2243`, 20 of the 22 visible rows differed after the last
drag. Both the broker and the interface showed truncated filenames.
Reflow was disabled. The terminal discarded cells outside the new width.
I could not establish when this behavior began.

The primary screen now rewraps lines and temporarily retains cells displaced
above the pane. Bash Readline also erases its previous input rows on resize.
The emulator accounts for the previous cursor offset during that redraw.
The alternate screen retains its fixed grid.

## Installed build

I installed `0.5.0-8ac30b3` at `/home/rich/.local/bin/backmux`. All five
processes in the new test session used the installed executable inode.
After the same drags, the broker text and both PNG captures of the full
interface before and after resizing matched byte for byte. A separate
height change from 22 to 8 and back to 22 restored the original text.

The 97 selected integration tests, screen tests, combining mark tests and
lint checks passed. The screen tests also passed with AddressSanitizer and
UndefinedBehaviorSanitizer. The integration tests include a wrapped command
at the Bash prompt and a comparison of all 17 numbered output lines.

The tests used an isolated store. I stopped the test sessions and left
existing user processes running. An older broker still uses its original
screen implementation. Installing the fix cannot reconstruct cells that
broker already discarded.
