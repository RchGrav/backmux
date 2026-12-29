# Spatial history and independent pane sizes

[Dispatch and decisions](README.md) · [Progressive search contract](https://github.com/RchGrav/backmux/blob/81c2d08a5edd50d6fcb64ad28559f74aa698624a/docs/search/progressive-v1/README.md)

## R1 · Identify movement by text and geometry

Use exact scroll rectangles, signed displacement and operation order from VT when available, including partial-width margins. For application repaints, align adjacent text rows against prior placements. Look for the stable bounds of a common translation, including stationary headers, footers and independently scrolling neighbors. Treat an isolated divergent edit within a moving region as changed content.

Compare resolved graphemes, positions, widths, continuations and wrap semantics. Preserve significant spaces. Normalize styled empty padding for correspondence only. Foreground, background, inverse, underline and link changes belong to replay fidelity. Reuse existing dirty spans and verify candidate hash matches against text. Keep the storage codec free to choose the cheapest reversible encoding.

**Verify** identical motion in plain text, inverse selection, colored trailing blanks and moving highlights. Bounds, direction and row correspondence agree. A highlight moving alone produces zero inferred scrolls. One changed line inside a moving region leaves it intact. Forward, reverse and direct seek reproduce each variant's exact styles.

## R2 · Track application-controlled scrolling without fragmenting history

Preserve stable region and row references across redraws. Reuse logical identities where they exist. For application-controlled views align overlapping sequences in either direction, reference newly exposed content and retain disjoint visibility intervals. Resolve identical lines using neighboring occurrences and source order. Preserve observed frames when a relationship remains ambiguous. Moving a region does not establish that its contents are reflowable.

**Verify** rows 20–29, then 23–32, then 20–29. With unchanged unique rows there are 13 distinct source rows. Rows 20–22 have two visibility intervals and their original identities on return. Repeat across identical lines, a changed line, same-beat direction reversal and a recording boundary. Browsing spatial history leaves logical history counts unchanged. A jump with no overlap leaves unobserved content unknown.

## R3 · Restore independent region navigation

Map the displayed pointer back to the correct source row and column. In playback, move the addressed application region independently. Keep whole-terminal scrollback where the terminal owns history. Preserve the reading anchor through forward and reverse playback and incoming search results. The live input path forwards wheel input to the requesting application exactly once. Historical browsing sends none to the process.

**Verify** the [60 × 16 adjacent-region fixture](https://github.com/RchGrav/backmux/blob/f70c690ca5d185c844f1da9a0421614290fe00d4/tests/adjacent_regions.py). Start at L30 R30. Browse back three rows on the left, then the right, then forward on the left. Expect L27 R30, L27 R27, L30 R27. Repeat with stacked regions and inversion in native playback, live web history and exported HTML. Check rendered cells, copy, hit testing and playhead. Update the [disabled test expectation](https://github.com/RchGrav/backmux/blob/f70c690ca5d185c844f1da9a0421614290fe00d4/tests/check_html_scrollback.cjs#L77-L90) alongside working behavior.

## R4 · Fit a canonical terminal into a narrower view

The user selects the application's terminal resolution. Each viewer independently controls its viewport and, where supported, each pane's font size. Anchor the live view at lower left. Pin stationary spatial header and input bands to their respective edges. Clip their right side and allow inspection by panning. Deterministically word-wrap logical content into the available middle, respecting soft wraps, hard breaks, wide cells and grapheme boundaries. Preserve the selected row and grapheme when reading history. A fully spatial TUI retains its grid.

Use one mapping for cursor, click, selection, copy and search. Keep view-only zoom and explicit session resize distinct. Reuse retained surfaces and line references. Measure one-line edit and width-change costs.

**Verify** simultaneous 200- and 100-column views of one 200-column session. Split, zoom, change one font and restore. View changes produce zero PTY resize events. The full-size client and recording geometry stay unchanged. The reduced view preserves spatial alignment, readable prose and the current input. Both viewers resolve the same occurrence, source text and time. Check a long word, a combining sequence and a wide glyph at the clip boundary.

## Evidence to carry forward

[Earlier verification](https://github.com/RchGrav/backmux/blob/f70c690ca5d185c844f1da9a0421614290fe00d4/docs/playback_regions_verification_20261212.md#L81-L94) demonstrated independent movement. [A later test change](https://github.com/RchGrav/backmux/commit/4d7645b7f8ab4364d36ed8527d145d88cb561e12) expects stationary regions. The [historical matcher](https://github.com/RchGrav/libth/blob/8b80e5f07c18d324d13d857a307dff4e4661eece/src/rec/motion_rect.rs#L196-L251) ended runs on any [cell-field difference](https://github.com/RchGrav/libth/blob/8b80e5f07c18d324d13d857a307dff4e4661eece/src/rec/motion_stage.rs#L169-L175). [Regions without IDs](https://github.com/RchGrav/libth/blob/8b80e5f07c18d324d13d857a307dff4e4661eece/src/rec/regions.rs#L245-L278) could then acquire separate histories by geometry. This is a plausible cause of the reported fragmentation. Reproduce it on the actual integration build.

Check [styled empty padding](https://github.com/RchGrav/libth/blob/f8bf887652fce2736d34ec402d96cfb2c76773a8/src/pinot/compose.rs#L433-L456), [VT scroll operations](https://github.com/RchGrav/libth/blob/f8bf887652fce2736d34ec402d96cfb2c76773a8/src/pinot/vt.rs#L299-L326), [native wheel routing](https://github.com/RchGrav/libth/blob/f8bf887652fce2736d34ec402d96cfb2c76773a8/src/ffi_rec/playback.rs#L221-L232) and [web history](https://github.com/RchGrav/libth/blob/f8bf887652fce2736d34ec402d96cfb2c76773a8/web/history.js#L70-L101). [Rotation against a keyframe](https://github.com/RchGrav/libth/blob/f8bf887652fce2736d34ec402d96cfb2c76773a8/src/pinot/recorder_commit.rs#L72-L84) is a compression decision. A history event needs its own evidence.
