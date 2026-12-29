# Progressive terminal and log search

**Backmux and libth · v1 implementation contract · 29 December 2026**

Start reading the closest matching output immediately. Continuing discovery must leave the text under the reader’s eyes stationary. In a recorded terminal, typing a query should reveal the actual historical screen in the same pane. In a text log, it should locate the line in context. Agents must be able to retrieve the same evidence without moving anyone’s view.

Sections 1–6 specify target behavior. Section 7 contains acceptance cases. Section 8 identifies the inspected code and open defects. This proposal changes no runtime on its own. It complements the [existing search guide](../README.md), [earlier verification report](../verification.md) and [Pinot recording contract](../../pinotcord-spec.md). Preserve working features on the integration branch even if they postdate this snapshot.

## 1. Capture and search are independent choices

| Source | Preserve | Default interactive search |
|---|---|---|
| Managed process with plain output | Ordinary directly readable log, existing follow behavior and process tracking without a resident helper in plain server mode | Nearest line, stable line reference, text selection and copy |
| Pipe input and screen model | Existing pipe semantics, input, logs and screen inspection | Use the available history. Expose historical screens only where captured |
| Local terminal or terminal application launched under a recording shim | PTY, logical history, spatial state, operation ordering, cursor, geometry and timings | Nearest matching frame in place, with line search available |
| Plain SSH fallback | Locally recorded view of the SSH terminal where available | Search that recording within its actual coverage |
| Live attachment, local replay and exported HTML | Independent view, playback and search state per viewer | Same frame semantics for the same retained source, scope and geometry |

Keep the launch path, storage format, transport and search presentation independently selectable. Opening search leaves the managed process, inputs, output retention and file format unchanged. A plain text file remains useful to ordinary file tools. When a raw line has a valid association with a recording, keep the existing jump to playback. A raw offset alone cannot identify an exact historical screen.

