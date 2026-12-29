# Validation and integration gates

[Current production-path implementation, weather controls, verification and gaps](integration.md) supersedes earlier availability and rollout notes below.


The initial workspace snapshots below document the development sequence.

## Actual status on 2026-12-28

**Implemented in this worktree** • Cursor metadata fix and regression coverage 62561241. Reusable Linux measurements and recorder-free oracle 84a8defd. These are independently reviewable. C changes maintain existing screen internals and exercise the actual C rendering path. The [measurements](performance.md) are host baselines only.

**Foundational** • Coordinated with square_earth@mac via Backmux, read the Mac FLUITTY-HANDOFF.md and checked the separate FluiTTY workspace, official spec and risk report. The collaborator confirmed adopting half-open damage, rich glyphs and color provenance, source/scroll/layout identity, separate acceptance and presentation feedback, protected layers and capture kinds, and abort-safe status handling. Sent profiling and merge details in messages 5671cc, 5671d2 and 5671d3. BM-94 owns host costs and contract, BM-95 owns engine architecture. Browser boundaries confirmed on BM-100.

Remote `feat/fluitty-1.0-architecture` still pointed at `7dd29578c77da67f04c9b9ac0643ea2073c3951a` at inspection. That commit alone cannot reproduce the experiment. The Mac had an **uncommitted** fluitty-scene-api 0.1.0. Built its original sources in an isolated copy, limiting the temporary workspace member list to that crate because other declared members were missing. No modifications to the Mac, no vendored private code, no production dependency. Initial source SHA-256 values follow. Use the second snapshot below for the final adapter.

```text
45d835754d7fed6ffa1794a553ebbef5283e76f4eb7ebdd9ef29ca37e0754bcd  host.rs
a3f318696780f01775f8fac07d6d512747b4d177b3d8485dcd2fb7e86c4af5f2  lib.rs
14694ee255f838b2acbd2edf0792f7d6f5882ef1a84d1b3cc5cf88194fb288de  plan.rs
3e40646a34dc96d6a4e22afb50e91fb79a1a6b638b4cfdea9e9022bd56476fe9  types.rs
```

[Offline adapter](../../experiments/fluitty/projection.rs) consumes BackmuxCell and creates real CellRecord, ClusterTable and TerminalSnapshotView values. [Fixture bridge](../../experiments/fluitty/fixture.c) delegates to the existing C snapshot parser. Tested cell widths, wide partners, attributes, RGB and base characters through view.cell and recovered Window Panel text in 80×24, 120×36 and 252×70 captures (1920 + 4320 + 17640 cells). Synthetic test covers 30 marks, invalid scalar, overflow, link ID, selection, wrap, all attribute bits, default versus indexed zero versus true black, and damage bounds. The outer terminal snapshot is flattened. Its synthetic revision and empty pane/role maps exercise a single read-only source. HSNAP3 does not serialize link IDs or semantic history. This test cannot establish compositor ordering, live updates, retained damage, effects or rendering speed.

**Second Mac snapshot** • During the investigation square_earth added fluitty-core, OpDrainResult, wrap_mask_extra and frame types. Built both available crates in a new temporary workspace copy with only those two members. The updated adapter checks ComposedCellFrame validation and cell lookup against TerminalSnapshotView at each position, plus the 63/64 wrap boundary on a 65-row move. Source digests follow.

```text
f3a9d0764d3435b1c3530459cd5aa60f1a7a3aa01565441f96a98224793322b3  cluster.rs
10bd069c03da0f14c3e354772023f235d0b722b85b43e64868002c74073c9d21  frame.rs
4036a55738242fa43a2c49b79f109b9dae6b305650a0f4271e53375b41c3b215  host.rs
edd8939e2719c7df81128abc62bc8400557edf9589b1410640653e8f8586d991  lib.rs
14694ee255f838b2acbd2edf0792f7d6f5882ef1a84d1b3cc5cf88194fb288de  plan.rs
ed601d47c5a10dd0128fb5a1df3668a00dd1812a94a0a29c2981feee4eb999a1  types.rs
4d8e8d353acc83b480d21dc832753e646205bdf0d810ef878f2e2848490e0687  sha256sum crates/fluitty-core/src/*.rs | sha256sum
```

Ran cargo test --offline --locked --workspace in that copy. Seven core and five scene checks passed. Also compared two default EngineWorld instances with set_worker_threads(1) and (4), spawn_deterministic_particles(4096, MaterialId(1), None) then 60 calls to step_ns(16_000_000). The state_hash sequences matched at each step and differed from initial state at the end (final 9361882096180838560). This limited repeatability check cannot qualify C12. Code inspection found step_one_tick's parallel branch traverses chunks of all pages to check dormancy and starts scoped threads within the tick. Reported the P03 risk for measurement. No speed claim for the core.

