# Programmable Braille Pixel-Art Animation & Effects Engine Specification

**Status:** Authoritative architecture specification (standalone Rust engine, `crates/backmux-engine`)  
**Scope:** Compositor-agnostic, zero-C / zero-`libvterm` virtual-TTY compositor and 4-layer programmable effects engine.

---

## 1. Goals, Non-Goals, and Assumptions

### Goals
- Embed programmable retro pixel-art animations and visual effects inside a compositor-owned virtual TTY/text console without coupling simulation logic to Braille or terminal cells.
- Provide a pure-Rust virtual-TTY state machine and `GroundTruthCell` grid ready to replace `libvterm` without changing effect code.
- Keep CPU usage minimal via retained graphical state, dirty-region damage tracking, and active-versus-dormant simulation objects (**a stationary snowbank has zero recurring simulation cost**; **one moving snowflake in a 500,000-pixel scene performs one snowflake's worth of simulation work**).
- Support monochrome pixel art, best-effort color pixel art (recommending blank margins around colored regions where they improve legibility), arbitrary-angle hole-free rotation, and articulated mesh warping.
- Preserve terminal recording integrity and agent readability by separating visual appearance in the compositor from actual virtual-TTY content mutation.
- Enforce user control via an explicit Dynamic Blacklist permission model where every capability and behavior is an independently addressable boolean.

### Non-Goals
- Prescribing a single rendering backend, SIMD instruction set, GPU API, or terminal emulator protocol.
- Mutating or reinterpreting live PTY byte streams emitted to recordings or agents unless `allow_terminal_content_mutation` is explicitly authorized.
- Replacing user-configured terminal themes; explicit colors set by applications retain their semantic intent.

### Assumptions & Host-Dependent Details
- **Mandatory assumption:** The host compositor owns a cell grid representing the application's ground-truth screen state, distinct from the final composited output grid sent to the display.
- **Host-dependent details:** Whether the host exposes truecolor (24-bit RGB), 256-color, or 16-color output; whether synchronized output (`DEC ?2026`) is honored; how default terminal background/foreground theme RGB values are queried (`OSC 10/11`); whether native pixel protocols (Kitty/Sixel) are available alongside Braille (`U+2800..U+28FF`).

---

## 2. Four-Layer Architecture & Rendering Semantics

### Layer Separation (Mandatory Product Behavior)

```mermaid
flowchart TD
    A["Layer 1: Simulation State<br/>Continuous coords, physics, trajectories, dormant profiles"]
    B["Layer 2: Pixel-Art Engine<br/>Sprites, transforms, mesh warping, procedural rasterization"]
    C["Layer 3: Compositor<br/>Ground-truth cells, 5-state bg, OKLab contrast, damage"]
    D["Layer 4: Output Adapter<br/>Braille 2x4, half-blocks, native pixels, diff ANSI"]
    A --> B --> C --> D
```

**Braille is an output encoding.** Layer 1 (Simulation) operates exclusively in continuous pixel/world coordinates (`f32`/`f64` or fixed point) and MUST NOT iterate over Braille dots, terminal rows/columns, or ANSI escape sequences.

### Prescriptive Computational Requirements vs. Permissive Techniques

| Architectural Requirement (Mandatory) | Implementation Choice (Permissive) |
|---|---|
| Retain unchanged graphical state | Tiles, spans, cached pixel surfaces, per-effect `LayerStack` |
| Track changed regions (damage) | `u64` tile bitmaps (`fg_words`/`bg_words`), `CellBitset`, bounding rects |
| Track active vs. dormant objects | Sparse vectors, spatial hashing, 1D height profiles, trees |
| Reuse unchanged transformations | Precomputed sprite frames, LUTs, cached meshes |
| Avoid redundant output | `TileDamage -> CellBitset -> AnsiEmitter::emit_dirty` propagation |
| Preserve continuous coordinates | `f32`, `f64`, or fixed-point arithmetic |

### End-to-End Damage Propagation & `TerminalSource` Integration
- **Host grid integration (`TerminalSource`):** Rather than forcing hosts to re-parse escape streams, `Compositor::compose_source` consumes any authoritative terminal grid implementing `TerminalSource` (source ID, generation counter, cell accessor with display `width`, optional shared `combining` mark suffix, and optional `dirty_words` bitset).
- **Isolated per-effect layers (`LayerStack`):** Each active effect owns its own `PixelSurface` layer. `LayerStack::compose_dirty` merges only dirty `8×8` tile bits across enabled layers so clearing or moving one effect never erases another.
- **Zero-work idle & sparse update:** `PixelSurface` tracks separate foreground (`fg_words`) and explicit background (`bg_words`) tile damage plus a monotonic `generation`. `Compositor` skips all cell evaluation (`cells_evaluated == 0`) when terminal, surface, and overlay generations match, and recomputes only dirty tiles (plus `±2` halo rows for localized background suppression changes). `AnsiEmitter::emit_dirty` walks only set bits in `dirty_cells` and returns immediately with zero allocation on idle frames.
- **Fixed-timestep physics & weather hook:** The interactive demo separates monotonic `16 ms` physics steps (`62.5 Hz`) from a `32 ms` render cadence (`31.25 Hz`) so pointer event frequency never speeds up animations, restricts grab/throw exclusively to the secondary button (`button == 2`), and exposes `SnowSceneEffect::apply_report(Option<SnowSeverity>, signed_wind)` so ending snowfall drains airborne flakes while preserving accumulated snow.
- **Full-pipeline telemetry:** `EffectTelemetry` records `sim_time_ns`, `raster_time_ns`, `compose_time_ns`, `emit_time_ns`, and their sum in `cpu_time_ns`, alongside `cells_evaluated` and `cells_emitted`.
- **Proportional adapter mapping:** `OutputAdapter::encode_cell_for_grid` maps cell coordinates proportionally across the full surface so switching between `BrailleAdapter` (`2×4`) and `HalfBlockAdapter` (`1×2`) never crops the scene.

### Five-State Background Model & Immutable Ground Truth

Every cell in the compositor-owned VT grid stores its **original** foreground and background separately from the composited result so repeated frames never progressively degrade colors:

| `CellBgState` | Meaning |
|---|---|
| `ExplicitRgb(Rgb)` | Application intentionally supplied a non-black RGB color (e.g., blue status bar). |
| `ExplicitBlack` | Application intentionally supplied black (`SGR 40`, `48;5;0`, or `48;2;0;0;0`). **Never equivalent to absent/default.** |
| `TerminalDefault` | Unset (`SGR 49`); resolved through the host terminal's current theme background. |
| `Transparent` | Underlying effect/background layer is intentionally visible through the cell. |
| `Unknown` | Host metadata did not supply enough information to classify intent. |

### Default Non-Disruptive Rendering & Perceptual Contrast Balancing
- **Default layer order:** Ordinary effects render **behind** terminal text and never obscure glyphs or block terminal usability.
- **Two-plane separation (foreground dots vs. background canvas — mandatory):**
  - **Foreground sub-pixel plane (`pixels`):** Braille/HalfBlock dots, snowflakes, particles, and sprites with transparent backgrounds. They render in empty or `Transparent` cells and are **occluded** behind occupied glyphs — they **MUST NEVER** convert their foreground dot color into a letter cell's background color or create `1×1` halo boxes over a background effect.
  - **Background color plane (`bg_pixels`):** Explicit continuous background color effects (e.g., grayscale waves, sky/water washes, highlight sweeps). Only this plane may alter cell backgrounds behind letters (or empty cells).
- **Perceptual color balancing (OKLab — signed 1-shade polarity):** When `apply_contrast_mitigation` is `true` and an explicit background effect color approaches or exceeds text lightness (`fg.l - bg.l < 0.18`):
  - **Never darken text into dark-on-bright reverse video.** Keep text at least one perceptual shade brighter than the background (`fg.l >= bg.l + 0.18`).
  - **Brighten text first, suppress background by remainder:** Lift the text foreground toward white first; if the text hits the white ceiling (`L = 1.0`), suppress the background effect by the remaining deficit.
  - **Smooth 2D text-region suppression:** When background suppression is required (e.g., a bright `#FFFFFF` white effect meeting white text), gray down the background as a continuous 2D gradient spanning the whole text run (including internal word spaces) and fading smoothly back into the surrounding effect so there are no isolated per-letter cutouts or hard single-row stripes. Specific falloff kernels, band counts, or distance fields are implementation choices rather than fixed mandates.
  - **Dark effect under blue-backed text:** Preserve the application's explicit blue background (`ExplicitRgb`) hue/chroma while ensuring foreground text remains readable (never flattening blue to black/gray).
  - **Gray text over gray effect:** Lift the foreground text luminance toward white while leaving the background at full strength when headroom allows.
  - **Explicit-black exception (mandatory):** When an effect requests pure black (`#000000`) beneath an `ExplicitBlack` cell, **do NOT trigger contrast mitigation** merely to reveal the explicit black background.
- **Highlight / Offset blending:** When `apply_highlight_offset` is `true`, compute a middle-ground highlight color in perceptual OKLab space (or cached fast approximation) between the desired effect background and the existing highlight/text-region color, preserving visibility of the existing background.
- **Monochrome & best-effort color pixel art:** Monochrome art maps binary coverage cleanly to Braille dots; best-effort color art resolves one foreground/background pair per output cell. Authors are encouraged (`recommend_color_margins = true`) to surround colored sprite regions with a 1-pixel blank margin when it improves cell-boundary legibility.

### Transformation & Mesh Warping Classes

| Technique | Suitable Use |
|---|---|
| Precomputed rotations | Repeated small sprite animations |
| Affine transformation | Fast rotation, scaling, translation |
| Inverse pixel mapping | Arbitrary-angle rotation without sampling holes |
| Articulated mesh deformation | Swimming dolphins, flags, flexible bodies |
| Vertex displacement | Waves, bending vegetation, rippling terrain |
| Procedural rasterization | Rotating snowballs, particles, shockwaves |
| Cached animation frames | Repeating mechanical or wildlife cycles |

### Visual Appearance vs. Actual Terminal Content Mutation

| Capability | Affects VT State / Agent View? |
|---|---|
| Background animation | **No** |
| Foreground color adjustment | **No** |
| Visual glyph substitution | **No** |
| Visual text displacement | **No** |
| Visual text disintegration | **No** |
| Actual terminal content mutation | **Yes** |

For Backmux, visual displacement and disintegration remain strictly inside Layer 3 (Compositor) so agents and `.pinot` recordings observe intact application text unless actual mutation is explicitly authorized.

---

## 3. User Permission & Disruption Model (Dynamic Blacklist)

Rather than an allowlist that blocks harmless effects by default, Backmux distinguishes three independent inputs:

1. **Declaration (`EffectDeclaration`):** What capabilities the effect *is capable of* using (static metadata).
2. **Configuration (`EffectConfig`):** What behaviors the effect *is currently instructed to* perform (explicit per-behavior booleans).
3. **Restrictions (`UserRestrictions`):** What the user has *explicitly prohibited* (individual booleans, optionally seeded by a `DisruptionPreset`).

### Deterministic Precedence Rule
For every capability `c`:
- If `!declaration.capable(c)` -> `NotDeclared` (effect cannot use `c`).
- Else if `!config.enabled(c)` -> `DisabledByConfig`.
- Else if `restrictions.prohibits(c)` -> `DeniedByPolicy` (falls back safely; **never silently elevates**).
- Else -> `Allowed`.

### Fallback vs. Rejection Semantics (Recommended: Observable Safe Fallback)
When a disruptive capability is denied, the recommended default is **partial disable / safe fallback** (e.g., render the background/particle effect without displacing or mutating text) rather than rejecting the entire effect outright, while emitting an explicit `CapabilityReport` observable to both the effect author and the user. Strict rejection remains selectable for effects that declare a capability mandatory.

### User-Facing Disruption Warnings
- **Visual glyph substitution:** *"Replaces displayed characters visually while keeping underlying terminal text intact."*
- **Visual text displacement:** *"Visually shifts terminal lines or characters off-grid (application text and clicks remain at their original positions)."*
- **Visual text disintegration:** *"Visually turns displayed characters into particles; underlying terminal text and recordings remain unchanged."*
- **Actual terminal content mutation:** *"Modifies the terminal's actual screen buffer. Agents, copy/paste, and recordings will see the altered text."*

### Disruption Policy Presets (Configuring Individual Booleans)
- `BackgroundOnly` (safest preset): prohibits visual substitution, displacement, disintegration, and actual VT mutation.
- `VisualEffects` (allows non-destructive compositor visuals): permits visual fg adjustment, substitution, displacement, and disintegration; prohibits actual VT mutation.
- `Unrestricted`: lifts restrictions except those the user explicitly re-checks; actual VT mutation still requires `config.allow_terminal_content_mutation == true`.

Every boolean inside `UserRestrictions` and `EffectConfig` remains independently toggleable (e.g., permitting visual text displacement while prohibiting disintegration).

---

## 4. Rust API & Data Model

Representative public contract implemented in `crates/backmux-engine`:

```rust
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CellBgState {
    ExplicitRgb(Rgb),
    ExplicitBlack,
    TerminalDefault,
    Transparent,
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GroundTruthCell {
    pub ch: char,
    pub fg: Rgb,
    pub fg_is_default: bool,
    pub bg: CellBgState,
    pub attrs: CellAttrs,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EffectConfig {
    pub allow_background_animation: bool,         // default: true
    pub allow_foreground_adjustment: bool,        // default: true
    pub allow_visual_glyph_substitution: bool,    // default: false
    pub allow_visual_text_displacement: bool,     // default: false
    pub allow_visual_text_disintegration: bool,   // default: false
    pub allow_terminal_content_mutation: bool,    // default: false
    pub use_passthrough_transparency: bool,       // default: true
    pub apply_contrast_mitigation: bool,          // default: true
    pub apply_highlight_offset: bool,             // default: true
    pub recommend_color_margins: bool,            // default: true
    pub reject_on_denied_capability: bool,        // default: false (safe fallback)
}
```

### Explicit Boolean Reference

| Boolean | Safe Default | Permission Required | Interaction with Restrictions |
|---|---|---|---|
| `allow_background_animation` | `true` | None (background safe) | Honored unless `prohibit_background_animation` |
| `allow_foreground_adjustment` | `true` | None (compositor-only) | Honored unless `prohibit_foreground_adjustment` |
| `allow_visual_glyph_substitution` | `false` | Visual opt-in | Blocked by `BackgroundOnly` preset |
| `allow_visual_text_displacement` | `false` | Visual opt-in | Blocked by `BackgroundOnly` preset |
| `allow_visual_text_disintegration` | `false` | Visual opt-in | Blocked by `BackgroundOnly` preset |
| `allow_terminal_content_mutation` | `false` | Explicit mutation opt-in | Blocked by `BackgroundOnly` & `VisualEffects` |
| `use_passthrough_transparency` | `true` | None | Respects `CellBgState::Transparent` |
| `apply_contrast_mitigation` | `true` | None | Preserves `ExplicitBlack` exception |
| `apply_highlight_offset` | `true` | None | Blends highlight toward OKLab midpoint |
| `recommend_color_margins` | `true` | None | Suggests 1-px blank margins for color art |
| `reject_on_denied_capability` | `false` | None | When `true`, denies entire effect if any requested cap is denied |

### Effect Authoring Interface (12 Capabilities)
An `EffectAuthoringContext` exposes to programmable effects:
1. Persistent private effect state (`Effect` trait `self`).
2. Reusable sprites and graphical asset cache.
3. Animation sequences and interpolation curves.
4. Active/dormant object creation, retirement, and destruction.
5. Coordinate transformations (affine, inverse-map, mesh warp).
6. Layer creation and z-order composition.
7. Collision and surface queries (e.g., 1D snowbank height profile / text ledges).
8. Pointer and keyboard event observation.
9. Environmental state subscriptions (decoupled pub-sub; env crate knows nothing about effects).
10. Timers and scheduled events on multidimensional clocks.
11. Explicit damage reporting (dirty rects/tile bitmasks).
12. Deterministic seeded randomness (`SplitMix64`).

---

## 5. Performance & CPU-Offloading Strategy Options

No single strategy is universally fastest; choose based on workload and measure with `EffectTelemetry`:

| Strategy | Best Workload | Tradeoffs | What to Benchmark |
|---|---|---|---|
| Dirty-tile bitmasks (`8×8` / `16×16` px) | Sparse particles, snowfall, cursor accents | Tiny `u64` overhead; wastes work if full screen animates | `pixels_changed` vs. `cells_evaluated` |
| Span / interval lists | Horizontal waves, scanlines, snowbanks | Minimal memory; complex merging for diagonal motion | Merge overhead vs. emit savings |
| Cached transformed sprites | Small repeated rotating/scaled icons | RAM growth per angle; O(1) blit | `cache_hit_ratio` and `memory_bytes` |
| Articulated mesh warping | Dolphins, flags, banners | Smooth organic motion; per-triangle scan conversion cost | `raster_time_ns` per vertex |
| Procedural rasterization | Snowballs, rings, explosions | Zero sprite RAM; ALU cost per covered pixel | `raster_time_ns` vs. cached blit |
| SIMD / lookup tables | Braille `2×4` packing, OKLab conversion | High throughput on dense scenes; platform maintenance | Frame ns on full-screen noise |
| Worker-thread rasterization | Multi-pane heavy shaders | Keeps compositor loop non-blocking; sync/copy overhead | Frame pacing & `missed_deadlines` |
| Optional GPU / compute offload | Large native-pixel canvases | Highest peak throughput; driver/headless complexity | End-to-end latency incl. readback |

---

## 6. Multidimensional Scheduling, Lifecycle & Resource Limits

The attached terminal owns the animation clock. Start at the selected speed
on the first frame and keep it through host focus changes. Only the displayed
workspace schedules animation. Hidden panes and detached programs have no
independent animation clocks. Static layers can wait for changes.

| Process | Example Cadence | Scheduling |
|---|---|---|
| Collision integration | Up to 240 Hz substeps (only while active objects move) | Suspended (`None`) when `active_objects == 0` |
| Active sprite / mesh animation | 30–60 Hz | Runs while displayed |
| Slow snowfall | Driven by sub-pixel visible motion | Skips redundant ticks |
| Accumulation (snowbank) | Analytical / event-driven on flake landing | **0 recurring simulation work** |
| Cloud / drift layers | Driven by visible motion | Runs while displayed |
| Solar position | Minutes | Animated light follows frame deadlines |
| Seasonal / calendar | Hours or days | On boundary event |
| Stationary assets | On damage only | Never scheduled |

**Zero busy-waiting:** The scheduler exposes `next_due_ms(now_ms) -> Option<u64>` so the host blocks directly in `poll()` / `epoll` / `tokio::select!`. No `sleep` loops or fixed-rate polling timers.

**Resource limits & failure behavior:** Engines enforce configurable caps (`max_active_objects`, `max_canvas_bytes`, `max_frame_budget_us`). Exceeding caps drops/retires lowest-priority particles cleanly rather than panicking or blocking the compositor. Cancellation halts scheduled clocks and drains transient buffers immediately.

### Observability (`EffectTelemetry`)
Every frame exposes: `cpu_time_ns`, `sim_time_ns`, `raster_time_ns`, `active_objects`, `dormant_objects`, `pixels_changed`, `cells_evaluated`, `cells_emitted`, `cache_hits`, `cache_misses`, `memory_bytes`, and `missed_deadlines`.

---

## 7. Testing & Acceptance Criteria

| ID | Criterion | Pass/Fail Condition |
|---|---|---|
| AC-1 | Default text protection | With default config, effects render behind text; `VtGrid` chars/fg/bg remain untouched. |
| AC-2 | Explicit-black exception | Pure black effect under `CellBgState::ExplicitBlack` triggers **zero** contrast mitigation. |
| AC-3 | Blue-backed dark effect | Dark effect under `ExplicitRgb(blue)` preserves the blue background hue while keeping text legible. |
| AC-4 | Gray-on-gray lift | Gray text over gray effect raises fg luminance toward white and darkens effect bg. |
| AC-5 | Highlight offset blend | `apply_highlight_offset = true` produces an intermediate OKLab blend preserving original bg visibility. |
| AC-6 | Transparent pass-through | `CellBgState::Transparent` passes underlying effect pixels through unmodified. |
| AC-7 | Permission denial fallback | Denied visual/mutation capabilities produce `CapabilityOutcome::DeniedByPolicy`, never silently elevate, and leave `VtGrid` untouched. |
| AC-8 | Visual vs. actual mutation | Visual disintegration/displacement keeps `VtGrid` ground truth 100% intact; actual mutation alters `VtGrid` only when both `config` and `restrictions` allow. |
| AC-9 | Dormant zero-cost invariant | Settled snowbank reports `active_objects == 0`, `sim_time_ns == 0`, `pixels_changed == 0`, `cells_emitted == 0` on idle ticks. |
| AC-10 | Rotation & mesh warping | Inverse-mapped rotation of a solid sprite produces zero interior holes; articulated mesh deforms vertices smoothly. |
| AC-11 | Sparse scaling | 1 moving snowflake in a 500,000-pixel scene updates 1 object and emits minimal changed cells (configurable benchmark). |
| AC-12 | Output adapter independence | Identical simulation produces valid output through both Braille `2×4` and half-block adapters without simulation changes. |

---

## 8. Open Decisions & Host-Compositor Tradeoffs

1. **Theme color discovery:** Should hosts require `OSC 10/11` replies before enabling contrast mitigation, or fall back to a configurable default palette?
2. **Truecolor downgrade:** How should best-effort color art quantize on 256-color terminals when multiple colored pixels land in one `2×4` Braille cell?
3. **Sync output negotiation:** When a host does not reply positively to `DECRQM ?2026$p`, what diff coalescing strategy minimizes tearing without delaying input echo?
4. **Native pixel coexistence:** When Kitty/Sixel image protocols are available, should Braille remain the default behind live text while native pixels handle detached preview regions?
5. **Agent recording policy:** Should recordings ever include compositor visual-disintegration layers when a user explicitly enables demo capture mode, or keep ground-truth VT streams unconditionally separate?
