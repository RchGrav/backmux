# Retained Backmux console · Track D (#183)

Linux development branch `feature/fluitty-retained-tui` starts at `aa1e020045f1ddab750ca8258a6ace9bbdce0831`, libth `6ba54b77`. The adapter change is `dcd07cb9dcb0fd7ca119b0a1b048019fa24343aa` on `feat/f1-host-retained`. Backmux uses a combined FluiTTY commit from the supervisor. Use the exact revision in Cargo.lock. These local Git objects must reach an accessible remote before a fresh checkout can resolve them. No release or installation is implied.

## Ownership and update order

1. Backmux owns the process, VT, history, recording, logical layout, controls, Help topic and animation clock. The screen owner lends cells, dimensions, generation, delta base and half-open row spans to the console for a synchronous call. A screen identity follows a program view across layout changes. The display journal in `src/screen/screen_hooks.c` observes VT damage separately from recorder callbacks. Deferred vertical row moves stay hidden during synchronized output. Skipped bases, changed dimensions and alternate-buffer changes require fresh publication.
2. The C console adapter keeps scratch cells for existing widgets, inspection and explicit GUI capture. `mux_retained.c` restores exposed ranges on unchanged geometry. `mux_viewport.c` copies affected ranges and repairs clipped wide glyphs. The paint journal in `include/backmux/app_fluitty.h` has one slot per display cell and resets only the previous painted indices on ordinary updates. C supplies final ink ownership for controls that overlap. Rust feedback and watermarks mark the same journal.
3. The UI thread owns a Desktop per endpoint. `fluitty/retained.rs` publishes a PTY once per binding and then sends changed row spans. A second Hermite view reuses the same session. The adapter places lower-left-pinned views by adjusting their viewport and translation. Only Backmux can request a broker resize. Snapshots and live regions have separate bindings.
4. `widgets.rs` groups the paint journal into local regions. Adjacent equal-width spans coalesce. A translated region of unchanged size and contents keeps its surface and session. A changed live region publishes only differing spans. Split perimeters share a join group. Frame labels use the measured original glyphs, attributes and colors. Mixed styles or inconsistent widths keep their original cell runs. Name controls and editing keep the existing host hit actions.
5. After commit, changed cells and cursor endpoints update the text and protected planes. The presenter serializes ANSI once. The C inspection shadow advances only after a successful write. A local write acceptance conveys no remote presentation acknowledgment. `picking.rs` reads committed geometry for inspection and program pointer routing. Native widgets retain their input handlers. Pointer grabs survive focus changes on retained surfaces.
6. Effects consume display-local source changes and explicit events. The [Backmux weather package](../../crates/backmux-weather/README.md) owns the controls. With an active world, the adapter reads `staged_physical_layers()` before the commit, advances the world and calls `commit_and_present_retained` once. The engine masks the cursor, and the console borrows `last_retained_damage()` to update its inspection shadow. The combined host adapter accepts general composition data in both builds. Slim still links the general core through render. Clean capture precedes visual effects. Only an explicit visual capture receives the writable copy. No process recording format, cadence, detach, process ownership or palette change is intended.

| Requirement | Implementation and boundary | Evidence |
|---|---|---|
| V03/V12 split geometry and style | C supplies perimeter and original style. FluiTTY frame, title slots and StrokeJoiner resolve weights. Protected UI is presented over text. | retained_tests, divider drag, color and cluster tests |
| V04/V13 placement and picking | Session, view, surface, region and pointer identities belong to the endpoint. Window Panel and Terminal zones use distinct BM_PANELS offsets. Help, Jump, Chat, Search, Todo, approvals, notices, menus, settings and bar use painted regions. | retained_tests, adapter retained, mux_keys_help, zones_motion |
| V05/V06 zoom and crop | Viewport crop, pan and translation share a source. Zoom test supplies a combining glyph, then denies further glyph reads while moving. | retained_tests, fluitty_s2, motion, zoom navigation |
| V15 incremental projection | Per-row cache deltas and graph damage feed the presenter. Per-frame full raw-grid conversion and the flat FX owner plane are removed from normal PTY publication. | screen_sync_test.h, ordered span tests, sustained benchmark below |
| Capture separation | Pre-effect clean capture, opt-in visual copy, process recorder isolated | test_console_capture and multipane Pinot comparison |

## Scope and limitations

The C paint pass still calculates content for native widgets and keeps split cells for clean capture and visual sampling. UI regions retain visible fragments. Overlap or resizing can repartition them. Hidden portions of a widget require the host to repaint when revealed. History and raster travel tiles use pinned views of private image sessions. On same-size updates the host compares each row and publishes one bounding span per changed row using reusable scratch storage. The source comparison still visits the image. The layer and backing vectors survive. Inline attachment inherits an external terminal baseline and retains its original flush path. Layout changes and dirty effect source seeds can still require work across the viewport. A zero count of Braille cells in the clean fixture checks visual isolation only. It does not measure file byte identity or prove every recording workload costs zero bytes.

