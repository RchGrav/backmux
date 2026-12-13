# Recording search implementation and verification, 2026-12-12

The installed Backmux player and the exported HTML player both found the same checksum failure among 4,107 lines.
Both reconstructed the terminal at transfer 2783. Returning to search preserved the text and both exclusions.

[Open the standalone demonstration](demo.html) · [Search controls and presentation actions](README.md)

## Revisions and installation

| Component | Revision |
| --- | --- |
| Backmux dev at inspection | `f19d4da3e84d2a2a0edcdb88a7d6d4dcc402bb9b` |
| libth main at inspection | `3e9b553cfbe48d418de1286ae96c3d67719dcc80` |
| Published libth main and Backmux submodule | `5a5a774c3414731e7072b08f5d5144b487bdb73c` |
| Installed Backmux implementation | `04e02f41f5bd2ed7a1be7f83ed8054c8d511611f` |

The original installation reported `0.5.0-f19d4da`. Both repositories were clean.
I published libth first and checked its remote branch before committing the Backmux submodule update.
This report, the demonstration and screenshots follow the installed implementation in a documentation commit.

I ran `make -j6 PREFIX="$HOME/.local" install`. A fresh Bash login selected `/home/rich/.local/bin/backmux`, version `0.5.0-04e02f4`.
The build and installation shared SHA-256 `e6090ea210959c21814fc117128689a9e1d9ba180fd5fad3d7e72e65e161ddf5`.
The user installation skipped system AppArmor setup. Verification used temporary stores and left user recordings, profiles, layouts and configuration in place.

On Linux, the installed test checked each Backmux executable in its temporary home through `/proc/<pid>/exe`.
All 12 matched the installed file. The process IDs were 771388, 771392, 771532, 771537, 771604, 771614, 771621, 771623, 772040, 772045, 772102 and 772110.
The test ended its own sessions. The separate manual test store also had no running processes after cleanup.

## Recovery and coverage

