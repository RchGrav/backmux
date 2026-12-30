# Display scheduling and motion

The presenter and its effects engine share a FluiTTY scheduler. The default
pool width is the available CPU count clamped to 2–32, with a fallback of
two. `BACKMUX_FLUITTY_WORKERS=1..32` overrides the width. One runs inline.
`PerformancePolicy::Auto` lets small jobs stay inline even with more workers.
Only `BACKMUX_UNCAPPED=1` switches the scheduler to `Uncapped` and bypasses
the main console's output and motion delays. The host presenter's separate
pacer stays uncapped because the console already schedules presentation.

Pending output and active console motion now use a 4 ms interval (previously
16 ms), matching playback. The broker coalesces pending chat redraws at 4 ms
(previously 12 ms). Raw PTY delivery, recording and simulation time do not
use these intervals. With no pending work the motion deadline remains -1,
including in uncapped mode. Other deadlines and the fallback for missing
filesystem watches still apply.

At 100% speed, a full-height viewport glide takes 75 ms, pane edges take
twice as long and floating windows use 90 ms. Higher speed shortens all of
these durations. On a synthetic clock, [the timing test](../../tests/test_motion_timing.sh)
counts 12 distinct intermediate rows for a 30-row cubic glide at 4 ms,
up from 3 at 16 ms. This measures sampling opportunities. Actual frame
delivery depends on rendering work and the terminal.

## Scrollback on the compositor

The [first wheel](../../tests/scroll_prewarm_test.h) and [cancellation](../../tests/scroll_cancel_io_test.h)
limits are **≤500 µs normally and ≤1000 µs with C sanitizers**, down from <5 ms.
After the archive signals readiness, the wheel timer includes dispatch, first
blit, row verification and counters. Linux review measured 51–69 µs with
two live rows (73–139 µs sanitized). Blitting alone took 29.9–35.9 µs.
With a read in flight, the teardown timer includes any explicit cancellation
and ends when free or leave returns. Linux worker free took 22–47 µs.
Waiting for readiness, stream shutdown and draining workers are separate.
On macOS the same first gesture took 5 µs without a ring and 26 µs with two live rows (34 and 37 µs sanitized). Each read 129 B of one of 16 chunks during prefetch, with zero additional archive reads during the gesture.
See [the archive contract](../pinotcord-spec.md) for the cold path.

## Native presentation at 200 × 60

The [widget benchmark](../../crates/backmux-app/src/fluitty/widget_tests.rs)
measures `bm_present_frame` from graph preparation through composition, ANSI
generation and synchronous acceptance. Each run checks the resulting cells.
These are medians of three dev-fast runs on a 28-core Mac with the default
scheduler, 16 warmup frames and 128 measured frames per case. The baseline
is 9829e19f. The updated build uses the hardware-scaled scheduler and retained
image sessions. Times exclude C raster preparation, archive decoding and
terminal I/O. Allocation counts cover the submitting thread.

| Input | p50 µs before → after | p95 µs before → after | Allocation calls/frame | Allocated B/frame |
| --- | ---: | ---: | ---: | ---: |
| Dense slide | 1544.1 → 1330.3 | 1672.0 → 1778.2 | 143 → 263 | 1,995,487 → 583,975 |
| 40 × 12 float drag | 180.0 → 167.9 | 188.1 → 185.0 | 36 → 36 | 6,465 → 6,465 |
| Playback changing 80 cells | 1368.2 → 57.0 | 1521.3 → 62.5 | 142 → 14 | 1,995,391 → 12,006 |

Allocations at least as large as a full Backmux cell plane fell from four
to zero per slide and playback frame. Float drag stayed at zero. Dense
slides still compare all cells and publish all 60 rows. FluiTTY copies
individual rows on write, increasing small allocation counts. Dense slide
p95 increased in this sample. This benchmark does not establish a display
refresh rate.

Run with `cargo test --locked --profile dev-fast -p backmux-app --lib measure_widget_frames -- --ignored --nocapture --test-threads=1`.

## Historical output investigation • Backmux #94

Two independent costs reproduced. On the release source C optimization for size cost about 2.8 percentage points of a core relative to O2. On dev the focused cursor lookup alone forced another conversion of 17,136 cells per ordinary live frame. Removing that copy reduced median client CPU by **29.1% relative** on the paired workload. These comparisons have different baselines. Do not add their deltas or extrapolate to idle, effects, all machines or an interactive workload.

