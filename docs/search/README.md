# Search a recording

Press **f** during local playback to search the recording. In a live pane, press **Ctrl-Space F** with the default prefix.
In an exported HTML player, click **Find** or focus the terminal and press **f**.

## Find an occurrence

1. Type part of a line. The search matches literal text and respects case. Use Ctrl-V then Space for a literal space.
2. Press Space on a selected example or click a result to hide similar output.
3. Press Enter to pause playback at the selected occurrence. Examine the surrounding activity with the playback controls.
4. Press f to return to the results. Press Esc to close the results.

Search starts near the playback position. Results appear in time order as the search reaches earlier and later output.
Searching means more results may arrive. No matches means the worker examined the available source.
The source is the open recording or the current exported segment or clip.

| Key | Operation |
| --- | --- |
| Backspace | Remove the last character and restore candidates for the shorter text |
| Up, Down, wheel | Move the selection |
| PgUp, PgDn | Move by a page |
| Home, End | Select the oldest match or follow the newest match |
| Ctrl-G, number, Enter | Select a matching line or row by number |
| Ctrl-Z | Remove the last exclusion |
| Ctrl-R | Clear the search text and all exclusions |
| Ctrl-L, Ctrl-W, Ctrl-Y | Toggle numbers, wrapping or source labels |
| Ctrl-T, Ctrl-U | Cycle timestamp formats or switch between local time, UTC and elapsed time |
| Ctrl-H | Show search controls in the native player |
| Ctrl-P, Ctrl-B, Ctrl-N | Pause or play, rewind or advance in the native player |

The native player watches a growing local recording. Select an earlier result to keep reading as output arrives. Press End to follow new matches.
The separate `backmux logs --view` viewer also searches raw logs. A raw log alone has no recording position to play.

## Filter one region

Right-click a scrolling region during playback. Its history includes the rows available at the playback position and its current visible rows.
Terminal-managed history covers the terminal. Application-managed history uses the selected region.
Other regions keep their own reading positions. Moving playback changes which rows are available.
Press Ctrl-F in the results to search the whole recording with the same text and exclusions.

## Exclude similar output

Each example contributes up to 64 distinct terms. A term is a sequence of at least two ASCII letters or digits.
The comparison ignores case and repeated terms. It divides twice the number of shared terms by the sum of both term counts.
A score of 0.45 or higher for any example hides the result. You can keep up to eight examples.
A row without terms cannot serve as an example.

## Guide an investigation

Open [the standalone demonstration](demo.html) in a browser. The presentation leaves the checksum failure selected.
Press Ctrl-Z to restore one family of errors. Press Ctrl-R to restore the full recording.

Export a local recording named audit with [the example presentation](presentation.json).

```sh
backmux manager export audit html guide.html --no-crt --presentation docs/search/presentation.json
```

Each action runs at its scheduled presentation time in seconds. Seeking in the recording leaves that schedule unchanged.

| Action | Argument and effect |
| --- | --- |
| `search-open` | Open or resume search. Supply zero-based `row` and `col` to select a region. |
| `search-type` | Send each character of `text` as a key. Use separate timed actions to show each edit. |
| `search-key` | Send a `key` such as `Backspace`, `ArrowDown`, `Home`, `Ctrl-z`, `Ctrl-r` or `Enter`. A space excludes the selected example. |
| `search-select` | Select a discovered result by its `line` number. |
| `search-close` | Close the results. |
| `handoff` | Give the viewer control with the current results and filters intact. |

See the [implementation and verification report](verification.md) for test results and known limits.
