# Backmux full-screen FluiTTY integration · BM-94

This branch has a real console path and a limited set of effect controls. It does **not** meet the full weather or RC acceptance criteria. The [contract](contract.md) and [UI matrix](surfaces.md) retain the broader requirements. The [RC references](README.md) govern engine behavior. The dated experiments remain evidence for earlier revisions only.

## Build and try

Use a checkout with libth initialized and Git read access to the private RchGrav/FluiTTY repository. Cargo.lock pins main commit `de9d8db554156f22886e9b9ca926f8bf4c61c87c` (PR 3). No sibling checkout or experimental linker flags are needed. Private dependency access is an outstanding distribution issue for public source builds. Run in this worktree with a fresh test home or nested console.

```sh
CARGO_NET_GIT_FETCH_WITH_CLI=true make -j16 backmux backmux-test
make fluitty-test screen-test
cargo test --locked -p backmux-app -p backmux
./backmux shell
```

Press **Ctrl-Space e**. Choose **f** flurries, **s** snow, **h** heavy snow, **b** blizzard, **r** rain, or **w** local weather after setting a location in Weather. Reopen the menu to change snowfall with Left and Right. Use **o** to end precipitation, **m** to add a snowman, **t** to thaw, **l** to run Living Type, or **x** to clear the scene. Esc or clicking outside closes the menu. Controls address the display across panes and zones. They start off for each new console. In an ordinary shell use a right-button drag on settled snow to gather and release a ball. Mouse-aware programs retain their buttons. Pane animation speed stays on Ctrl-Space p.

## Implemented path and boundaries

* `b9ee6214` removes the old graphics path. Weather monitoring, requests, report expiry, alerts and location remain in the weather service. The app depends on weather even without fx. Static registry artwork still uses the optional resvg feature through fx. Historical C tests and old menu assertions are preserved as inactive fixtures in `tests/fixtures/legacy-effects`. Current tests exercise the surviving behaviors and new controls. Retired preferences never restart the old engine.
* `4f232d24` introduced full-screen clean presentation. The process manager and terminal stack still supervise, parse, store and record programs. `src/console/mux_draw.c` composes cropped visible programs, dividers and labels. Before copy highlights, popups, bar, artwork or feedback, `mux_scene.c` borrows the clean plane and ownership mask. It passes observations and commands via `include/backmux/app_fluitty.h` included from app.h. C additions adapt existing console controls and buffers. The application and simulation remain Rust-owned.
* One UI thread owns a Sink through `bm_present_frame` to `bm_present_drop`. No cross-call host borrows. A world is allocated on demand. `crates/backmux-app/src/fluitty/scene.rs` compares the clean projection to its owned shadow, synchronizes TerminalSnapshotView, and submits changed glyph rows as WriteRun, at most once per row. Overlay and attribute changes do not release supports. The source is a **single synthetic display revision**. Ordered per-program commits, scroll lineage and historical payloads in the proposed contract remain outstanding. Output coalesced between samples can be missed. Dividers are protected chrome and currently provide no wind obstruction.
* The Rust wait loop uses the earlier of its existing events and the scene deadline. The host only schedules interpolation while parameters are changing and otherwise follows next_deadline_ns. The engine runs 16 ms steps, with two workers available and no focus check. Each render consumes measured elapsed time with suspended-client debt bounded to 250 ms. This is a maximum catch-up interval, never a sleep. Dropping the client drops the world. A clean session has no scene timer. No changes to broker lifetime or PTY bytes.
* `fluitty/mod.rs` maps changed spans, marks, widths, colors, modes and protected chrome including opaque spaces. The active engine borrows the same output session by swapping it in for present_composed and restoring it before WriteAccepted. No parallel ANSI writer. Successful synchronous writes commit the shadow. No physical PresentationAck is fabricated. Resize resets the endpoint, resynchronizes geometry and cancels stale text leases. A plan error invalidates the baseline and drops the scene. Output failures propagate. Inline attach retaining external scrollback still uses clean comp_flush. Standalone manager and chat remain outside this full-screen migration.
* Process capture remains upstream. GUI capture runs before decoration. Only explicit whole-display capture copies the completed scratch frame after successful presentation and applies compose_cells to that copy, retaining protected UI. The clean shadow and future slide sources stay separate. Capture costs a second composition. The enclosing terminal in a nested test sees all emitted bytes as ordinary child output.