**Live experimental integration** • [Subsequent renderer and presenter snapshot, live tests and blockers](live.md). The final adapter uses these additional crates and builds a separate live executable. Complete semantic reconstruction, production integration and RC qualification remain open.

## Reproduce checks

Linux, from host worktree. Build the matching external scene-api separately with `cargo build --locked --workspace` from its complete workspace or a private temporary copy restricted as above. Set `engine` to that project's absolute path. The initial isolated crate had zero upstream tests. The final host experiment supplies three checks against the four-crate snapshot.

```bash
make -j16 backmux backmux-test screen-test
make lint
cargo test --locked -p backmux-app -p backmux
make -j8 target/release/examples/th6_text target/release/examples/stream_probe viewer-demo
export BACKMUX_TEST_BIN=./backmux-test
BACKMUX_TEST_ONLY='test_(cursor_control|send_keys_follow_cursor|compositor_|slide_shows|motion_alt_resize|zoomed_terminal_resize|modal_shortcuts|windows_panel_|scrollback_of_a_pane|live_rows_in_scrollback|terminal_owned_prompt_scrollback|scroll_focus|help_pages_fit|recording_overwritten_wide|screenshot_last_alt|screenshot_image_draws_cjk|idle_recording_markers|fields_edit|attach_repaints|layout_keeps|zone_swap_keeps)' bash tests/test_backmux.sh
for suite in console_capture last_alt screen_control console_weather; do
    bash "tests/test_$suite.sh"
done
rustfmt --edition 2021 --config skip_children=true --check experiments/fluitty/projection.rs
```

Passed lint, screen-test, 390 + 80 Rust tests (3 ignored), 28 selected TUI tests and the four additional suites. First focused run had four failures from unbuilt helpers, rerun after building dependencies passed. Static GNU link warnings about runtime glibc dependencies for lookup and dynamic loading remain. No full scripts/ci.sh, native Mac, Windows, network, sanitizers or package qualification. Linux runs of a prebuilt musl binary are workload checks only.

Use trusted native fixtures. Run the following as a subshell per size with `cols` and `rows` set and a fresh absolute `capture` path. The timed cat bounds fixture lifetime. Retain only synthetic captures for comparison.

```bash
(
set -eu
b=$PWD/backmux-test
testroot=$(mktemp -d)
export HOME="$testroot" SHELL=/bin/sh
export XDG_CONFIG_HOME=$HOME/config XDG_RUNTIME_DIR=$HOME/run XDG_STATE_HOME=$HOME/state BACKMUX_TEST_SYSTEM_STATE_DIR=$HOME/sys
unset BACKMUX_ID BACKMUX_NAME BACKMUX_PARENT BACKMUX_STORE
mkdir -p "$HOME/run" "$HOME/sys"
"$b" config set fx off
"$b" config set slide off
id=$("$b" detach --name ui --size "$cols" "$rows" -- "$b" shell --name demo timeout 15 cat)
"$b" wait ui --match '≡' --timeout 6000
"$b" send ui --text 'echo 漢字' -k Enter
"$b" wait ui --match '漢字' --timeout 3000
"$b" send ui -k C-Space w
"$b" wait ui --match 'Window Panel' --timeout 3000
"$b" screenshot ui --ruler |grep 'Window Panel'|head -1
"$b" send ui -k C-Space x
"$b" wait ui --exit --timeout 4000
ls -lh "$HOME"/state/backmux/"$id".* |head
"$b" screenshot ui --last-alt --ruler|grep 'Window Panel' |head -1
cp "$HOME/state/backmux/$id.altscreen" "$capture"
)
bash experiments/fluitty/check.sh "$engine/target/debug" "$capture"
```

Both native and last-alt screenshots showed the panel. Prefix x left the isolated UI. The three fixtures test different dimensions independently. Live resize was also exercised in the separate presenter build. Do not extrapolate from these fixtures to a working FluiTTY presenter.

## Incoming implementation checklist

All rows below remain open as end-to-end checks. Use [screen fixtures](surfaces.md) for host coverage and [operations](contract.md) for ownership. Update a copy of the RC evidence ledger per claim with hashes, plan, build, command, platform, raw trace, tolerance and difference. Keep the input archive unchanged.

