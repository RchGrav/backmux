# Pinned FluiTTY clean presentation • BM-94

[Current production-path implementation, weather controls, verification and gaps](integration.md) supersedes earlier availability and rollout notes below.


**Earlier decision** • Continue the isolated Linux integration using FluiTTY 14e071a or a verified compatible successor. The two short ASCII pairs put its CPU near the native test build. The first [unpublished prototype](live.md) was much more expensive. Neither result qualifies the whole engine. Keep native cursor repair 62561241 independent. No release dependency, effects change, install or production switch.

## Verified C11 receipt handling on Linux

FluiTTY `14e071a0eb2164680f4f18463b41c98c3c4627a3` fixed the C receipt issue below. GCC 13.3.0 linked the no-default release static archive (SHA-256 `5938758d85d6e0ae7c1290745121119814672e1f0d0b23c2a67edfd81093d769`). The [C11 test](../../experiments/fluitty/c11.c) now checks stale completions by default. The original `--stale-batch` invocation still works.

A late receipt must return status 12 and preserve the active batch ID, length and every remaining byte before and after a one-byte write. With no batch pending after completion or mid-write invalidation, the result must be ID zero, an empty null span and no retry flag. Both invocations passed. C callers remain responsible for filtering display acknowledgments by epoch before calling fluitty_output_presentation_ack.

Formatting, strict all-target Clippy, 56 workspace tests, three no-default host tests, all three captured dimensions, three bridge tests and 28 focused live Backmux checks passed. No performance rerun or production rollout for this ABI correction.

## Historical C11 boundary on Linux

Backmux 83e5f4a6 with FluiTTY `b14c975f65db9e9aa403c9f79b70d22d37b15c21` passed formatting, strict workspace Clippy, 55 workspace tests, two no-default adapter tests, all three capture sizes, the three bridge tests and 28 focused live TUI tests. This pin adds a C header and static library. The experimental mux continues to use the Rust HostOutputSession. The C adapter decodes the full input array even for sparse damage.

[Independent C11 test](../../experiments/fluitty/c11.c) links the no-default release archive against Backmux screen objects with GCC 13.3.0. Archive SHA-256 `070ea6809cfb2f0199777ff8e0729da8a1dac5aaf5b934030c38102e2411bd76`. The following historical comparison uses Backmux b014e58a and FluiTTY b14c975. Use the current reproduction below for the corrected ABI.

```bash
bash experiments/fluitty/c11.sh "$engine"
bash experiments/fluitty/c11.sh "$engine" --stale-batch
```

The first passed. It projects a native 3×16 image including CJK, a combining mark, indexed foreground and true-color background. It checks the exact suffix after one accepted byte, decodes the presenter output through Backmux before and after epoch reset and checks scroll wrap length, cell capacity, excess marks and invalid link status. No allocation failure was forced.

**Historical failure on b14c975, fixed in 14e071a.** After batch 1 completes and epoch 2 starts, batch 2 has 214 bytes pending. A delayed write receipt for batch 1 leaves the bytes intact but returns success with the current suffix labeled batch 1. The diagnostic expects a correctly identified suffix or explicit rejection. The C caller must discard obsolete completions before calling the adapter. It must also filter old display acknowledgments because the C acknowledgment call has no epoch parameter. Reported to square_earth in message 5671f2. This finding applies to the C entry point. The Rust integration passes explicit epoch and batch IDs.

## Reconnect verification on Linux

FluiTTY `b9420255da7c25307a094bd72d87aa2747808b36` resolves the stale acknowledgment reported below. Replaying the same endpoint 7 probe gave acknowledged revision 42 before reset, None immediately after reset and 1 after writing and acknowledging revision 1 in epoch 2. The experimental bridge now reuses HostOutputSession on host shadow invalidation or shape change. It advances the epoch, resets its local revision and rebuilds cell and cluster bindings. Successful writes report the current epoch. A failed frame still destroys the sink. There is no synthetic display acknowledgment in the live path.

A new bridge test checks a same-size reset, then 2×6 to 3×4 with an equal cell count and a supplied shadow. Each epoch starts with full damage and accepts revision 1. The same session rejects late acknowledgments from the previous epoch. The test uses a synchronous accepting writer. This does not exercise network reconnect timing.

