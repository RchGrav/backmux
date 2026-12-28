# First live FluiTTY presenter experiment at f4c073c5

See [pinned integration](pinned.md) for current code, tests and build instructions. The initial workspace snapshots below document the development sequence.

**Review decision** • Retain this as a separate Linux test build. The native cursor fix stands alone. The experimental clean output path reconstructs the visible mux from Backmux's composed cells using the real FluiTTY presenter. It is slower on the measured workload. It does not complete the semantic layer migration, engine effects or B0. No installed program uses this path.

## Evidence and build

Following the initial scene and core checks, square_earth added fluitty-render and fluitty-present in the Mac working tree. The four-crate snapshot compiled unmodified in a temporary copy with workspace members limited to the available crates. From that root, `sha256sum crates/*/src/*.rs | sha256sum` yielded `e6cb512d4b8f82ca5a2d6131ce99ce0ae58ed15e7b5168df2e03b5ef0adb7f38` and clean_ansi.rs alone was `dff503964e54c6af5062e92e925d35e9cd0706ff64abb8048ae9f9aad22e28dc`. These were uncommitted private inputs. Recheck against the published workspace before relying on any result. The FluiTTY source itself is not redistributed here.

Use an isolated host worktree and an absolute `engine` directory containing compatible external crates. Keep the test binary and its Rust library in the same private directory. The optional make fragment leaves ordinary targets unchanged.

```bash
(cd "$engine" && cargo build --offline && cargo build --offline --release)
make -j16 backmux backmux-test
bash experiments/fluitty/check.sh "$engine/target/debug" "$capture"
out=$(mktemp -d)/live
make -f Makefile -f experiments/fluitty/live.mk live-check ENGINE="$engine/target/release" OUT="$out"
BACKMUX_TEST_BIN="$out/mux-demo" BACKMUX_TEST_ONLY='test_(cursor_control|send_keys_follow_cursor|compositor_|slide_shows|motion_alt_resize|zoomed_terminal_resize|modal_shortcuts|windows_panel_|scrollback_of_a_pane|live_rows_in_scrollback|terminal_owned_prompt_scrollback|scroll_focus|help_pages_fit|recording_overwritten_wide|screenshot_last_alt|screenshot_image_draws_cjk|idle_recording_markers|fields_edit|attach_repaints|layout_keeps|zone_swap_keeps)' bash tests/test_backmux.sh
python3 scripts/bench_tui_output.py --pairs 2 ./backmux-test "$out/mux-demo"
```

Use [the native capture recipe](acceptance.md) with `b="$out/mux-demo"` to exercise this path. The first 120×36 smoke used a debug engine, with timed cat, CJK input, Window Panel and last-alt capture. The release-engine experiment passed the same 28 focused Backmux tests including real alternate-screen resize, zoom and input, panel drag and resize, menu actions, help dismissal, zone swaps, cursor keys, live history, recording, capture and attach. These are behavior tests. Some checks run outside presentation. There is no claim of full visual coverage of every widget in the matrix.

### What runs