| Requirement, stage | Modules and operations | Test or rejection criterion |
|---|---|---|
| B0 H01–03 before production activation | Host mux_fx, mux_fx_weather, mux_weather, broker, Rust weather/local and mux poll. Extract independent real report service, preserve monitoring preference, async lookup, forecast, stale state, alert acknowledgment and offline fixtures. Remove old execution, previews, attach routes, animated watermarks, menu triggers and build dependencies across variants. | Inventory symbols and runtime wakes for old settings, events and capture. No legacy objects, timers or paint work. FEAT_FX=0 stubs alone fail. Compare clean input, playback, cursor, selection, resize, remote and attach behavior. Keep historical assertions mapped with reviewers. This change does not remove existing effects. |
| R01–02 B1 | FluiTTY workspace and public plan library, Backmux Rust adapter. Pin reviewable SHA and lockfile. Compile standalone and linked. Inspect dependencies, plan dumps and asset registrations. | C01/02/16/19. Exercise public extension and prior-version edges, reject noncausal cycles and missing operators. No hidden effect path. |
| R03 B1 | screen_hooks, mux_scroll_live, layout, Rust source bridge. Publish roots, immutable commits, ordered movement and support loss. | C15/17, P12. Race two readers with 70+ row wrap, sync updates, alt buffer, resize, gaps and pane reuse. Compare clean roots after each publication. No source mutation or shared slow-reader stall. |
| R09 B1 H04–05 | mux reactor, compose writer replacement and engine presenter. One terminal world. First render clean UI fixtures through actual backend, then live lens plus one moving sprite. | C09/10/21, P02/06. Compare full and incremental cell, mode and decoded output after randomized moves and every partial boundary. One-byte writes, nine superseded targets, profile change, reset, no focus stalls, no scan of unaffected frame. |
| R05–06 B2 H06 | watermark and font providers, protected leases, selection and input. Living Type A and live surfaces E. | C07/08/13/20, P07. Edit, delete, reflow and resize during every zoom phase. Pick through camera, occlusion and singular transforms. Test blacklist mid-flight. Require current exact native handoff and clean capture. |
| R04/07 B3 H07–08 | Engine dynamics, materials, clocks and workers. Host publishes timed input and weather reports. B, C and F. | C03–06/12/18, P01/03–05/10. Compare serial to delayed parallel replay. Account for heat, mass, drainage, blocked basin, erosion, support loss, roll, scarf, collapse, flick and grab. Vary report rate without changing time. No recurring sleeper work. |
| R08 B4 H10 | Settings, metrics and scheduler. Auto, Manual and Uncapped. | C11/22, P11. Virtual ready view at 60 Hz gets 15 opportunities in [0,250 ms). Test 45 FPS override on level 75, all workers, CPU budgets, requested versus delivered rate, quality changes and slow viewers independently. |
| R10 B4 H09/11/12 | Recorder and remote, external effect D and G, combined displays, lifecycle and fault injection. | C14/23/24, P08/09 plus all earlier gates. Same timed PTY with FX on/off, compare canonical recording and both Pinot directions byte and event counts. Require zero additional traffic. Count display separately. Soak one hour with cancellation, queue closure, exhausted resources, asset churn and teardown. |

On receipt of the implementation first run the existing projection checks unmodified against the pinned crate and resolve drift with square_earth. Then connect clean **semantic** layers before final diff in a test build, replay the same scripted terminal events into both routes, compare cells, roles, modes, damage, hit regions and clean recordings per revision. Keep a single stdout owner. Switch production only after the applicable gates. Roll back to a verified clean baseline or a verified engine version. Do not silently keep multiple effect paths.

Record p50/p95/p99 latency for input, preparation, queue and delivery, missed deadlines, simulation debt, requested and observed rates, CPU by process and worker, stage samples, allocations and high-water memory, active and sleeping counts, visited cells and output bytes, queue length, stall age, recovery, quality and worker count. Use identical content and fidelity, report variability and unknown presentation times. A fast empty loop cannot qualify an effect.

### Open decisions for square_earth

1. Publish the workspace SHA, build invocation and version policy. Confirm where observer-specific atomic commits, historical span payloads, gap recovery and validated high wrap words, and reflow identities live.
2. Specify presentation of ordered host layer payloads, transforms, cursor shape, unknown colors, masks, image deletion and mode-only patches. Distinguish byte increments from cumulative progress and define reset and disconnected-view semantics.
3. Confirm clock-to-host deadline conversion, allocator bounds, lossless replay pressure, pick reference for unacknowledged devices, and tested failure behavior in panic-abort builds. Resolve the service extraction and release matrix with host reviewers independently.