I reviewed Hold at [a9c1091](https://github.com/RchGrav/hold/tree/a9c109117094d10bb85621eef06f9302be58da7b).
The relevant files were `src/viewer/tty.c`, `src/viewer/filter.c`, `include/hold/log_viewer.h` and the viewer filter tests.
The notes were in `docs/future/viewer-fixes-before-0.5.md` at that revision. They later moved to `docs/archive`.
Commit `afcef82` removed the viewer. Backmux already retained related viewer code and a threaded archive filter.

Hold's `reset_filter_navigation` could keep the previous page's next byte offset as a search limit.
The forward and backward readers returned bounded batches. A full cache or local limit could stop continuation before either end.
I checked `refill_cache`, `continuation_pending`, `continue_scan_tick` and the local limit flags.
The Backmux change removes the inherited page limit on filter edits in `src/viewer/page.c`.
Recording search has its own completion state. Filling a page never signals completion.

The player retains type-to-filter, Backspace, Space or click for examples, reset, navigation, line numbers, timestamps, wrapping and source labels.
It adds Ctrl-Z to remove the last example and Enter to reconstruct an occurrence. Press f to return.
Hold's literal substring search respects case. The separate Backmux archive viewer retains its case-insensitive comparison.
It now receives search and file events, reapplies filters on growth and opens playback for logical lines.

## Discovery and memory

The implementation follows the [recording report](../backmux_implementation_and_verification_20261212.md), [region report](../playback_regions_verification_20261212.md) and libth SPEC amendments A27 through A29.
The archive and screen encodings remain unchanged.

- Native search uses a private reader and a Rust worker in `src/ffi_search.rs` in libth. The worker sends page notifications through a socket.
- The worker checks commands at scan checkpoints. It publishes early results and subsequent batches every 128 checkpoints or on edits.
- The HTML player embeds `web/search_worker.js` and its recording decoders. A message channel schedules batches of 512 to 16,384 discovery steps.
- Both workers associate replies with the current investigation and edit generation. A result retains a logical version or screen operation position.
- Logical discovery alternates around the selected line. Screen discovery visits 32-beat windows around the playhead. Results appear chronologically.
- Each candidate belongs to one bucket for its longest matching prefix. An edit revisits the buckets affected by the changed suffix.
- Each worker keeps extracted text once per occurrence. The native worker indexes visible references in an ordered set. The browser keeps a sorted array.
- Deletion restores retained candidates without rereading the source. Rebuilding a broad visible set and applying exclusions still take time proportional to the candidates or more.
- Search creates no persistent index. Memory grows with the occurrences and their text. The browser worker also holds its own decoder inputs.

The exclusion stage compares up to eight examples independently. Each profile retains up to 64 unique lowercase FNV-1a hashes.
Terms contain at least two ASCII letters or digits. A Sørensen–Dice score of at least 0.45 hides the candidate.
Changing the text preserves the examples. New arrivals pass through the same tests.

## Time and terminal state

Logical appends extend one occurrence. Replacements can preserve earlier versions.
Screen search examines indexed displacements, changed rows at beat boundaries and cursor transitions within beats without scrolling.
A stationary row can span many beats. Equal lines on separate logical records or successive displacements remain separate.
Testing found a region marker and its corresponding physical scroll could count one displacement twice.
Both workers now compare the operation sequence before merging the pair.

Enter uses a logical version ordinal or screen move position. Playback resumes at the corresponding fraction of the beat.
Region search uses the history available under the pointer at the selected time, including the current rows.
Application-managed history follows the selected rectangle. Terminal-managed history covers the terminal.
A file event triggers a live update. The worker rereads the mutable tail and rebuilds candidate membership.
Home keeps the oldest match selected. End follows the newest match.

## Verification results

| Check | Result |
| --- | --- |
| libth `cargo test` | 113 passed, including three new search tests |
| `cargo build --lib --target wasm32-unknown-unknown` | Passed with an unused-method warning in `layout.rs` |
| `cargo clippy --all-targets -- -D warnings` | Failed on 23 existing findings in motion, presentation and Format 6 code. None identified the new search modules. |
| Backmux `make lint`, `git diff --check`, `./viewer-test` | Passed |
| Selected `tests/test_backmux.sh` cases | 25 passed, 0 failed, 0 skipped |
| `tests/test_agent_registry.sh` and `tests/test_acp_msg.sh` | Both passed |
| Installed nested terminals | Passed at 100×24 and 80×24, including compact and full search help |
| Offline Chromium | Passed at 1080×720 using Playwright Core 1.66.0 and Chrome for Testing 159.0.8154.6 |

The Rust tests compared interleaved refinements against exhaustive substring matching during insertion of 10,000 records.
A second fixture contained 1,025 matching lines and nine markers. All three starting positions returned every match with a seven-row page.
The screen fixture covered repeated writes within one beat, a stationary header and markers spanning a chunk boundary.

The installed tests used `send`, `wait`, `peek` and `peek --image` in nested sessions.
The browser tests read the same recordings offline and checked canvas text, result counts and browser errors.
The reference lines came directly from `tests/search_workload.py`. Nine markers were present from the beginning, middle and end of browser playback.
Native playback returned the same nine markers from both ends.

| Demonstration step | Matching lines |
| --- | ---: |
| Reset | 4,107 |
| Type error | 660 |
| Append s | 0 |
| Backspace | 660 |
| Exclude worker retries | 288 |
| Exclude gateway timeouts | 1 |
| Undo after handoff | 288 |

The guided export uses [presentation.json](presentation.json). The orchestrator drives the same search handlers as the viewer.
It seeks to the checksum failure, reopens the results and hands control to the viewer at 13 seconds.
The browser test reversed an exclusion and reset the query after handoff. A separate check enabled the classic CRT profile and found one checksum match.

The adjacent-region workload emitted L00 through L39 and R00 through R39.
The browser counted ten results for each of eight prefixes. The left region had 40 available rows.
Filtering L05 preserved R30 through R39, both headers and the footer. Enter reconstructed L05 through L14.
Reverse and forward native playback removed and restored the final audit marker in history.
Browser seeks reproduced that change. Recording-wide search retained the marker at the start.
Live tests kept the oldest marker visible through 50 arrivals, followed the newest with End and matched new output in the log viewer.

[Live search](native-live.png) · [Native region](native-region.png) · [Native seek](native-seek.png) · [Browser results](web-results.png) · [Two exclusions](web-filter.png) · [Browser seek](web-seek.png) · [Browser region](web-region.png)

## Reproduce the interactive checks

Use a new output directory. The browser script requires Playwright Core and a Chromium executable.

```sh
out=$(mktemp -d)
python3 tests/check_search.py "$HOME/.local/bin/backmux" "$out"
CHROMIUM=/path/to/chromium node tests/check_search.cjs "$out"
```

## Limits and unverified cases

- Native recording search requires local recording files. Linked-machine playback remains available. Raw logs have no playback timeline.
- The HTML scope is the current exported segment or clip. Switching segments resets the investigation.
- Mixed recordings search the current representation first. Discovery does not interleave the two representations globally.
- Spatial matching works on physical rows. It cannot join arbitrary wrapped screen rows or recover changes omitted by recording.
- An intermediate overwrite during a scrolling beat can escape detection. Arbitrary application redraws can make row identity ambiguous.
- The results use search colors. Playback restores recorded styles. Complex emoji widths and combining sequences were not exhaustively compared across renderers.
- Region recalculation can lag a moving playhead until the current scan finishes. Large candidate sets can delay edits. No maximum latency or memory target was established.
- The native query buffer allows 511 bytes. Browser and operating system shortcuts can intercept keys.
- Verification covered Linux, selected Backmux suites and one Chromium build. It excluded macOS, other browsers and a full Backmux test run.