## Weather requirements and scope

The additional host references are `~/brain/weathersim.md` §7, `Environmental-State-and-Backmux-Snow.md` parts I–III and `Backmux-Snow-Physics-and-Interactions.md` §§2–13. Their 48 system descriptors and 24 transition examples define interacting phenomena. The RC supersedes historical per-pane timing and rendering examples. No historical particle solver is linked.

| Requirement | Implementation or dependency | Evidence and gaps |
|---|---|---|
| Independent weather inputs | `crates/backmux/src/weather/{nws,local}.rs` and matching C sky carry snow presence, severity, signed wind, temperature in °C and report validity | Structured snow intensity takes precedence over mixed phrases. Blizzard overrides intensity. Unknown temperature is NaN. Probability never sets snowfall rate. Local unavailable or expired reports stop new emission. Live network test remains opt-in. |
| Reversible changes, not scene replacement | One weather_memory_plan with independent snow and rain rates. Signed quadratic wind, fall speed, rates and thermal input change in place via set_plan_param. A 1.6 s smoothstep starts from the currently applied values on retarget. | Host visualization choices are one particle per column per second at ordinary strength, density multipliers 0.5/1/1.75/3, independent 20–500% control and synthetic rightward wind for manual blizzard. Rain uses three times the width times the NWS relative rain level. Manual rain uses 0.55 and 3 °C, manual thaw 8 °C. Snow speed multipliers are 0.9/1/1.05/1.1. These are visual coefficients. Unknown temperature uses the engine plan baseline −1.5 °C. No precipitation probability or rain quantity is converted to snow. |
| Settling, restart and dormancy | End changes the target to zero. Clear discards the world and forces clean presentation. Real plan tests in `scene_tests.rs` check retained counts, no deadline after settling, support invalidation and clean capture. | Engine de9d8db chooses the top support per column at emission and releases entire dormant rows. No dynamic drift height, moving-surface identities or conservation proof. Pool limit 131,072. Rain impacts reclaim slots. Cold accumulation at capacity can still stop new emission. Dense snow can overlap on the same dots. |
| Animated text | living_type_plan acquires a temporary bounding lease. Source edits continue and native cells return. An edge splitting a wide pair cancels the plan. | sync_snapshot_with_font supplies Backmux Unifont coverage. The engine downsamples base glyphs for Braille. Combining mark outlines, smooth zoom and continuous retargeting remain unverified. |
| Transitions 18–22 | The same plan changes snow to rain and back through simultaneous emissions. Warm weather removes settled grains and snowmen. | Synthetic reversal, thaw, empty pool, closed ledger and eventual sleep tested. FluidAdvect provides one-dimensional runoff. Ground blizzards from existing stock, slush, glaze and refreeze remain outstanding. |
| Snow interaction | Secondary button down, drag and up route to handle_pointer_event. Only a hit holds the gesture. spawn_snowman adds a three-tier figure as imported stock. | A fixture verifies a decrease in parked snow and material held in entities. Scoop testing in this engine uses column proximity, so an empty point above snow can pick it up. No host hover, precise timestamped flick, cave-in, rolling surface or scarf parity claim. |
| Remaining catalog | Await FluiTTY operators and a richer environmental feed | Cloud fronts, lighting, fog, storms, lightning, basin-scale water, animals and other catalog scenes have no runtime claim here. Keep their state in the engine and validate simultaneous independent phenomena, reversals and conservation before approval. |