## Validation commands

Run from Backmux with the local staging object available. The focused tests retain the original weather assertions. No timing adjustment or reduced update cadence is used.

```sh
export CARGO_NET_OFFLINE=true
make lint
make -j16 backmux backmux-test screen-test viewer-test
cargo clippy --workspace --locked --all-targets -- -D warnings
cargo test --locked -p backmux-app --lib fluitty
cargo test --locked -p backmux-app --lib --no-default-features --features api-core fluitty
make test-fast
export BACKMUX_BIN="$PWD/backmux" BACKMUX_TEST_BIN="$PWD/backmux-test"
for t in console_fluitty console_motion console_zones_motion console_weather console_capture fluitty_s2 mux_keys_help; do
    bash "tests/test_$t.sh" || exit 1
done
make th6_text
BACKMUX_TEST_ONLY='test_layouts_|test_layout_retains|test_presets_arrange_the_window|test_dragging_a_line_is_kept|test_zoom_navigation_and_putty_keys|test_compositor_multipane_without_fx_vs_with_fx' TH6_TEXT="$PWD/target/dev-fast/examples/th6_text" bash tests/test_backmux.sh
```

This base has no test_layout_slots.sh. The registered layouts, presets and divider tests cover the available controls. The protected Makefile still depends on removed tests/fx_test.c through fx-test. Run the replacements directly. A separate slim link check uses `make -j12 VARIANT=slim TH_TARGET_DIR=target/183-slim obj/bin/backmux-test`. Copy that binary for testing before relinking the standard full build.

## Sustained scrolling

Compare both binaries on the same machine. The baseline is an archive of the starting revision and its pinned libth built with the same make profile. Use `python3 scripts/bench_tui_output.py --pairs 2 --payload ascii ./target/183-baseline/backmux ./backmux` and repeat with `--payload changing`. The harness alternates order. Each run uses an isolated home and nested console, 252×70 outer and 252×68 inner, 600 numbered lines at 60/s over 10 seconds. The first payload repeats abcdef0123 eighteen times. The second repeats one rotating A–Z letter 180 times per line. Both have effects off and compositor recording disabled. Normal holder activity remains enabled. Measure child client and inner broker user plus system ticks separately as percentages of one core. The producer and outer broker are separate processes. Terminal byte writes are observable, physical display refresh is not.

Linux WSL2, GCC 13.3 -O2, Rust 1.99.1 dev-fast opt-level 1. Early combined host c60d477f with engine a3d44087, measured before committing, versus aa1e0200. One paired run overlapped a dependency build. These samples expose the importance of dirty width and are unsuitable for a release speed claim.

| Payload | Baseline client | Retained client | Baseline broker | Retained broker |
|---|---|---|---|---|
| ASCII | 19.979 / 17.181 | 13.466 / 13.761 | 1.199 / 1.398 | 1.097 / 1.197 |
| Changing | 32.050 / 30.460 | 48.640 / 48.711 | 1.298 / 1.198 | 1.196 / 1.198 |

Linux perf sampling of the earlier dense trace on the adapter branch identified hash_one (9.78%), eval_filtered (9.37%), resolve_pose (7.90%) and resolve_at_space_pos (5.89%) as significant self samples. Shared hash functions can have multiple callers. Track A owns the render-side optimization. The host retains the full-width changing case to catch regressions hidden by nearly identical rows.

### Track C + D staging evidence

Host `3375453e44390f4d3c1a4b8eabfcfbef4d3ae54a`, combined FluiTTY `7a6a376b0318dc605ff6eeceeb1860ce54241747`. Fresh alternating samples in [retained-staging.jsonl](retained-staging.jsonl). No concurrent local builds during the pairs. CPU is a percentage of one core.

| Payload | Baseline client | Retained client | Baseline broker | Retained broker |
|---|---|---|---|---|
| ASCII | 19.050 / 19.050 | 10.377 / 12.869 | 1.097 / 1.097 | 1.098 / 1.097 |
| Changing | 27.235 / 32.857 | 47.152 / 46.772 | 1.097 / 1.698 | 1.097 / 1.097 |

The last dense baseline run wrote 6.95 MB versus about 7.03 MB for the other three. Idle over five seconds gave zero observed ticks and writes. A five-second blizzard with the same repeated payload consumed 51.875% client and 2.170% broker. Its producer was up to 31.6 ms late. This single run overlapped a live test near the end. These measurements precede the pointer release change.