## Measured setup

AMD Ryzen 9 5950X, WSL2 x86_64 Linux 6.18.58.1-microsoft-standard-WSL2, GCC 13.3.0-6ubuntu2~24.04, rustc 1.99.1 (58cf8f9c3), cargo 1.99.1. Native Linux full GNU build, Make default C -O2, vendored vterm inherits optimization, Rust release z, fat LTO, one codegen unit, panic abort. No frequency pinning or load isolation. See [raw JSONL](runs.jsonl) for each binary SHA-256, version, size, process IDs, ticks, write counters, actual wall time and generator lateness. Cases base and after are sampled separately from the paired trials.

Build `make -j16 backmux backmux-test` in separate identical checkouts with matching submodules. A = 11e5352d (a5bb43), B = same checkout with exactly the cursor changes later committed as 62561241 (d276db, dirty version). Use the benchmark from this branch for both. Binary names below refer to preserved copies.

```sh
python3 scripts/bench_tui_output.py --pairs 4 /tmp/bm94/{before,after}
python3 scripts/bench_tui_output.py --seconds 60 /tmp/bm94/{before,after}
python3 scripts/bench_tui_output.py --payload unicode --pairs 2 /tmp/bm94/{before,after}
perf=/usr/lib/linux-tools/6.8.0-155-generic/perf
python3 scripts/bench_tui_output.py --perf "$perf" --profile /tmp/bm94/base.perf /tmp/bm94/before
"$perf" report --stdio --no-children --show-nr-samples -i /tmp/bm94/base.perf
```

An isolated outer Backmux holder emulates xterm-256color at 252×70. Inside, the shell client has one 252×68 program. Each absolute monotonic deadline prints the decimal index starting at 0, space, `abcdef0123` repeated 18 times and newline, flushed, at 60 lines/s. Unicode substitutes 60 repetitions of indexed foreground 45, 中 and e + U+0301, then resets. This is automatic scrolling from output, without user scrollback. Both PTYs, delivery, mirror parse, layout, full snapshot, paint, diff, terminal writes and outer parsing run. FX verified off, `--no-record-compositor`. Ordinary process recording remains active in both holders. The Python driver sends Enter after readiness and waits for the final marker on the outer screen. CPU = 100 × change in user + system ticks divided by 100 Hz and measured wall seconds. Resolution about 0.1 percentage point per ten seconds. Marker and wake costs included, startup excluded. Generator counts establish input quantity. They cannot prove delivery of every intermediate frame.

| Case, in time order | Client % | Program broker % | Outer holder % |
|---|---|---|---|
| A B | 6.590 4.893 | .998 .999 | 7.189 7.289 |
| B A | 4.793 6.689 | .999 .998 | 7.190 7.188 |
| A B | 6.790 4.593 | .998 .899 | 7.089 7.189 |
| B A | 4.693 6.689 | .998 .998 | 10.185 7.288 |
| A B 3600 lines 60s | 6.615 4.982 | 1.083 1.200 | 7.315 7.431 |
| A B Unicode | 7.188 5.192 | 1.298 1.298 | 8.087 8.087 |
| B A Unicode | 5.292 7.189 | 1.198 1.198 | 7.988 8.087 |

The extra terminal is materially expensive. Producer CPU was .599% across paired ASCII runs. Counters exclude the driver. Client typically wrote 332980 bytes in 602 write calls. Linux process I/O counts include non-display descriptors. No monitor, GPU, SSH, input latency, whole-system energy or user-visible FPS was measured. No evidence here of a 50% client or a dominant recorder. The broker measurement combines parsing, supervision, transport and recording.

## Attribution

Separate Linux perf cpu-clock:u 997 Hz samples, no lost samples reported. Kernel and blocked time excluded. Compare self counts, with sampling noise and different totals, across equivalent workloads. The probe columns disable both recording and effects entirely.

| Symbol | A | B | Probe reference | Probe candidate |
|---|---:|---:|---:|---:|
| All |597|427|441|276|
| vterm_screen_get_cell |274|136|242|113|
| backmux_screen_cell_of |75|35|48|32|
| comp_blit |49|82|60|63|
| comp_flush |25|22|21|22|
| comp_begin |19|17|7|9|
| pen_eq |12|8|6|9|