The compositor owner supplied the runtime revisions via Backmux messages. Message 5671f9 requested mixed precipitation, visible thaw, snowman interactions and glyph coverage. PR 3 added the corresponding engine operations. Messages 5671fa–fc and BM-94 comment 482 convey the broader environmental specifications and outstanding requirements. Backmux should feed timestamped pointer samples and ordered source mutations once the engine has matching semantics. All simulation remains in FluiTTY.
## Linux verification on the integrated build

[Raw benchmark runs](weather-runs.jsonl) include binary hashes, sizes, generated line counts, wall time, PIDs, write calls, user and system ticks. This is the full-feature test executable built with the same application archive as `make backmux`. The dirty version identifies the working tree at 4f232d24 plus this change, before its commit. Use the binary hash to distinguish the run before batching from the final version. See [method and profiling](performance.md) for machine, flags, the cursor fix and the historical -O2/-Oz experiment. Release flags were left alone.

The process manager still records the program. The benchmark disables optional whole-console recording. Its outer holder parses and records the display stream, so it has a separate cost. This is a real nested TUI. Results do not measure screen scanout, GPU rendering or interactive latency.

```sh
python3 scripts/bench_tui_output.py --pairs 2 /tmp/bm94/{before,after} ./backmux-test
python3 scripts/bench_tui_output.py --payload unicode /tmp/bm94/after ./backmux-test
python3 scripts/bench_tui_output.py --effect blizzard ./backmux-test
python3 scripts/bench_tui_output.py --idle ./backmux-test
python3 scripts/bench_tui_output.py --idle --effect snow ./backmux-test
python3 scripts/bench_tui_output.py --idle --effect snow --focus-out ./backmux-test
```