Linux checks on this combined pin passed 156 FluiTTY workspace tests, four no-default adapter tests including documentation, strict workspace Clippy in both repositories, Backmux lint (0.521 s), both builds, screen and viewer tests, 20 FX and eight clean host tests. The seven live suites and ten selected integration tests passed. The 100×30 blizzard sample had scarf row 24, nose row 23 and 12/12 white torso cells. Clean vs opt-in capture contained 0 vs 323 Braille cells. The fast target ran 406 + 118 Rust tests with three ignored, then stopped at the missing legacy FX prerequisite after 27.232 s. An earlier run on the intermediate 1f41a9c revision also hit a transient WouldBlock in terminal_messages. Later runs passed that assertion.

At c0a4168b, the additional native grab case in test_console_fluitty.sh failed against the previous binary (only SGR press reached the process) and passed after the fix. A press delivered to a mouse-aware process keeps the same screen identity through release outside its viewport. Backmux uses the last valid PTY cell outside the surface. The graph and both host feature configurations passed again. The separate slim executable on 31d091c needed two missing web-disabled help-card symbols. After adding them it passed motion, Help and all nine zone speed checks. The full zones script timed out waiting for the recording control on slim.

## Review pair · Tracks A, C and D

Backmux `5d5132f69047d5dd1810fe7ea4c00c96a86eb071` pins FluiTTY `5177e74a97b5e4500d09e3ff86c78208747c8f1c` on combined base `6614650dc85e4ff2e5337d3f79a6548977e7a2e3`. [Raw review runs](retained-review.jsonl) use the same starting revision and method above. The last line is a separate profiled run excluded from the pairs.

| Payload | Baseline client | Retained client | Baseline broker | Retained broker |
|---|---|---|---|---|
| Changing | 27.333 / 28.255 | 22.671 / 22.240 | 1.197 / 1.098 | 1.198 / 1.097 |
| ASCII | 18.854 / 26.672 | 13.865 / 10.574 | 1.197 / 2.189 | 1.696 / 1.197 |

- Dense scroll averaged 19.2% less client CPU over two pairs. Each client wrote 7.033–7.034 MB. The ASCII producer ran up to 18.6 ms late on one candidate and 18.1 ms late on one baseline. Avoid extrapolating from the ASCII mean.
- With `--idle --seconds 5`, client and broker each registered zero ticks and writes. With `--effect blizzard --seconds 5` and 300 lines the client consumed 24.472% and broker 1.194%. This is one active weather sample. No end-to-end frame rate claim.
- The Track A contiguous row evaluator requires an opaque topmost view. A display-wide stroke surface in front of it defeated that optimization even with a transparent interior. The host now places the stroke network beneath the panes. The gutters and name rows remain visible. Temporary controls inside the top PTY row remain protected foreground regions. The shared-row test verifies pointer identity of an untouched row and replacement of the changed row. Retiring a pane drops both zoom and base bindings before removing its session.
- `--payload changing --perf /usr/lib/linux-tools/6.8.0-155-generic/perf --profile target/183-a2.perf` on the candidate sampled the client at 997 Hz, cpu-clock:u. Top self costs were bm_present_frame 8.62%, Desktop::stage 8.04%, memmove 7.55%, emit_span_sequential 6.14% and resolve_shown_cell 3.73%. This profile covers 1,206 samples. The remaining widget pass and data movement warrant further study.
- HostEngineSession retains a composed buffer, merges host and engine damage with wide-cell expansion, and applies the incremental overlay through the world scheduler. A cold frame, resize or return from clean mode rebases it. The adapter test measured 24, 0, 1 and 1 sampled cells for cold, unchanged, one hidden edit and lease release with restored text. Explicit visual capture can still request an owned whole frame. The render and present defaults for ordinary clean views remain inline. No new timer or focus gate was added.
- On Linux, FluiTTY fmt, locked workspace tests (165), no-default host tests (4) and strict workspace Clippy passed. Backmux lint took 0.457 s. Both builds, screen-test, viewer-test, strict Clippy, FX 20, clean 8, seven live suites and ten layout/capture cases passed. Scarf row 24, nose row 23, white 12/12. Clean recording 0 Braille cells vs opt-in 323. The protected make test-fast target stopped after 34.606 s on tests/fx_test.c after 524 Rust passes and three ignored. Neither the missing target nor the absent layout_slots script was replaced with a passing stub.
- This pair excludes later Track C rework ba08ea66 and the independent raster/mesh track. Repeat on the supervisor's merged revision. No macOS run was performed by the host author.
- Final slim binary built and passed console_motion and mux_keys_help with this pin. Relinked the standard full binary and test executable afterward.