On this revision formatting, strict all-targets Clippy, 53 workspace tests, the no-default adapter test, three native capture sizes, three grid and session tests, and 28 focused Backmux checks passed. CPU measurements below remain specific to their earlier pins.

## Phase 2 verification on Linux

Retested host d1e328eb against unmodified FluiTTY `c3b57ad9cf9c49c81804ffddbafd90416eefd436`. Use Backmux d1e328eb for this historical pairing. No changes to scene-api or host-adapter since 6e0b9f4. Formatter, strict all-targets workspace Clippy including scene-lab, 52 workspace tests, the no-default host adapter test, three capture sizes, two grid tests and 28 focused Backmux tests passed. This supersedes the earlier lint failures. The rebuilt libdemo.so SHA-256 is `af993f59ab3662ce7f1983ea82fe51fc7cf96ffe6fc8b7ea111f618192a5302b`.

Same 252×70 ASCII workload and native test control as below. Raw case phase2 in [runs.jsonl](runs.jsonl). These two pairs do not establish a speed advantage.

| Test client in run order | Client % | Program broker % | Outer holder % | Client write bytes |
|---|---:|---:|---:|---:|
| Existing Backmux | 5.189 | 1.297 | 7.585 | 332980 |
| FluiTTY | 5.291 | 1.298 | 7.886 | 334357 |
| FluiTTY | 5.291 | 1.198 | 7.887 | 334357 |
| Existing Backmux | 5.391 | 1.198 | 7.687 | 332980 |

**Historical reconnect failure, fixed in b942025.** A separate probe used CleanFramePresenter endpoint 7, wrote and acknowledged revision 42 in epoch 1, called invalidate_endpoint(2), then wrote and acknowledged revision 1 in epoch 2. shown_revision returned 1 while last_acked_revision still returned 42. That version of the Backmux test bridge discarded the session on invalidation.

## Original pinned comparison

Private RchGrav/FluiTTY branch feat/fluitty-1.0-architecture, **6e0b9f459e4f074d0e971b03179cae7675de57ec**, unmodified locked workspace. Host 58023ffc changed the experimental full-grid path to `HostOutputSession` without default features. db380184 retains CellRecord and ClusterTable, compares the current frame against the last accepted C shadow, projects only changed cells, emits half-open row runs and reuses unchanged cells. Invalidate on reset, resize or sink failure. Rebuild the projection when the cluster table exceeds one screen of entries to bound churn. All presentation uses the published Rust adapter. The clean build has only scene-api and present as FluiTTY dependencies. No effects world or engine pacing. Backmux still owns the reactor.