* [live.mk](../../experiments/fluitty/live.mk) compiles a separate mux_draw object so only that final flush goes to [live.c](../../experiments/fluitty/live.c). This test translation unit includes the existing C compose implementation to keep private shadow access local. It stores the accepted cells and cursor for control screenshots. It never sends the same frame through two writers. Independent manager, chat and inline restoration calls retain their existing code.
* [live.rs](../../experiments/fluitty/live.rs) borrows the actual pre-ANSI frame, cursor, shape, title, modes and marks. [cells.rs](../../experiments/fluitty/cells.rs) projects to CellRecord and ClusterTable. One CleanFramePresenter receives ComposedCellFrame and TerminalModeWant. The existing synchronous writer consumes its borrowed bytes. Only success produces WriteAccepted. There is no synthetic display ACK. Invalidation discards the session. This test assumes one full-screen client per process, with teardown at exit. No shipped application ABI was added.
* [projection.rs](../../experiments/fluitty/projection.rs) also uses real DamageSet runs with a full frame, a short acceptance and exact remaining suffix, an unchanged frame emitting no bytes, a one-cell edit and restoration. The C fixture parses FluiTTY's output through Backmux at cold and restored points. The comparisons passed at 80×24, 120×36 and 252×70, respectively 5895, 8459 and 22281 total encoded bytes including edits. Compare glyphs, marks, widths, attributes, color origin, indices, RGB and visible cursor. A displayed space equals an untouched blank for this display check only. HSNAP3 cannot prove OSC 8 targets, mode history or glyph identity. A short acceptance test is independent of real transport stalls.
* These paths flatten host geometry at the existing final boundary. No semantic history, role recovery, per-layer lease ownership, OSC 8 URL resolver, scheduler or physics in the adapter. Full-frame conversion and synchronous output remain. Use only isolated test input. Inline sessions, multi-client reuse, reconnect, short write recovery in the live reactor, default title preservation, cursor blink and large backlogs need explicit tests. Test-only code mirrors the existing main flush call's limited error handling. Do not install this as an alternative renderer.

## Cost of the first live integration

Same [10 s ASCII workload](performance.md), two pairs AB then BA, ordinary program recording on, FX and compositor recording off. Both binaries are Backmux **test** builds using the same native cursor fix and -O2. The native binary was built before the commit, the prototype after documentation and tests, with the same host production sources. External Rust crates release opt-level 3 thin LTO, test bridge rustc -O panic abort. Dynamically loaded libdemo.so SHA-256 `90731b2fa2525d3cdcd2b52bc1dc85e402e2468b9713b99a3d4c782ab78509ec`. See cases live and live-profile in [raw data](runs.jsonl).

| Order | Client % | Program broker % | Outer % | Client write bytes |
|---|---:|---:|---:|---:|
| Native |5.390|1.198|7.487|332980|
| FluiTTY |11.080|1.298|7.886|334357|
| FluiTTY |10.879|1.098|7.885|334357|
| Native |5.191|1.198|7.488|332980|

Additional 997 Hz client profile, 1024 user samples, no samples reported lost. vterm_screen_get_cell 137, render_cell_from_tables 75, build_rendered_grid 72, comp_blit 72, present_clean_frame 66, backmux_screen_cell_of 40, adapter convert 36, ClusterTable::intern 24, malloc 19 and cfree 17. The experiment adds both a full host conversion and per-cell owned string construction in the presenter. The latter rebuilds its grid before applying damage. This identifies real work in both components. It does not isolate either as the sole cause or predict the optimized implementation. The byte delta is small. The regression precludes promoting this route.

### Next tests with square_earth

The four-crate workspace test run failed to compile present_conformance.rs:158 (E0502, borrowed cells mutated before frame reuse). Excluding fluitty-present passed 17 tests. A later six-crate copy included HostOutputSession, FFI, effects and HistoricalSpanPayload. That copy failed to compile host.rs:366 because ClusterTable lacked PartialEq and Eq (E0369, E0277). Both findings went to the owner. The tested live path uses the directly compiled presenter. No assumption that the repository tip contains or fixes these snapshots.

1. Rerun workspace tests on a pinned revision and use HostOutputSession with effects disabled for clean parity. Its wrapper delegated to the same presenter in the inspected source. Validate progress after stalls, title and link changes, invalid input, generation reset, and lifetime through orderly close.
2. Backmux should supply actual committed deltas with retained source identities, stable layer payloads and revisions before final encoding. Preserve DEC groups and independent history. FluiTTY should consume spans before string expansion and avoid per-cell heap objects on the common scalar path. Coalesce pending damage under pressure. This snapshot appends runs while blocked. Review both cost and memory with the owner.
3. Compare the same terminal updates at equal fidelity after each change. Include a sparse one-dot and cursor-only case with visited-cell counters, randomized coverage versus full output, long scroll, protected layers, bounded partial writes and queue exhaustion. Require B0 before production adoption.
