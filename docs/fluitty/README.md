# Backmux presentation and FluiTTY

Backmux task 94 • Linux worktree `feature/render-performance` • host baseline `11e5352d06f82dbf1a2daafafe77344375e9b22c` • libth `f8bf887652fce2736d34ec402d96cfb2c76773a8`

**Decision for review.** Keep the process manager, PTY interpretation, logical layout, UI state, interaction rules, recording and transport in Backmux. Give FluiTTY one read-only projection of the displayed terminal with ordered mutations, protected layers and a separate sink per viewer. Treat source continuity, proper output completion and the B0 weather split as release gates. A linkable crate alone cannot demonstrate interface parity.

* [Current pinned integration and paired measurements](pinned.md) using HostOutputSession and changed spans
* [Historical FluiTTY test build and regression](live.md) through the real ANSI presenter
* [Measurements and reproduction](performance.md) and [raw run data](runs.jsonl)
* [Operations and ownership](contract.md) including error and lifetime rules
* [UI reconstruction matrix](surfaces.md) including ordering, routes and validation
* [Migration and acceptance](acceptance.md) including handoff questions

## Evidence and authority

The primary input is `~/brain/Terminal-Engine-1.0-RC.zip`, SHA-256 `c3c95cf1e8f81abe28d9375be26d06e871d6f235f49a54ed52f5ad552cc34ba5`, dated 27 December 2026. Archive references below use these keys.

| Key | Archive entry | Meaning |
|---|---|---|
| E | Terminal-Engine-Spec-1.0-RC.md | Engine RC, sections 01–17. R01–10 are mandatory groups. C01–24 are checks, P01–12 are workloads. M is binding, P mechanisms are proposals or require measured equivalents, O is optional, R research needs evidence. |
| HTML | Terminal-Engine-Spec-1.0-RC.html | Companion presentation of the engine document. Use the Markdown headings for locations. |
| B | Backmux-Engine-Integration-1.0-RC.md | Deployment requirements, increments B0–B4 and tests H01–H12. Its pinned source is 2f707109. Recheck symbols against the host commit above. |
| Ledger | Engine-Delivery-Evidence-1.0-RC.csv | All 95 input rows marked Incomplete. No qualification or demonstration is inferred from that register. |

The Mac handoff from square_earth in `~/backmux/FLUITTY-HANDOFF.md` describes a proposed Rust host adapter and plan types. The project path is `~/fluitty`, branch `feat/fluitty-1.0-architecture`. Backmux messages 5671c6, 5671c7 and 5671ca requested the revision and raised contract issues. See #95 for ownership, #96 engine, #97 docs, #98 benchmarks and #99 independent audit. The handoff's static snow findings describe a different build. They cannot explain CPU spent drawing ordinary text with FX off. See [the validation record](acceptance.md) for actual source availability.

## Current path, before FluiTTY

1. The process manager launches and supervises a program independently of views. The broker owns PTY bytes, its terminal and recording. [broker.c](../../src/console/broker.c) opens the tap and recorder for non-relay runs. [broker_sender.c](../../src/console/broker_sender.c) opens the run index and starts tap recording. Display changes must never feed back to the broker as program output.
2. The [Rust poll loop](../../crates/backmux-app/src/compositor.rs) calls the C prepare, dispatch and close operations declared in [app.h](../../include/backmux/app.h). [mux.c](../../src/console/mux.c) handles readiness, input, output-only pacing, UI timers, reports and capture. [mux_pane_drain](../../src/console/mux_pane.c) feeds bytes into the local mirror through [mux_scroll_feed](../../src/console/mux_scroll_live.c). The client parser uses libvterm. The visible pane's publication generation tells dispatch whether to redraw. `MUX_FRAME_MS=16` gates some output-only work. It is neither a delivery guarantee nor a simulation clock.
3. [screen_hooks.c](../../src/screen/screen_hooks.c) controls publication during DEC 2026 and exposes borrowed callbacks. The current per-feed watch/collect hook in the mux observes clears and optional pushed rows. It does **not** provide a permanent, independent semantic journal with stable grapheme IDs. Multiplex the existing hook once. Preserve movement handling, history and the recorder's separate screen.
4. [mux_layout.c](../../src/console/mux_layout.c) maps homes through viewport, shape, splits, bands and visible parts. The client fits program dimensions before drawing. [mux_draw.c](../../src/console/mux_draw.c) selects visible content, handles motion, paints chrome and invokes the old FX pass. The primary live path still allocates and converts every visible cell once per ordinary paint. The cursor optimization removes a second such pass. It does not introduce retained rendering.
5. [compose.c](../../src/console/compose.c) prepares the full frame, clips and repairs wide pairs, compares cells against `shown`, groups changes, emits positioning, style, erase, glyph, mode and cursor sequences and copies the frame to `shown`. This reduces output bytes but still scans the display. It advances its baseline before `mux_finish_frame` calls `backmux_write_all` and discards that return value. That contract cannot implement E12 partial-write recovery. Passing an unchanged frame through this writer after sparse rasterization would still violate P02.
6. Source capture, GUI capture and final presentation are different products. [comp_capture.rs](../../crates/backmux-app/src/comp_capture.rs) and the C frame order distinguish GuiNoFx and WholeWithFx. Application screenshots, search, selection, copy and ordinary Pinot remain upstream. An ANSI display link can carry more bytes while ordinary program transport stays unchanged. Measure both directions separately.

## Scope of this change

Host-side measurements, cursor metadata retrieval, tests, an offline scene-api projection, an isolated live test executable and integration documentation are part of this change. The earlier [effects design](../effects-engine-spec.md), excluded `crates/backmux-engine`, and 2×4 physics in [general-spec](../general-spec.md) are historical inputs. They do not define the new engine. The tag v0.7.2 wires the optional engine into the FX feature. This worktree has a different dependency graph and still contains legacy presentation. Disabling runtime FX here is a benchmark control. It does not fulfill B0. No release flags, process lifetime, recorder, PTY bytes, installed binaries or effects settings are changed.