**Current entry points.** [Server mode](https://github.com/RchGrav/backmux/blob/f70c690ca5d185c844f1da9a0421614290fe00d4/src/cli/help/commands/server.txt#L3-L17) and [launch options](https://github.com/RchGrav/backmux/blob/f70c690ca5d185c844f1da9a0421614290fe00d4/src/cli/help/reference/launch.txt#L25-L45) distinguish plain `-d`, exit tracking, pipe `-di` and PTY `-dt`. The [log viewer](https://github.com/RchGrav/backmux/blob/f70c690ca5d185c844f1da9a0421614290fe00d4/src/cli/help/commands/logs.txt#L5-L26) supports filters and follow. A derived [clean transcript](https://github.com/RchGrav/libth/blob/f8bf887652fce2736d34ec402d96cfb2c76773a8/src/pinot/clean_log.rs#L1-L6) is a further view of captured output.

**Remote continuity.** The [shim holder](https://github.com/RchGrav/backmux/blob/f70c690ca5d185c844f1da9a0421614290fe00d4/src/shim/holder.c#L71-L106) can capture a terminal through libth. Stream and login paths can carry raw output. The [relay](https://github.com/RchGrav/backmux/blob/f70c690ca5d185c844f1da9a0421614290fe00d4/src/runtime/shim_relay.c#L9-L30) resumes acknowledged progress. A spool can retire acknowledged data. For direct remote queries, run libth where the retained range is available. Merge local and remote coverage by execution and source position. During reconnection, prioritize the requested neighborhood, reconcile overlaps once, retain the search anchor and distinguish unavailable history from a searched gap. An attachment change must not restart the process. The transport can carry query edits and occurrence references without sending a screen per candidate. This is a target for remote parity, separate from existing local search handles.

## 2. Two kinds of evidence

**Line search** answers “Where did this text occur in the output?” A raw record has a source position. A [logical line](https://github.com/RchGrav/libth/blob/f8bf887652fce2736d34ec402d96cfb2c76773a8/src/pinot/logical.rs#L85-L130) has a buffer identity, line identity and version. Preserve earlier replacements, primary and alternate scrollback histories, hard line endings, concealed canonical suffixes and original copyable text. Respect the existing text normalization, exclusion and redaction semantics of each interface.

**Frame search** answers “When could I see these characters together?” A frame includes visible logical content and spatial rows, including pinned widgets and full-screen TUIs. Determine visibility from terminal operations, layout and the [viewport compositor](https://github.com/RchGrav/libth/blob/f8bf887652fce2736d34ec402d96cfb2c76773a8/src/pinot/compose.rs#L135-L195). Preserve the original recorded viewport as the default evidence for historical visibility. A differently sized viewer can pan to the hit or reproject text without changing the underlying time or identity. A requested reflowed view must be identified as such.

- A word scrolled out of sight can still match logical history. A concealed suffix becomes a frame hit when revealed. A transient spatial overwrite can be a frame hit even when absent from the final transcript.
- A visible match can persist across idle time and can disappear and reappear. Keep disjoint visibility intervals. Preserve the order of multiple changes inside one beat, including same-time changes. Never assume the logical line count equals the number of occupied display rows.
- Derive matches from the authorized terminal source before decoration. Retain grapheme and original byte or cell mappings through folding, soft wrapping, wide cells and combining marks. Copy the original authorized text. Respect active chapter, region, history and source bounds.
- A logical revision can have several placements. Track the revision once and reference its placements. Revisions on different runs, buffer slots or reused row coordinates remain distinct.

**Occurrence identity.** Use the existing opaque recording occurrence wherever possible. Internally retain the execution, buffer epoch, source revision, operation position and match range needed to reconstruct the result. Time alone, row number alone and index in a sorted result array are insufficient. Preserve separate intervals for navigation and a union for drawing the scrubber.

## 3. Similarity without loss of evidence

Keep the existing FNV mechanisms separate. Their intent and thresholds differ.

| Mechanism | Existing behavior to preserve |
|---|---|
| [Spinner and timer grouping](https://github.com/RchGrav/libth/blob/f8bf887652fce2736d34ec402d96cfb2c76773a8/src/search/dedup.rs#L88-L131) | Strip ANSI for profiling, lowercase alphanumeric tokens, omit single nondigit symbols, normalize durations such as `250ms` and `1s` to `#dur`, retain up to 64 distinct FNV-1a 32-bit values. Group when set cosine similarity exceeds 0.85. For two empty profiles compare trimmed text. |
| [Exclude by example](https://github.com/RchGrav/libth/blob/f8bf887652fce2736d34ec402d96cfb2c76773a8/src/search/profile.rs#L1-L31) | Distinct lowercase ASCII alphanumeric terms of length at least two, up to 64 FNV-1a 32-bit values. Hide a candidate when any active example reaches Sørensen–Dice similarity 0.45. Preserve undo, reset, existing interface limits and saved filters. |
| [Scrollback reconciliation](https://github.com/RchGrav/libth/blob/f8bf887652fce2736d34ec402d96cfb2c76773a8/src/pinot/thalt.rs#L33-L99) | Prefix fingerprints help align re-emitted or truncated history across redraws. Preserve the existing sequence and content checks. This serves a different purpose from search grouping. |

For nonempty sets with lengths `a` and `b` and intersection `i`, the grouping comparison is `10000*i*i > 7225*a*b`. Exclusion uses `40*i >= 9*(a+b)`. Keep folded text comparison for literal query membership. Neither similarity score establishes that a string appeared on a particular screen.

**Required order.** Preserve exact accessible revisions or replayable references first. Match each relevant revision, apply the user’s exclusions and derive the times when it was visible. Group results for readability with references back to their members. A group label may summarize several observations. A query for a specific value must recover only the instants containing it. A skipped or excluded observation must leave its source intact. Preserve copy, selection and playback for a matching member.

**Example.** The same row reads `fetch data from server 250ms` at beat 11 and `fetch data from server 1s` at beat 12. A grouped view may display one operation. Searching `250ms` must find 11 alone, `1s` must find 12 alone, and `fetch data` must find both. Replacing the first string with the last and extending its timestamps loses evidence.

## 4. Discovery starts at the reader

**S1 · Freeze the origin.** Capture the playhead and operation, or the selected log reference, at search entry. Honor explicit scope and navigation. Follow-newest is an explicit action. Merely opening at the live edge starts at the current end. Background appends, previews and worker updates leave the origin fixed. Preserve the chosen match when a refinement still selects that occurrence. When it drops out, find the nearest valid result from the user’s anchor. A deliberate navigation establishes a new anchor.

**S2 · Search outward.** Check the current screen or row first. From an interior position read in both directions, prioritizing the closest uncovered ranges. At an endpoint spend all available effort in the remaining direction. Reuse [previous and next active-beat lookup](https://github.com/RchGrav/libth/blob/f8bf887652fce2736d34ec402d96cfb2c76773a8/src/pinot/player_step.rs#L172-L209), indexed blocks and reversible operations. Use the predecessor to reconstruct state held across a silent interval. Work can decode forward within a window to establish exact state. Include enough boundary context for wraps, continued visibility and deduplication across windows.

Do this at the source reader. Sorting a completed forward scan by distance leaves the first result slow. Avoid a query-time walk over every block, decompression of the whole archive, export of all line strings, or construction of every matching frame before the local result. Use shared resident state or fetch the needed blocks and dependencies first. Physical chunks can cross or split the 3,840-beat alignment window. Follow the actual [chunk boundaries](../../pinotcord-spec.md).

**S3 · Resolve the nearest result once.** In line mode rank by distance in source records. In frame mode rank by distance to the nearest contained visible instant. A match already on screen has distance zero, even if its first appearance was minutes earlier. Use exact integer source times and operation order. For a new tie, prefer the earlier position, then stable source order. This tie rule is a proposed common default.

Each direction reports which ranges it has actually searched, including ranges with no hits. Commit the best eligible match as soon as no unresolved range can produce a closer or tie-winning hit. This usually requires just the local neighborhood. A farther answer from a faster worker stays provisional. Crossing an unavailable range leaves that portion marked incomplete. The other ranges remain usable.

**S4 · Keep the visible result still.** Pin the committed occurrence, physical display row and wrapped segment. Fill empty positions around it in source order. Reserve unfilled positions until their neighbors are known. Preserve the pointer map and selection through incoming batches, completion, redraw and tail growth. A worker notification may update counts, progress and unfilled slots. It cannot scroll existing results, reland the playhead or trigger a second jump. A geometry change may clamp the anchor to the nearest valid display position. Preserve explicit Home, End, paging, navigation, follow and exclusion controls.

In terminal mode, show and highlight the confirmed frame immediately in the existing pane. Continue playback or navigation on user action. In line mode, Enter can open a confirmed associated occurrence immediately. If pressed before confirmation, fulfill it on that generation’s first confirmed result. An empty partial batch leaves the request pending. A superseding edit invalidates stale navigation. Preserve playback through matching intervals in both directions, gap skipping, looping, pause, copy and return to live.

**S5 · Publish progress independently.** Visually distinguish matching intervals, searched intervals without matches and unresolved intervals. Gray only confirmed misses. Keep counts provisional while discovery continues. A selected row may change rank in a sorted set without moving visually. A full page is not proof of completion. Report no matches only after the available scope is exhausted. Report unreadable ranges separately.

## 5. Progressive filtering and resource use

1. One source traversal feeds concurrent refinement work. Feed each added character only candidates surviving its prefix, including late arrivals. Search identity includes the run, source revision, scope and edit generation. Preserve valid older work by refining it to the current query. Discard stale UI messages.
2. Store compact occurrence references, offsets and matching depth. Share decoded text through the source or a bounded cache. Each occurrence belongs to one longest-prefix bucket. Represent successive filters by membership changes. A worker must be able to forward a reference without copying the line or replaying the terminal per key.
3. On replacement or paste, find the shared normalized prefix. Revisit only affected buckets. Coalesce obsolete intermediate work. Keep substring offsets or equivalent information sufficient to handle repeated words in a single row.
4. Backspace reunites retained buckets. Once their descendants no longer need them, the broad one- and two-character stages can release their allocations. Record the shortest recoverable prefix. When an edit crosses that floor, reconstruct only missing coverage from the closest retained source and continue outward. Never reclaim a stage while its reader still depends on it.
5. Schedule bounded work batches on the available workers. The foreground can handle input and draw while discovery continues. Process appends and the mutable tail without restarting all settled work. Preserve the anchor across a tail replacement, invalidate any withdrawn occurrence explicitly and avoid counting overlapping ranges twice.

Measure peak memory separately for decoded windows, candidate references, query stages and outgoing pages. One tag per retained occurrence limits duplicate work. It does not guarantee an absolute byte bound for every possible input. Benchmark a broad one-character query, a highly selective suffix, fast edits, backspace and continuous live output.

## 6. One result for people and agents

Preserve these existing interfaces. The first-result semantics below are the target for interactive recording search.

| Interface | Use |
|---|---|
| [`logs.search`](https://github.com/RchGrav/backmux/blob/f70c690ca5d185c844f1da9a0421614290fe00d4/crates/backmux/src/api/logs.rs#L107-L175) | Literal, case-sensitive retained line matching, line IDs, exclusions and masked byte cursors. Preserve raw-log semantics. |
| [`console.search`](https://github.com/RchGrav/backmux/blob/f70c690ca5d185c844f1da9a0421614290fe00d4/crates/backmux/src/api/console_search.rs#L1-L23) and [`history.search`](https://github.com/RchGrav/backmux/blob/f70c690ca5d185c844f1da9a0421614290fe00d4/crates/backmux/src/api/history.rs#L167-L204) | Project discovery. An indexed or plain text hit identifies a source. Use a genuine occurrence when a recording supplies one. |
| [`recording.search.*`](https://github.com/RchGrav/backmux/blob/f70c690ca5d185c844f1da9a0421614290fe00d4/crates/backmux/src/api/actions.json#L83-L88) | Interactive handle, edit, progressive page reads, navigation, exclusions, completed bookmarks, restore and close. |
| [`recording.reconstruct`](https://github.com/RchGrav/backmux/blob/f70c690ca5d185c844f1da9a0421614290fe00d4/crates/backmux/src/api/recording/frame.rs#L31-L73) | Reconstruct the recorded occurrence. A screenshot selected by an elapsed millisecond can address a different operation. |

**Existing call sequence.** Open a search with `target`, `query` and explicit `at_ms` for the viewer’s playhead. The published [scope defaults](https://github.com/RchGrav/backmux/blob/f70c690ca5d185c844f1da9a0421614290fe00d4/crates/backmux/src/api/recording/mod.rs#L92-L119) differ for whole recordings and regions. Read with the handle, last returned cursor and `until="page"`. Edit that handle as the query changes. Reconstruct with the returned opaque occurrence. Close the handle when finished. Keep process identity and execution identity distinct across restarts.

**Proposed additive response contract.** Expose `nearest_ready` independently of `done`, the selected occurrence, searched coverage and changes in matching intervals. Preserve existing generation, cursor, rows, selected index, cache counters and failure semantics. Bind updates to the relevant handle and generation. A receiver that missed intermediate updates needs a fresh snapshot or the cumulative changes since its cursor. The existing [page API](https://github.com/RchGrav/backmux/blob/f70c690ca5d185c844f1da9a0421614290fe00d4/crates/backmux/src/api/recording/pages.rs#L145-L229) can publish the latest page. A dropped intermediate message cannot be the only copy of a required change.

An agent can reconstruct a confirmed hit while the recording continues, with no effect on the user’s playhead, console input or selected pane. Keep existing masking before indexing, matching, counting, copying and returning results. Preserve prior line-oriented clients and explicit full-result requests. Document equivalent behavior for the native player, web live view, exported HTML and interactive agent API.

## 7. Acceptance cases

Exercise intermediate publications and the visible UI. A correct final page alone cannot demonstrate progressive behavior. Use controlled worker completion order, including delayed, reversed and interleaved delivery.

| ID | Exercise | Required observations |
|---|---|---|
| T01 | Plain server, optional waiter, pipe input, detached PTY, recorded shim, plain SSH fallback | Existing process lifetimes, readable logs, input capability, recorded coverage and attachment behavior survive. Raw-only results have line references. A recorded application supports frame search. |
| T02 | At 10 s, matching instants at 1 and 9 s, then add one at 18 s | First visible jump is to 9 s both at the live edge and inside history. No jump to 1 s. |
| T03 | Search at beat 520. Delay a hit at 518. Deliver a partial page with no matches or with a hit at 3 | Exactly one jump to beat 518 as soon as closer positions are exhausted. A pending Enter resolves then. No false empty state. |
| T04 | Log record 100 stays selected as 1, 3, 11, 21 and 41 matches become available | Its screen row and wrapped segment stay constant at every publication. Existing text stays put. A click selects the displayed reference. Test with follow off, then explicit End. |
| T05 | Type `e → er → err → erro → error` while both scans are busy, then backspace to `err` and `er` | Each extension passes a subset for the same covered input. Undo within the retained range reads no source again. Force eviction through two characters and verify recovery below the floor. Include paste, Unicode and stale generations. |
| T06 | Timer example from section 3, repeated spinner, two equal lines on different runs, exclusion and undo | Exact beat membership and copy text survive grouping. Distinct occurrences remain separately addressable. Exclusions are reversible. |
| T07 | A matching screen holds for 20 minutes, clears, then returns. Include two rewrites inside one beat | A playhead in the held interval stays there. The blank interval stays excluded. Reconstruct each available intra-beat state exactly. No per-idle-beat index or output. |
| T08 | Reflow, ED 3, alternate scrollback slot, pinned input, alternate screen, concealed suffix, wide glyph, soft wrap and region filter | Compare actual reconstructed cells and copy ranges at boundaries. Verify logical-only text does not create false visible intervals. |
| T09 | Search as the live tail grows, seals and reconnects with overlapping history | Stable selection, no duplicate hits, correct coverage through chunk boundaries, explicit gaps and resumed work. No-match and incomplete remain distinct. |
| T10 | Human and agent use the same scope and anchor. Read partial pages, edit, reconstruct, bookmark, restore, close | Same confirmed occurrence and authorized screen content. Agent activity leaves the human view unchanged. Preserve existing raw cursors and full-result reads. |
| T11 | Cold and warm large archives. Move an identical neighborhood near the beginning, middle and end | Record source read order, bytes decoded before first correct hit, first-result latency, completion time, CPU, allocations and peak memory. Show that a nearby answer does not depend on scanning distant history. |
| T12 | Compare native, live web and exported HTML with repeated slow and fast inputs | Same landing and visibility for the same captured geometry. Test copy, return to live, matching-only playback, next/previous, highlighted time spans and explicit navigation during discovery. |

For each delivery record source revisions, fixture and command, first visible result, changes on every publication, final occurrence set and any differences. Compare against an exhaustive chronological reference on small fixtures. Measure first-correct-result and complete-scan timings separately. Include the [existing agent tests](https://github.com/RchGrav/backmux/blob/f70c690ca5d185c844f1da9a0421614290fe00d4/tests/mcp_actions.py#L220-L263) and add partial-page cases beside the completion checks.

## 8. Evidence and maintenance

The audit used [Backmux dev at f70c690](https://github.com/RchGrav/backmux/tree/f70c690ca5d185c844f1da9a0421614290fe00d4) and [libth main at f8bf887](https://github.com/RchGrav/libth/tree/f8bf887652fce2736d34ec402d96cfb2c76773a8). These were inspected separately. Reproduce on the working integration revisions before assigning a cause to a particular installation.

| Observation | Source and consequence |
|---|---|
| Original log algorithm | [The log search](https://github.com/RchGrav/backmux/blob/f70c690ca5d185c844f1da9a0421614290fe00d4/src/viewer/archive_search.c#L55-L107) alternates around the origin and refinements consume prior references. [Its collector](https://github.com/RchGrav/backmux/blob/f70c690ca5d185c844f1da9a0421614290fe00d4/src/viewer/archive_search.c#L148-L211) reclaims broad stages. |
| Moving line results | [The log view](https://github.com/RchGrav/backmux/blob/f70c690ca5d185c844f1da9a0421614290fe00d4/src/viewer/archive_tty.c#L68-L96) recomputes the top row on each redraw. In an isolated C probe of the placement calculation with 20 result rows, record 100 moved through zero-based positions 0, 1, 5, 10, 10 under T04. |
| Native playback | [Opening at the end](https://github.com/RchGrav/backmux/blob/f70c690ca5d185c844f1da9a0421614290fe00d4/src/console/play_search.c#L32-L61) requests [Last](https://github.com/RchGrav/libth/blob/f8bf887652fce2736d34ec402d96cfb2c76773a8/src/ffi_search.rs#L45-L56). The [Pinot scanner](https://github.com/RchGrav/libth/blob/f8bf887652fce2736d34ec402d96cfb2c76773a8/src/search/pinot.rs#L40-L76) walks active beats forward for whole-recording search. [Native selection and page placement](https://github.com/RchGrav/libth/blob/f8bf887652fce2736d34ec402d96cfb2c76773a8/src/search/worker.rs#L66-L129) are separate. [Candidate records](https://github.com/RchGrav/libth/blob/f8bf887652fce2736d34ec402d96cfb2c76773a8/src/search/candidates.rs#L1-L16) retain strings. |
| Browser landing | [The input handler](https://github.com/RchGrav/libth/blob/f8bf887652fce2736d34ec402d96cfb2c76773a8/web/search.js#L122-L141) seeks the first frame and clears pending navigation on an empty batch. [The worker](https://github.com/RchGrav/libth/blob/f8bf887652fce2736d34ec402d96cfb2c76773a8/web/search_worker.js#L79-L157) computes a separate row selection, merges spans and constructs frame lists. A row index and a frame index have different meanings. |
| Visibility | [Live row tracking](https://github.com/RchGrav/libth/blob/f8bf887652fce2736d34ec402d96cfb2c76773a8/web/pinot_reader.js#L181-L233) feeds [a coalescer](https://github.com/RchGrav/libth/blob/f8bf887652fce2736d34ec402d96cfb2c76773a8/web/search_dedup.js#L66-L120) that can overwrite an earlier duration. [Offline logical visibility](https://github.com/RchGrav/libth/blob/f8bf887652fce2736d34ec402d96cfb2c76773a8/web/search_worker.js#L201-L218) uses an estimated line lifetime. [Live logical visibility](https://github.com/RchGrav/libth/blob/f8bf887652fce2736d34ec402d96cfb2c76773a8/web/search_worker.js#L282-L296) can extend to the end of the snapshot. |

### Reproduce the browser cases

Run [search-probe.cjs](search-probe.cjs) with Node 24 against a trusted libth checkout. From this directory in a recursive Backmux checkout, run `node search-probe.cjs ../../../crates/libth`. For separate checkouts, supply the absolute path to libth. The first four probes use the actual input handler and worker with simulated DOM and scheduling. The last three pass synthetic spatial states through the actual live reader and search worker. These checks isolate ordering and match membership. They do not exercise a real browser layout or certify native behavior.

On libth `f8bf887`, six of seven expectations failed. Both 10 s cases jumped to 1 s. An initially empty batch produced no jump. The earlier partial hit sent the view to 0.1875 s instead of 32.375 s. The duration query for `250ms` returned nothing, `1s` returned both beats, and `fetch data` correctly returned both. The command exits nonzero for mismatches. Port the fixtures into the production test suites when the interfaces change.

### Ownership

Maintain this document as the cross-project search contract. Keep the [search guide](../README.md), [verification record](../verification.md), [agent scripting guide](../../scripting.md), action schemas, command help and [libth player guide](https://github.com/RchGrav/libth/blob/f8bf887652fce2736d34ec402d96cfb2c76773a8/PLAYER.md#L151-L171) consistent with delivered behavior. Keep format details in the Pinot specification. Cite stable case IDs in tickets and evidence. Distinguish a verified fix on one client from parity across clients.