The first six runs reverse build order for the second pass. All percentages denote one core. Continuous runs emit 600 numbered lines in 10 seconds at 60 Hz with 180 ASCII characters each, or 60 repeats of a colored wide glyph and a combining cluster. Display size is 252×70, program size 252×68. Idle runs leave the producer blocked on input, exclude two seconds of startup, and supply no mouse movement. Focus-out injects ESC [ O before the measurement window.

| Case | Client % | Program broker % | Outer holder % | Client write calls |
|---|---:|---:|---:|---:|
| Original 11e5352d | 6.789, 6.789 | 1.198, 1.198 | 7.288, 7.288 | 602, 602 |
| Cursor change 62561241 alone | 4.793, 4.792 | 1.198, 1.198 | 7.289, 7.287 | 602, 603 |
| Integrated, effects off | 5.392, 5.392 | 1.198, 1.098 | 7.588, 7.588 | 602, 602 |
| Cursor only, Unicode | 5.391 | 1.398 | 8.187 | 602 |
| Integrated, Unicode | 6.089 | 1.398 | 8.885 | 602 |
| Integrated, blizzard and output, before batching | 94.161 | 0.978 | 5.280 | 216 |
| Integrated, idle off | 0.200 | 0 | 0 | 0 |
| Integrated, idle snow | 19.0 | 0 | 12.1 | 625 |
| Integrated, idle snow after focus-out | 18.7 | 0 | 12.2 | 625 |

### Investigation of the blizzard slowdown

The first integrated binary (SHA prefix b54d8b2) reduced client CPU relative to the original by 1.397 percentage points on the ASCII workload, while costing about 0.60 points above the cursor-only intermediate. The blizzard run was unacceptable. An independent perf recording at 997 Hz, cpu-clock:u, showed 94.133% client CPU and 215 writes. Of 9,015 samples with zero reported losses, 1,319 were in DamageSet::insert_interval, 967 in refresh_canvas_and_leases, and 4,153 in tuple ordering routines (swap_if_less, quicksort, partition, insertion sort and ipnsort combined). Self samples cannot prove every sort caller.

At de9d8db, feed_semantic_ops ends with refresh_canvas_and_leases. The original adapter called it once for **each changed row**, followed by the snapshot refresh and simulation step. The render backend records each damaged cell with a push, sort and fresh merged vector. The host now reuses a bounded list of at most one WriteRun per row, submitting it once per changed projection before snapshot sync. The scene still sees all affected rows in order. This does not throttle time, output or input. Engine-side damage handling and redundant canvas refreshes were reported in message 5671fe.

### After batching

The same machine ran the integrated build b907d1a (33,274,840 bytes) and the preserved pre-batch binary b54d8b2 (33,274,216 bytes). The isolated change is in scene.rs at changes.push and feed_semantic_ops. To reproduce the older path on this pin, use the same checkout with the earlier single-row call in the changed-row branch and omit the final batch submission. Do not ship the diagnostic variant.

| Case | Client % | Program broker % | Outer holder % | Client write calls |
|---|---:|---:|---:|---:|
| Batched blizzard | 36.101 | 1.097 | 14.859 | 631 |
| Before batching, repeated blizzard | 94.251 | 0.986 | 5.324 | 214 |
| Batched blizzard | 36.005 | 1.097 | 14.861 | 634 |
| Batched effects off | 5.391 | 1.198 | 7.488 | 602 |
| Batched idle snow after focus-out | 18.4 | 0 | 12.0 | 625 |
| Batched blizzard | 36.107 | 1.097 | 14.662 | 629 |

All continuous runs completed 600 lines. Batching reduced client CPU by about 62% relative during this specific blizzard workload. The outer terminal has more work because it receives considerably more output. Effects are still expensive. No claim of long-term stability at particle capacity, network throughput, or 60 visible frames per second follows from write calls. The 40×12 fixed-time test produced 96 and 481 particles in 3.2 seconds at 100% and 500%. This measures actual emissions, not distinguishable dots.

After the 36.005% result was printed, deletion of the benchmark's temporary state directory raced the outer holder creating a .pinot.gap file. The numbers include this run for transparency. The driver now opens Linux pidfds before stopping the children and waits on both holder exits before temporary directory cleanup. The final three runs completed cleanly. Driver-only waits delimit measurement intervals, never animation cadence.

### Checks and limitations

- The release build used make -j16 backmux backmux-test. An earlier overlapping build invocation failed while updating the same archive stamp. A single build in the normal target directory completed. GNU static linking still warns about glibc dlopen, getaddrinfo and account lookups.
- Locked offline Rust tests passed 318 backmux and 92 backmux-app tests. The live NWS check and two network catalog checks were ignored. The combined weather test drives mixed precipitation and reversal, rolls a ball from parked stock, spawns a snowman, triggers thaw, verifies ledger closure, and ends with no particles or deadline. A separate fixture verifies ordered one-wake-per-row batching and no wake on color changes.
- Rustfmt checked the changed Rust modules. App Clippy without dependencies and checks for api-core alone and web,monty,fx,player with defaults disabled passed. These are compile checks, not installed variants. No macOS, musl, cross-host or release qualification was performed.
- Test controls use an isolated shell, a 100×30 display, real send/wait and screenshot commands, a resize to 80×24, local weather lookup disabled, and a separately inspected source program. A nested test checks effects, typed text and menu interactions. It cannot judge the quality of motion, and it does not prove every RC capture or visual parity criterion.
- [Native nested console screenshot](weather-console.png) after five seconds of manual blizzard on a 100×30 console with the snowman added. The shell completed its command while the display was active. A visible corridor below text reflects first-support behavior. The bottom bar clips the base of the snowman and Braille color averaging obscures face and scarf details. These are quality defects. This capture is evidence of integration, not approval of the effect.
- Final Linux run passed all 511 cases in tests/test_backmux.sh with eight jobs, plus make fluitty-test and screen-test. An earlier run against a custom target directory linked a stale archive in the build-coexistence fixture (510/511). Building in the normal target directory fixed that failure without changing the assertion. No full scripts/ci.sh run.