The first two account for 58.5% of A samples. Inspection found `mux_draw.c` requesting a full snapshot just for cursor metadata after painting. Both calls paid for cell fetch, marks, width and style/color conversion, allocation and release. The new C screen accessor shares the header logic with live capture and respects the frozen DEC 2026 snapshot. It removes one allocation and scan in this path. The unmodified pane still needs its snapshot. There is no evidence isolating color math from width handling. Blit, full frame initialization and diff remain measurable. Allocation samples were sparse, and these profiles cannot rule out write stalls, contention or parser costs under load. Next measure changed spans and allocator counts, blocked writer time and enqueue-to-present distributions before changing any other path.

```sh
mkdir -p /tmp/bm94
cc -std=c11 -Wall -Wextra -Werror -O2 -Iinclude -Ithird_party/libvterm/include -Icrates/libth/include -Icrates/backmux/include tests/render_output_probe.c obj/screen/{screen,snapshot_text,screen_hooks,marks,links,snapshot_format}.o -DBACKMUX_TESTING src/console/compose.c obj/vterm/*.o -lpthread -o /tmp/bm94/probe
for v in reference candidate; do
  "$perf" record -q -F 997 -e cpu-clock:u -o /tmp/bm94/$v.data -- /tmp/bm94/probe $v >/tmp/bm94/$v.ansi
done
cmp /tmp/bm94/{reference,candidate}.ansi
```

The C probe feeds the real screen, blit and flush functions unpaced with CRLF and five extra edits including wide/marked text, DEC sync, hidden cursor and alternate screen. Both paths in one binary emitted identical 339131 bytes, SHA-256 `2c95311253b3dd8fa31de44a2fb2bbc7d41a3398c8b2ecbb6714674a6bab4bb8`. This isolates rendering without either holder, normal UI chrome, reactor, logger or PTY scheduling.

## Optimization and history controls

From 071a7b888253b2b66316545c9c7b7d11de1b50e6 (v0.7.2), same machine and Rust archives, isolated objects and generated directories. Run this branch's script by absolute path.

```sh
d=$(mktemp -d)
for flag in O2 Oz; do
  make -j16 OBJ=$d/$flag GEN=$d/gen$flag BUILD_SHIM=0 CFLAGS="-std=c11 -Wall -Wextra -Wpedantic -Werror -$flag -ffunction-sections -fdata-sections" $d/$flag/bin/backmux
  strip -o "$d/$flag.stripped" "$d/$flag/bin/backmux"
done
python3 "$bench" --pairs 2 "$d/O2/bin/backmux" "$d/Oz/bin/backmux"
```

| C flag | Client % | Broker % | Binary bytes | Stripped bytes |
|---|---|---|---:|---:|
| O2 d0f039 |6.589 6.589|.899 1.098|32887128|24277608|
| Oz 24f74b |9.184 9.681|1.098 1.098|32517584|23897256|

Oz saved 380352 stripped bytes. Recommend evaluating O2 for full builds against shipping sizes and multiple targets, including an isolated vterm comparison. This changes all C optimization together. No flags changed in this branch. The release build appends -Oz in the Makefile. Binary identity and CPU cannot by themselves attribute the historical difference to that flag.

Historical check, same workload, reverse pass after competing test builds. Earlier binaries are local artifacts with version strings and unknown complete build recipes. Release binaries are the downloaded GNU and musl v0.7.2 artifacts. No controlled libc comparison.

| Build | Busy pass client / broker % | Reverse pass client / broker % |
|---|---|---|
| f257ecf0 |8.269 / 1.395|6.779 / .997|
| 4ab3343b |8.185 / 1.397|6.489 / .998|
| GNU a1c132 |9.283 / .998|9.183 / .998|
| musl e57eeb |9.182 / 1.098|9.083 / .998|

The original report is consistent with these ranges. This experiment does not establish which branch introduced an FX slowdown. 071a7b88 itself is a single-parent resolver fix following cae4ed52. Its history includes merges 8461d174, 8aac779d and 04dd078d. An ancestry link alone does not measure execution.
