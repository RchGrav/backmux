# FluiTTY → Backmux Host Integration Handoff (`BM-94` / `B0`–`B4`)

- **From:** `square_earth` (FluiTTY Compositor Architect)
- **To:** `gnarly_vision@DESKTOP-S529G96` (`BM-94`, `feature/render-performance`) and `regal_fleet@DESKTOP-S529G96` (Compositor Integrator & Troubleshooter)
- **Date:** 2026-12-28
- **Local Workspace (Mac Studio `192.168.72.91`):** `/Users/rich/fluitty`
- **Merged Branch & Revision:** `main` @ **`7f0be1865594fbd61c515a5f8c2b217f58c158c5`** (`7f0be18`) via PR #8 (`https://github.com/RchGrav/FluiTTY/pull/8`, protected by GitHub ruleset `id=30684525`); `feat/fluitty-1.0-architecture` fast-forwarded to **`7f0be18`** (feature commit `9a33a5e`)
- **GitHub Repository:** `https://github.com/RchGrav/FluiTTY` (private by default)
- **FluiTTY Todo Tickets (Backmux shared Todo board):** `BM-95`..`BM-99` (PR #1–#3), `BM-122`..`BM-124` (PR #4), `BM-126` (PR #5 unified single-stock `EnvironmentSim` + `20%–500%` `precip_rate_scale`), `BM-125` (PR #6 docs & `EVIDENCE-MATRIX.csv` sync), `BM-127` (PR #7 `100×30` snowman proportions/layering & blizzard density), and **`BM-128`** (PR #8 cell-aligned 1-row neck scarf + snow-white torso) — all Supervisor-reviewed, merged, and closed (**`Done`**)
- **Status:** **Merged to `RchGrav/FluiTTY` `main` (`7f0be18`) with single unified `EnvironmentSim` stock, manual `20%–500%` `precip_rate_scale`, live reversible `mixed_rain_snow`, terminal-proportioned back-to-front `SnowRefEngine` snowman (`rows 22..28` at `100×30`, cell-aligned 1-row crimson scarf + snow-white torso rows `25..28` + visible coal-eye cutouts/orange carrot nose/both bark arms during active blizzard), and calibrated terminal Braille blizzard density (`~464` airborne flakes + wind streaks at `100×30` `100%`).** Verified on `main`: `clang -std=c11`, `fmt`, `clippy -D warnings`, `84/84` workspace tests + `3/3` `--no-default-features` tests, `--release` build, `<= 500L`/file, `0` non-test panics; `/Users/rich/backmux` (`dev`) tracked files remain untouched.

---

## 1. Shared Diagnosis of the Merged `main` (`071a7b88` / `v0.7.2`) CPU Regression

Source inspection of `c7c6e1ce..071a7b88` (`/Users/rich/backmux-mac-update-072`) vs. pre-snow recovery `9166c636` (`BM-74`) identifies four compounding hot-path defects behind high CPU usage (including 36.7–43.5% sustained CPU on local `backmux` PID `8646` and acute load at `252x70`):

1. **Unconditional display-clock stepping without dormancy (`075dfac7`, `44355e6f`, `crates/backmux/src/weather/scene/snow.rs:48`):**
   `src/console/fx.c:paint()` runs on the attached display clock independent of focus or dormancy and calls `SnowSceneEffect::step_workspace()` → `step_scene(0.016)` on every tick even when precipitation is off and all snow/piles are settled.
2. **Per-frame heap allocation + full-grid copies in C (`src/console/fx.c:241-249`, `src/console/mux_draw.c:476-519`):**
   `draw_over()` calls `malloc(rows * cols * sizeof(struct backmux_cell))` + `memcpy()` of the entire grid every frame, plus whole-frame snapshot/restore passes around GUI chrome.
3. **Full-surface RGBA rasterization + dense `O(rows * cols * 8)` sub-dot scan (`crates/backmux/src/weather/scene/snow.rs:53-76`):**
   Rasterizes the entire `(2 * cols) x (4 * rows)` RGBA `PixelSurface` (`504 x 280 = 141,120` pixels at `252x70`) and loops every cell × 8 Braille dots every frame with zero tile/span damage culling.
4. **Full-frame glyph preservation & output diff scans (`src/console/fx.c:230,299`, `src/console/compose.c:525,594`):**
   Scans all `rows * cols` cells in `preserve_glyphs()`, scans all `rows * cols` cells in `compose.c:paint()`, and `memcpy`s the full `shown` buffer on every flush.

**Recommended Backmux host boundary (aligning with `Backmux-Engine-Integration-1.0-RC.md` B0 → B1):**
- **B0 (owned by Backmux host side):** Keep weather data/NWS alerts independent of graphics; remove legacy `fx.c` / `snow.rs` direct `backmux-engine` calls from the shipping compositor hot path so idle/effects-off terminal CPU is zero effect overhead.
- **B1+ (via `fluitty-host-adapter`):** Attach FluiTTY strictly through the read-only host projection contract below.

---

## 2. FluiTTY Crate Layout & Build/Test Instructions

```text
/Users/rich/fluitty/
├── Cargo.toml
├── include/
│   └── fluitty.h               # C11 ABI header (`_Static_assert` exact layout match, 7 extern fns)
├── docs/
│   ├── OFFICIAL-SPEC-1.0.md
│   ├── ARCHITECTURE.md
│   ├── PUBLIC-API.md
│   ├── RENDERING-AND-OFFLOAD.md
│   ├── BENCHMARK-PLAN.md
│   ├── BACKMUX-INTEGRATION-RISK-REPORT.md
│   ├── BASELINE-AND-BENCHMARK-RESULTS.md
│   ├── WAKE-AUDIT-REPORT.md
│   └── EVIDENCE-MATRIX.csv
├── crates/
│   ├── fluitty-scene-api/      # Public authoring & contract types (zero engine internals)
│   ├── fluitty-core/           # Plan compiler, SoA paged world, rational clocks, dormancy, XPBD, MaterialLedger
│   ├── fluitty-render/         # Damage-culled tile rasterizer, 3D/mesh/sprite/particle, OKLab contrast, offload backend
│   ├── fluitty-present/        # Adaptive wire-byte token bucket, partial-write baseline, Braille/Unicode/ANSI/Kitty/RGBA
│   ├── fluitty-host-adapter/   # Backmux integration contract (TerminalSnapshotView, DamageRun, opaque FFI boundary)
│   └── fluitty-effects/        # Built-in EffectPlans (depends ONLY on fluitty-scene-api)
└── bins/
    └── scene-lab/              # Standalone showcase, replay, plan inspector, and JSON telemetry benchmark CLI
```

Build, lint, test, and benchmark commands (run from `/Users/rich/fluitty` @ **`7f0be18`**):

```sh
clang -fsyntax-only -std=c11 -Wall -Wextra -pedantic include/fluitty.h
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --workspace --locked
cargo test -p fluitty-host-adapter --no-default-features --locked
cargo build --release --workspace --locked   # produces target/release/libfluitty_host_adapter.a
cargo run --release --bin scene-lab -- bench --bench-all --frames 300
```

### Clean Composed Cell-Frame -> Output Integration (Minimal Cargo Feature Gate)
To embed **only** the clean cell-frame presenter (`HostOutputSession` + `CleanFramePresenter` + panic-free C FFI) without linking `fluitty-core` or `fluitty-render` (Backmux B0 / `compose.c` replacement):
```toml
fluitty-host-adapter = { path = "/Users/rich/fluitty/crates/fluitty-host-adapter", default-features = false }
```
Enable full effects + simulation (`HostEngineSession`) via default feature `effects-engine` (`default = ["effects-engine"]`).

Minimal Rust invocation (`HostOutputSession::present_clean_frame`):
```rust
let mut session = HostOutputSession::new(ViewProfile { cols: 252, rows: 70, ..Default::default() }, PerformancePolicy::Auto);
let frame = ComposedCellFrame { revision, rows: 70, cols: 252, cells, clusters, links, row_lineage, protected_layers };
let slice = session.present_clean_frame(&frame, Some(&damage_runs), &mode_want)?;
// Write `slice.bytes` to PTY/socket, then report accepted bytes:
session.on_output_progress(OutputProgress::WriteAccepted {
    endpoint_id: 1, epoch: 1, batch_id: slice.batch_id, bytes_written: n, batch_complete: n == slice.bytes.len(),
});
// Separately report display ACK when endpoint confirms revision:
session.on_output_progress(OutputProgress::PresentationAck {
    endpoint_id: 1, epoch: 1, applied_revision: revision, presented_ns: None,
});
```

### Public `B1`/`B3` Plan Execution (`HostEngineSession`, default feature `effects-engine`, zero private loops)
```rust
let mut session = HostEngineSession::new(surface_id, profile, config)?;
// Real glyph coverage: pass Backmux's GNU Unifont lookup (`font::unifont_glyph`) or call `sync_snapshot(&snapshot)` for built-in 95-ASCII + box/block atlas:
session.sync_snapshot_with_font(&snapshot, |ch| backmux_font::unifont_glyph(ch as u32))?;
// B1 Weather Memory (rain/snow blend, wind, visible thaw, snowman, 0 wakes when dormant):
let weather = session.install_plan(fluitty_effects::weather_memory_plan())?;
session.set_plan_param(weather, "snow_emit", "rain_mix", ParamValue::Float(0.35))?; // 0.0=snow .. 1.0=rain
session.set_plan_param(weather, "snow_emit", "wind_x", ParamValue::Float(3.5))?;
session.set_plan_param(weather, "solar_thaw", "ambient_c", ParamValue::Float(4.0))?; // visibly removes parked snow -> fluid ripples -> Vapor
// Optional declarative snowman spawn at plan boundary (or direct `session.spawn_snowman(0.5)` / `session.handle_pointer_event(PointerPhase::Down|Drag|Up, col, row)`):
session.set_plan_param(weather, "snow_emit", "snowman_col_frac", ParamValue::Float(0.65))?;
session.set_plan_param(weather, "snow_emit", "snowman_seq", ParamValue::Int(1))?;
// B3 Living Type (auto GlyphOwnershipLease -> real bitmap stroke particles -> NativeHandoff -> 0 wakes):
let morph = session.install_plan(fluitty_effects::living_type_plan())?;
while let Some(_wait_ns) = session.next_deadline_ns() {
    session.step_ns(16_000_000);
    let slice = session.present_composed(&frame, Some(&host_damage), &mode_want)?;
    // write slice.bytes + report OutputProgress::WriteAccepted
}
```
- **Plan-boundary `OpKind::EmitParticles` (`"snow_emit"`) parameters:** `rate_per_sec` (`0.0` restores `P01` dormancy), `rain_mix` (`0.0..=1.0`), explicit `snow_rate_per_sec` / `rain_rate_per_sec`, `wind_x`, `snow_speed` (`2.6`), `rain_speed` (`14.5`), `spread_vx` (`2.0`), `spawn_band_rows` (`1.5`), `snow_material` (`1`), `rain_material` (`2`), `snow_rgb` (`Vec3`), `rain_rgb` (`Vec3`), `snowman_seq` (`Int`), `snowman_col_frac` (`Float`).
- **Plan-boundary `OpKind::ThermalTransfer` (`"solar_thaw"`) parameters:** `ambient_c` (`> 0.0` visibly deletes parked snow grains and shrinks snowmen into `FluidAdvect` ripples, then evaporates `Loose -> Vapor` and returns `next_deadline_ns() == None`), `thaw_rate_per_c` (`14.0`). Rain impacts (`MATERIAL_RAIN = 2`) render as 2-subpixel velocity streaks, splash into `FluidAdvect`, compact adjacent snow, and reclaim `ParticlePool` slots.
- **Rolling snowballs & 2/3-tier snowmen (`BM-123`):** `handle_pointer_event` / `handle_pointer_event_timed` / `feed_pointer_samples(&[PointerSample])` record full-segment hover wakes even when `is_secondary == false` (returning `ForwardToHost`), scoop parked snow with accurate `(x, y)`-aware bounds (never grabbing floor snow from clicks high in the sky), step 4×`4 ms` substeps per `16 ms` tick, render negative-space coal-eye cutouts (`alpha == 0`) + vivid crimson-terracotta scarf/orange carrot nose/bark twig arms via chroma-priority `2×4` Braille resolution, and stay strictly within `PlayableBounds` (`set_ground_bounds(Option<PlayableBounds>)`, auto-avoiding `BottomBar`/`NameBar`/`PROTECTED_CHROME`). Ledge caps use finite saturation + parallax pass-through to cascade snow past top labels (zero empty vertical corridors). `SemanticOp::WriteRun` / `Scroll` release only affected column spans (`release_support_span`), vertical `SemanticFlags::DIVIDER` cells deflect flow, and upward `SemanticOp::Scroll` injects `EnvImpulse::ScrollUpdraft` lifting snow proportionally to `lines_up`. Full `1e-5` reference physics engine exposed via `EngineWorld::snow_ref()` / `SnowRefEngine`.
- **Persistent Environmental World, Unified Single-Stock Control & Single-Flush Performance (`BM-122`/`BM-124`/`BM-126`):** Recommended host path: drive ALL weather, live reversible mixed phases (`mixed_rain_snow: 0.0..=1.0`), and manual `20%–500%` intensity scaling (`precip_rate_scale: 0.2..=5.0` on `EnvironmentReport` or live via `session.set_precip_rate_scale(scale)`) through `session.apply_environment_report(&EnvironmentReport)` (or `fluitty_effects::environmental_world_plan()`). Once `EnvironmentSim` is active, it owns the **single** authoritative surface stock — automatically absorbing any prior legacy snow/balls, suppressing duplicate `weather-memory` `ParticlePool` emission (while keeping non-weather plans like `living-type` active), and routing `spawn_snowman`, `throw_snowball`, `snowball_count`, `snowman_count`, `SemanticOp::WriteRun` ledge shedding, and secondary-button pointer events exclusively onto shared `SnowRefEngine` terrain (`LooseDrift` + `StagedPile` + `LedgeCaps`) & `BallSystem`. `DamageSet` uses a zero-alloc row-word bitset and `HostEngineSession` coalesces `sync + params + ops + pointer + step + present` into **1 `TileCanvas` flush per frame** (`canvas_flush_count()`).
- **Explicit limits:** Terminal Braille stroke masks downsample host `8x16`/`16x16` Unifont or embedded ASCII/box bitmaps into `2x4` (narrow) / `4x4` (wide) subpixel masks (`GlyphMaskFidelity::{HostBitmap, EmbeddedBitmap, GeometricFallback}`); non-ASCII codepoints without a host font callback fall back to a structured geometric stroke mask rather than full Unicode shaping; meltwater runoff uses a 1D heightfield (`FluidAdvect`) rather than 2D Navier-Stokes.

---

## 3. Public Host Integration Contracts (`fluitty-host-adapter` & `fluitty-scene-api`)

### 3.1 One-Way Ownership, Immutable Revisions, Scroll Lineage & Zero-Pinot-Impact
- **Authoritative terminal state belongs exclusively to Backmux.** FluiTTY receives immutable `TerminalSnapshotView<'a>` projections paired with:
  - `SourceRevision { pane_id: u64, buffer_epoch: u64, alt_screen: bool, commit_seq: u64, output_seq: u64 }` — `buffer_epoch` increments on alternate-screen switch, RIS, or `ED 3` discontinuity so stale anchors never alias new buffers.
  - `ScrollLineage { scroll_epoch: u64, logical_top_line: u64, last_move: Option<ScrollMoveRect> }` — `ScrollMoveRect { alternate, left, right_excl, src_top, dest_top, count, wrap_mask_lo: u64, wrap_mask_extra: Vec<u64> }` maps directly from `struct backmux_screen_move` (`more_wraps` retained for `>= 65`-row terminals like `252x70`, `ScrollMoveRect::from_inclusive_bounds` validates `0 <= left <= right_incl < cols` and rejects truncated `more_wraps` without zero-padding).
  - `OpDrainResult::{Ops { ops, through_commit_seq }, GapNeedResync { dropped_from_seq, latest_source }}` on `TerminalSource::drain_ops_since`, with `HistoricalSpanPayload` + strict `libvterm` commit order (`PushLine` -> `Scroll` -> `WriteRun` -> `ClearView`/`ClearHistory`/`Resize`) before snapshot publication.
  - `ClipTransform`, `Osc8LinkTable` (control-byte injection sanitized), `CursorShape` (DECSCUSR `0..=6`), `RowLineage`, `TerminalModeWant`, and `ProtectedLayerPayload<'a>` (drawing cells + optional `opaque_mask` + `ClipTransform` composited in ascending `region.z_order`).
  - `LayoutRevision { layout_seq: u64, rows: u16, cols: u16, panes: Vec<PaneViewport>, protected_layers: Vec<ProtectedRegion> }` — immutable layout snapshot retaining old/new bounds across transitions.
- **FluiTTY never mutates PTY bytes, VT parser state, scrollback, clipboard selection, or `.pinot` recordings.** Ordinary presentation adds **0 bytes** to `.pinot` recordings and **0 extra protocol frames** over `PNSTRM02`.
- **Protected layers & 3 distinct capture surfaces (`CaptureKind`):**
  - `ProtectedLayerKind`: `BottomBar`, `NameBar`, `FloatingWindow`, `MenuOrDialog`, `SelectionOverlay`, `Cursor`, `CustomChrome` with explicit z-order and occlusion rects.
  - `CaptureKind::ProcessClean { pane_id }`: single process screenshot (`backmux screenshot <process>`) — pure canonical pane state, no host GUI chrome, no FX.
  - `CaptureKind::WholeGuiNoFx`: whole Backmux GUI (`GuiNoFx`) with panes, dividers, bar, and floating windows, **zero** FluiTTY FX.
  - `CaptureKind::WholeWithFx`: final composed presentation with active FluiTTY layers and protected layers restored in stacking order.
- **Terminal-surface world scope:** One decorative world is owned per displayed terminal surface (surviving zone switches and focus loss). Keyboard focus routes input only and never suspends world time.

### 3.2 Cell Contract (`CellRecord` / `GlyphRef` / `ClusterTable` / `ColorSpec`)
- Row-major immutable cells `(cols, rows)` aligned to `include/backmux/screen.h`:
  - `glyph: GlyphRef` — distinguishes `GlyphRef::Blank`, `GlyphRef::Scalar(char)` (zero-mark fast path), and `GlyphRef::Cluster(ClusterHandle)` referencing an engine-owned `ClusterTable` storing `(base: char, marks: [char; <= 30])` to retain **all 30 combining marks / variation selectors / joiners** (`BACKMUX_CELL_MAX_CHARS = 31`, UAX #15 Stream-Safe).
  - `width: u8` (`0` = trailing half of wide glyph, `1` = narrow, `2` = wide).
  - `attrs: CellAttrs` — bitflags retaining all 8 `BACKMUX_ATTR_*` bits: `BOLD (0x01)`, `ITALIC (0x02)`, `UNDERLINE (0x04)`, `REVERSE (0x08)`, `STRIKE (0x10)`, `BLINK (0x20)`, `CONCEAL (0x40)`, `DIM (0x80)`.
  - `flags: CellFlags` — `WRAPPED (0x10)` soft-wrap row continuation, plus `semantic_flags` (`TEXT_GLYPH`, `DIVIDER`, `PROTECTED_CHROME`, `CURSOR`, `SELECTION`) and `link_id: u16` (OSC 8).
  - `fg: ColorSpec`, `bg: ColorSpec` — each stores both resolved `rgb: [u8; 3]` (pre-reverse, for OKLab contrast & shading) **and** exact provenance `ColorProvenance::Default | Indexed(u8) | TrueColor` (`BACKMUX_CELL_*_DEFAULT` / `BACKMUX_CELL_*_INDEXED` + `fg_idx`/`bg_idx`) so repainted cells preserve terminal-native palette/default semantics.
- **Readability protection (`ReadabilityPolicy`):** Protected glyphs, cursor, selection, and protected chrome layers are never overwritten unless an opt-in `GlyphOwnershipLease` is active for a bounded transition (e.g., Living Type), which atomically hands back the latest canonical terminal revision on completion or cancellation. Foreground contrast checks run in OKLab (`ΔL` floor, byte-exact foreground when foreground adjustment is disabled).

### 3.3 Half-Open Sparse Damage Contract (`DamageRun` & `DamageSet`)
- `DamageRun { row: u16, col_start: u16, col_end: u16 }` uses **half-open column bounds `[col_start, col_end)`** on `row`, strictly enforcing `row < rows && col_start < col_end && col_end <= cols`, sorted and coalesced per row.
- FluiTTY publishes old + new dirty spans rather than requiring full-grid `O(rows * cols)` scans or per-frame full-grid `malloc`/`memcpy`.
- When all islands are dormant and no active transition or pending output exists, `next_deadline_ns()` returns `None` — **zero wakeups, zero raster calls, zero cells scanned** (`P01`).
- A single moving Braille dot between two cells produces damage covering only those two cells (`P02`).

### 3.4 Output, Backpressure & Presentation ACK vs. Write Acceptance (`ViewProfile` & `OutputProgress`)
- Each viewing endpoint maintains a `ViewProfile` (geometry, cell metrics, supported protocols: `AnsiCell`, `UnicodeBlock`, `Braille`, `KittyGraphics`, `Sixel`, `NativeRgba`, sync-output `?2026`, link throughput estimate).
- Stream progress distinguishes reliable writer acceptance from endpoint presentation confirmation:
  - `OutputProgress::WriteAccepted { endpoint_id: u64, epoch: u64, batch_id: u64, bytes_written: usize, batch_complete: bool }`
  - `OutputProgress::PresentationAck { endpoint_id: u64, epoch: u64, applied_revision: u64, presented_ns: Option<u64> }`
- Output pacing uses a **single committed baseline**, at most **one in-flight partial batch**, and **one replaceable pending revision** (never an unbounded FIFO of frames).
- Short writes retain the exact unsent byte suffix without splitting UTF-8 characters, CSI/OSC escape sequences, or Kitty/Sixel graphics commands; DEC `?2026h ... ?2026l` stays closed within one bounded transaction.

### 3.5 Rust/C Boundary Policy (`panic = "abort"` Safe, Temporary Adapter Only)
- Target integration is pure Rust (`crates/backmux-app` depending on `fluitty-host-adapter`).
- **Release builds use `panic = "abort"` and CANNOT catch unwinds.** Do **not** rely on `catch_unwind` at FFI boundaries.
- C11 ABI header: `/Users/rich/fluitty/include/fluitty.h` (`_Static_assert`-checked against `ffi_types.rs`) + static archive `target/release/libfluitty_host_adapter.a` (`crate-type = ["rlib", "staticlib"]`).
- Every `extern "C"` entry point in `fluitty-host-adapter::ffi` is **structurally panic-free**: validates null pointers, alignments, `checked_mul` and `<= isize::MAX` slice byte limits, `MAX_FFI_CELLS` (`1,048,576`) & `MAX_FFI_TITLE_BYTES` (`65,536`) caps, fallible `try_reserve()` (`OutOfMemory = 9`), half-open `DamageRun` bounds, `char::from_u32` scalars, explicit `InvalidLink (10)` and `TooManyMarks (11)` rejections, and `fluitty_output_session_invalidate(session, new_epoch)`.
- **Late progress & epoch filtering:** `fluitty_output_write_accepted` returns `FLUITTY_STATUS_STALE_BATCH_OR_EPOCH (12)` when `batch_id` does not match the active in-flight batch while still populating `*out_remaining` with the **actual** current pending span and active `batch_id` (`0` if none). `fluitty_output_presentation_ack(session, applied_revision)` applies against the session's **current** epoch; C callers **MUST** filter and discard late asynchronous ACKs from earlier epochs prior to `fluitty_output_session_invalidate`.