This path still scans the complete composed host frame and copies it after successful output. Native panes still prepare whole grids. The integration is **not** sparse end to end. The [initial experiment's limitations](live.md) around synchronous output, single client lifetime, flattened layers and missing link resolution remain. Do not derive material support, semantic roles or pick identities from these frames.

The published source includes HistoricalSpanPayload, ordered PushLine, Scroll and WriteRun, OpDrainResult::GapNeedResync, extended wrap validation and protected payloads. These are engine-side facilities. Backmux has yet to provide a loss-aware event journal, input mapping and versioned layer publications at that boundary. The owner reported the scene-api and host-adapter contracts frozen. Keep this SHA as the reference until retesting the next revision.

## Reproduction

Use a private checkout in `engine`, isolated Backmux worktrees, `capture` from [acceptance](acceptance.md) and the same native test build for both pairs. For historical benchmarks use FluiTTY 6e0b9f4 with host 58023ffc for full projection and db380184 for spans. The current bridge uses the newer reset API. Build release dependencies separately from debug projection tests. The Rust bridge uses -O panic abort. FluiTTY uses release level 3 thin LTO. No Mac measurements.

```bash
(
  cd "$engine"
  test "$(git rev-parse HEAD)" = 14e071a0eb2164680f4f18463b41c98c3c4627a3 || exit 1
  cargo build --locked --release --no-default-features -p fluitty-host-adapter -p fluitty-scene-api
  cargo tree --locked --no-default-features -p fluitty-host-adapter
  cargo test --locked --workspace
  cargo test --locked --no-default-features -p fluitty-host-adapter
  cargo build --locked --workspace
)
make -j16 backmux backmux-test
bash experiments/fluitty/c11.sh "$engine"
bash experiments/fluitty/check.sh "$engine/target/debug" "$capture"
out=$(mktemp -d)/live
make -f Makefile -f experiments/fluitty/live.mk live-check ENGINE="$engine/target/release" OUT="$out"
BACKMUX_TEST_BIN="$out/mux-demo" BACKMUX_TEST_ONLY='test_(cursor_control|send_keys_follow_cursor|compositor_|slide_shows|motion_alt_resize|zoomed_terminal_resize|modal_shortcuts|windows_panel_|scrollback_of_a_pane|live_rows_in_scrollback|terminal_owned_prompt_scrollback|scroll_focus|help_pages_fit|recording_overwritten_wide|screenshot_last_alt|screenshot_image_draws_cjk|idle_recording_markers|fields_edit|attach_repaints|layout_keeps|zone_swap_keeps)' bash tests/test_backmux.sh
python3 scripts/bench_tui_output.py --pairs 2 ./backmux-test "$out/mux-demo"
```

All 30 workspace tests passed and one no-default adapter test passed. Offline checks passed on the three Window Panel sizes, including ANSI reconstruction and damage restoration. Added and passed two tests for incremental versus cold projection, erasure, shape reset, wide pairs, style changes and cluster handle churn. All 28 focused Backmux tests passed on the incremental executable. The full workspace strict Clippy check on Linux 1.99 flagged needless_range_loop at physics.rs:324. On 3b5f2aa4cfb856b91b347b26a2f9ea479b6d2fd4 that issue cleared and scene-lab tui.rs:251,253 failed approx_constant. Clippy passed for the six library crates with scene-lab excluded on 3b5f2aa. Both findings were sent to square_earth. Their subsequent local fix has not been verified here.

## Raw comparisons

Same [continuous workload and accounting](performance.md), full native test build a981ff40, 252×70 terminal, 252×68 pane, 600 numbered lines at 60/s, ten seconds per run, runtime FX off, no compositor recording, ordinary broker recording active. [JSONL](runs.jsonl) cases pin1 and pin2 in AB BA order, pinunicode in native/full/spans order and pinprofile measured separately. Keep each native control with its pair. Dynamic libdemo.so SHA-256 for pin1 `4b004389ec9bc8ca26415bf47670b5e2285a66f5c86f9f2f8e8ef5df0fe63565` and pin2 `baa0ba28fafde38c14c1f5db7efcd58feb56c2edc9d1aca51bdd0138fd73ee61`.

| Case | Native client % | FluiTTY client % | Native broker % | FluiTTY broker % |
|---|---|---|---|---|
| pin1 full | 5.390, 5.390 | 6.588, 7.087 | 1.298, 1.198 | 1.198, 1.298 |
| pin2 changed runs | 5.689, 5.091 | 5.490, 5.191 | 1.497, 1.198 | 1.397, 1.198 |
| Unicode one pass | 5.690 | 8.284 full, 5.789 spans | 1.397 | 1.397 both |

ASCII client writes 332980 native versus 334357 bytes for both integrations. Unicode 505309 native versus 363620 for both integrations. Different encoders need not emit identical bytes. In an additional isolated unpaced 600-line Unicode replay with a final marker and blocking input, Backmux screenshots matched for all 66 visible numbered lines, including 3960 wide glyphs and 3960 combining accents. This checks final text, not every intermediate frame or style.

Incremental client cpu-clock:u 997 Hz, 486 samples, zero lost. vterm_screen_get_cell 122, comp_blit 71, demo_frame 43, backmux_screen_cell_of 33, comp_begin 27. The bridge total includes inlined work. No evidence of a speed advantage over native given 100 Hz process counters and short runs. Next instrument source damage at commit, count touched cells through final output, compare a single moving dot at multiple sizes, reconnect and force one-byte writes before moving beyond the isolated executable.
