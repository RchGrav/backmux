# Pane resizing and scroll regions

[Dispatch and decisions](README.md) · [Progressive search contract](https://github.com/RchGrav/backmux/blob/81c2d08a5edd50d6fcb64ad28559f74aa698624a/docs/search/progressive-v1/README.md) · [Terminology](../../glossary.md#resize-mode)

## R6 · Select the resize mode and fixed grid size

Keep **Resize mode** and **Fixed grid size** as separate settings. Use the [glossary labels](../../glossary.md#resize-mode) in Settings, profiles, help and the web interface.

| Resize mode | When the pane changes size |
|---|---|
| Native | Use existing terminal sizing. The application can receive the new dimensions and redraw. |
| Bottom-left pinning | Keep the original grid and align it at the lower left. Drag with the right mouse button to pan horizontally and vertically over the original cells. |
| Behavioral resize | Keep the original grid. Pin the header and chat box to their respective edges and clip them on the right. Word-wrap the logical body with its indentation preserved. |

Set a default for all windows, save a mode in a profile or select one on demand for a pane. Choose **Native** globally to leave fixed-grid behavior off while using either fixed-grid mode through a profile or on demand. A pane selection leaves the profile and global setting unchanged.

**Fixed grid size** applies to Bottom-left pinning and Behavioral resize. Both use the same dimensions when switching between them on a running terminal. Logical reflow is the text operation inside Behavioral resize.

| Fixed grid size | How to choose columns × rows |
|---|---|
| Auto | Use statistics to identify the most common large usable grid. With no observations, use Zoomed size. |
| Zoomed size | Ask the layout engine for the usable content dimensions the pane would have in zoom, using current terminal dimensions and accounting for bars and borders. This is a read-only calculation. |
| Custom | Use the explicit Columns and Rows entered in Settings. |

**Auto statistics.** Persist counts of observed column and row pairs. Measure available space independently of the fixed grid selected for an application. This keeps the choice from reinforcing itself. A split, a pane redraw and a new application in an existing pane do not represent new window-size observations.

**Proposed sampling rule.** For each viewing terminal connection, count the largest settled Zoomed size observed during that connection, measured by cell area. Replace that observation if the window grows. Count each connection once. Choose the most frequent pair, breaking ties by larger area and then most recent observation. This favors recurring large layouts over a single unusually large window. Show the selected dimensions and the contributing counts in Settings.

**Fixed-grid lifecycle.** Resolve the grid before launching the program. Set the initial PTY and first recorded grid to those dimensions. The pane opens directly in its requested layout. Project into its actual content area using R4. Behavioral resize uses R5 to recover logical text. Splits, divider moves, zoom, font changes and new Auto observations affect presentation or future launches. The active grid remains stable until the user explicitly resizes it. Reattachment and on-demand activation on an existing process reuse its current grid. Historical playback takes its source dimensions from the recording at the playhead.

**Verify** all three modes through global, profile and on-demand selection. Confirm Native preserves the existing resize path. Test each sizing choice under both fixed-grid modes. With observed peaks of 200 × 60 three times, 160 × 72 twice and 252 × 70 once, Auto chooses 200 × 60. If the current layout would provide 211 × 64 in zoom and Custom is 180 × 55, those two choices return their respective values even from a 75 × 22 split. These numbers are examples. Check the first PTY dimensions and first recorded geometry, unchanged focus and zoom state, a cold start, persistence across restart and a later change in the winning size. Existing applications keep their dimensions.

### Behavioral resize

**The main case is a spatial-only agent TUI.** A recording can consist entirely of screen cells while the conversation inside it behaves like flowing text. Detect that body from the recorded frames and give it the same indentation-aware wrapping as native logical output. A separate transcript, existing logical scrollback, an application hint or a companion stream is unnecessary.

| Region | Projection at any viewport width |
|---|---|
| Header | Pin to the top. Retain original rows and cell positions. Clip the right edge. |
| Conversation and log output | Recover logical lines across the full source width, then word-wrap to the available width. Preserve indentation, hard breaks and occurrence identity. |
| Chat box and input controls | Pin to the bottom left. Retain the source rows and cell positions. Clip the right edge. |

The header and chat can change content while remaining in place. Recompute the available body height when either band changes height. Right clipping is local to the projection. All source columns remain available when the view widens.

## R1 · Identify movement by text and geometry

Use exact scroll rectangles, signed displacement and operation order from VT when available, including partial-width margins. For application repaints, align adjacent text rows against prior placements. Look for the stable bounds of a common translation, including stationary headers, footers and independently scrolling neighbors. Treat an isolated divergent edit within a moving region as changed content.

Compare resolved graphemes, positions, widths, continuations and wrap semantics. Preserve significant spaces. Normalize styled empty padding for correspondence only. Foreground, background, inverse, underline and link changes belong to replay fidelity. Reuse existing dirty spans and verify candidate hash matches against text. Keep the storage codec free to choose the cheapest reversible encoding.

**Verify** identical motion in plain text, inverse selection, colored trailing blanks and moving highlights. Bounds, direction and row correspondence agree. A highlight moving alone produces zero inferred scrolls. One changed line inside a moving region leaves it intact. Forward, reverse and direct seek reproduce each variant's exact styles.

## R2 · Track application-controlled scrolling without fragmenting history

Preserve stable region and row references across redraws. Reuse logical identities where they exist. For application-controlled views align overlapping sequences in either direction, reference newly exposed content and retain disjoint visibility intervals. Resolve identical lines using neighboring occurrences and source order. Preserve observed frames when a relationship remains ambiguous. Provide this correspondence to R5, which distinguishes flowing prose from fixed-position structures within a moving region.

**Verify** rows 20–29, then 23–32, then 20–29. With unchanged unique rows there are 13 distinct source rows. Rows 20–22 have two visibility intervals and their original identities on return. Repeat across identical lines, a changed line, same-beat direction reversal and a recording boundary. Browsing spatial history leaves logical history counts unchanged. A jump with no overlap leaves unobserved content unknown.

## R3 · Restore independent region navigation

Map the displayed pointer back to the correct source row and column. In playback, move the addressed application region independently. Keep whole-terminal scrollback where the terminal owns history. Preserve the reading anchor through forward and reverse playback and incoming search results. The live input path forwards wheel input to the requesting application exactly once. Historical browsing sends none to the process.

**Verify** the [60 × 16 adjacent-region fixture](https://github.com/RchGrav/backmux/blob/f70c690ca5d185c844f1da9a0421614290fe00d4/tests/adjacent_regions.py). Start at L30 R30. Browse back three rows on the left, then the right, then forward on the left. Expect L27 R30, L27 R27, L30 R27. Repeat with stacked regions and inversion in native playback, live web history and exported HTML. Check rendered cells, copy, hit testing and playhead. Update the [disabled test expectation](https://github.com/RchGrav/backmux/blob/f70c690ca5d185c844f1da9a0421614290fe00d4/tests/check_html_scrollback.cjs#L77-L90) alongside working behavior.

## R4 · Project a fixed grid into each viewer’s pane

Let C × R be the fixed grid and W × H the available pane content size in cells after layout and font selection.

**Bottom-left pinning.** Initially show source column 0 and start at source row `max(0, R − H)`. If the grid is shorter than the pane, align the last row with the bottom. Keep row and column positions intact. Dragging with the right mouse button moves the grid with the pointer. Clamp the visible source origin to columns `0…max(0, C − W)` and rows `0…max(0, R − H)`. Apply the pan offset to hit testing and selection. Each viewer owns its offset.

**Verify** with overflow on both axes. The first view includes the bottom-left source cell. Pan to the top right and select the last cell of the first row. Pan back and compare the original view. Check the source geometry, recording and a second viewer stay unchanged. With the R5 fixture, panning reveals the original far-right cells on their original rows.

**Behavioral resize.** By default show source columns [0, min(C, W)) for every header and chat row. Keep each row at its original height and fill any unused space to the right when W exceeds C. The right side of either band never wraps into the pane. Clip wide glyphs at whole-grapheme boundaries.

Use the **full** conversation width as input to R5 before any clipping. Arrange the wrapped result between the pinned bands. At the live edge, anchor the newest output directly above the chat box. Make older wrapped lines available by scrolling. While reading history, preserve the selected occurrence and grapheme across width changes and background discovery.

**Both fixed-grid modes.** Share one source map across hit testing, cursor, selection, copy, search and replay. Retain the original frame at its source geometry. Split, font change and view-only zoom are per viewer. Only an explicit session resize changes the application's PTY. Reuse retained rows and line references. Measure incremental edits and width changes independently.

## R5 · Derive logical lines from spatial-only frames

Apply logical reflow within Behavioral resize to live views and historical playback, including existing recordings that contain only spatial data.

1. Use R1 and R2 to follow the text that moves together across successive frames. Compare resolved text and cell geometry at full width. Locate where the scrolling correspondence diverges from separately repainted header and chat rows. Use available margins and scroll operations as evidence. Handle full application redraws without those hints. Retain stable region identity through highlights, edits, repeated rows and direction reversals.
2. Reconstruct logical runs as references to ordered source spans. Prefer recorded wrap boundaries where present. For application-wrapped rows, use evidence such as the preceding row's usable right edge, whether the next word could have fit, continuation alignment and repeated placements. Join supported continuations across the old right margin. Distinguish actual hard breaks, blank lines, list items and fixed-column structures. Keep genuine ambiguity local to the affected boundary. A long independent text run can still wrap in the narrower view.
3. Preserve indentation in **display cells**. Keep the first-line indent. Continue plain paragraphs at that indent and hanging lists at the first content column after the marker. Retain nested levels, meaningful internal spacing and source hard breaks. Wrap each line within W minus its applicable indent. Use whole graphemes for overlong words. If an indent leaves no room, keep the source indent in the map and make content reachable without dropping text or stalling layout.
4. Map each displayed text span back to the original occurrence, source row, column range and time. Distinguish repeated layout indentation from source content. Preserve appearance on glyphs while excluding styling from text identity. Reconstruct copy text without synthetic wrap breaks or repeated continuation padding. Search visibility remains tied to the recorded frame. Keep the derived view disposable and the source unchanged.
5. Use the same rules in native, live web and exported HTML views. Cache by source revision, region and available width. An edit should invalidate affected runs and placement offsets without duplicating the recording for each viewer.

### Primary acceptance case

Select Behavioral resize and feed only the `input` of [spatial-reflow.json](spatial-reflow.json) as spatial frames. Rows are right-padded with blank cells to the source width. Coordinates are zero-based. Each inverse span is [row, start, end) with an exclusive end column. The fixture supplies neither logical records nor region or wrap labels. Keep `expected` solely in the test harness. Compare text after trimming right-side padding only.

At 250,000 µs the header and chat have both changed. In the sample narrower view, their right-side Help and Send controls disappear from view. The four-cell-indented body contains **address belongs** on one displayed line. “address” came from source row 6, column 192, and “belongs” from row 7, column 4. Both retain their original styles. This catches right-side loss, independently wrapping each physical row, and lost indentation.

The numerical widths in the fixture are examples. Vary **both** source and pane widths independently, including uneven splits, one-column changes, wider views and font changes. Exercise a multirow chat box, hanging lists, mixed-width graphemes, long words and explicit blank lines. Repeat without inverse styling and with the highlight moving alone. Check backward and forward scrolling, stable selection, exact copied text and identical source hit times. Restore the original size and compare the canonical frame cell for cell. A second viewer stays put and the application receives zero resize events.

## Evidence to carry forward

[Earlier verification](https://github.com/RchGrav/backmux/blob/f70c690ca5d185c844f1da9a0421614290fe00d4/docs/playback_regions_verification_20261212.md#L81-L94) demonstrated independent movement. [A later test change](https://github.com/RchGrav/backmux/commit/4d7645b7f8ab4364d36ed8527d145d88cb561e12) expects stationary regions. The [historical matcher](https://github.com/RchGrav/libth/blob/8b80e5f07c18d324d13d857a307dff4e4661eece/src/rec/motion_rect.rs#L196-L251) ended runs on any [cell-field difference](https://github.com/RchGrav/libth/blob/8b80e5f07c18d324d13d857a307dff4e4661eece/src/rec/motion_stage.rs#L169-L175). [Regions without IDs](https://github.com/RchGrav/libth/blob/8b80e5f07c18d324d13d857a307dff4e4661eece/src/rec/regions.rs#L245-L278) could then acquire separate histories by geometry. This is a plausible cause of the reported fragmentation. Reproduce it on the actual integration build.

Check [styled empty padding](https://github.com/RchGrav/libth/blob/f8bf887652fce2736d34ec402d96cfb2c76773a8/src/pinot/compose.rs#L433-L456), [VT scroll operations](https://github.com/RchGrav/libth/blob/f8bf887652fce2736d34ec402d96cfb2c76773a8/src/pinot/vt.rs#L299-L326), [native wheel routing](https://github.com/RchGrav/libth/blob/f8bf887652fce2736d34ec402d96cfb2c76773a8/src/ffi_rec/playback.rs#L221-L232) and [web history](https://github.com/RchGrav/libth/blob/f8bf887652fce2736d34ec402d96cfb2c76773a8/web/history.js#L70-L101). [Rotation against a keyframe](https://github.com/RchGrav/libth/blob/f8bf887652fce2736d34ec402d96cfb2c76773a8/src/pinot/recorder_commit.rs#L72-L84) is a compression decision. A history event needs its own evidence.
