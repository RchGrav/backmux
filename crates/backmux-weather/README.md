# Backmux weather

This crate authors a portable FluiTTY scene. Backmux supplies precipitation,
light, wind and drainage settings, a material view, artwork, population
admission and steering rules. FluiTTY owns the particles, fluid, collisions,
fields, agent state, perspective rasterizer, clock and checkpoints.
The production library depends only on the scene API among FluiTTY crates.

## Export

From the Backmux root, with a compatible standalone scene-lab on PATH, run

```sh
cargo run --locked -p backmux-weather -- thunderstorm > weather.json
scene-lab --load-package weather.json --ticks 120
scene-lab tui --load-package weather.json
```

The exporter writes one self-contained EffectPackage to stdout. Choose
`clear`, `flurries`, `snow`, `heavy-snow`, `blizzard`, `rain`, `thaw` or
`thunderstorm` (default). The console calls the same builder with a live
report. Its manual and NWS inputs can differ from these example presets.
The startup material drive embeds the connected material graph. Installing
a second precipitation plan would duplicate the source.

The build script splits each 512×320 SVG at its named groups, crops and
rasterizes the parts at half source resolution with transparent gutters,
and records each hinge relative to its parent. Positive SVG depth points
toward the viewer. The engine receives straight-alpha RGBA, an optional
emission plane and camera-space geometry. Only the five aircraft lights
have emission planes. Navigation lights use one seventh of alpha and white
strobes use half because the renderer adds emission to each RGB channel.
The lights resolve with distance. There is no time-varying flash on these
aircraft lights.

## Controls

| Names | Value and effect |
|---|---|
| `rate`, `density`, `fall_speed`, `growth`, `rain` | Scalar particle rate, solid population, velocity, profile growth and liquid flux |
| `celsius`, `wind`, `evaporation` | Scalar ambient temperature, signed reference wind speed and loss per wet cell per second |
| `light`, `irradiance`, `gustiness`, `cloud_cover` | Scalar illumination, solar heating, turbulence and canopy occlusion |
| `flash_hz`, `lightning` | Scalar discharge frequency and a separate trigger for one strike |
| `water_flow` | Integer 0 across panes, 1 per pane or 2 porous |
| `drainage`, `drain_open` | Integer 0 automatic, 1 soil, 2 manual or 3 open. A separate boolean holds the outlet open. |
| `inhabitants` | Boolean controlling all seven populations together |

The host applies related report changes in one material command and uses
the population binding for the independent switch. A one-shot drain holds
the outlet open for one simulation second. The sidecar records the actual
report, including the opening and closing edges.

Each seed generates persistent curiosity, aggression, sociability, caution,
energy, environmental preference, size and agility values. Steering uses
sensor gates and the previous mode. Flight changes with the wind, prey,
pointer, nearby agents and available lift. The rendered scale follows
camera depth. Swimmers have independent lifetimes. Draining a pool can
strand a dolphin, which hops toward a lateral edge before retiring.

## Check the package

```sh
cargo test --locked -p backmux-weather --features lab-fixtures
mkdir -p /tmp/weather-poses
BACKMUX_RIG_PNG=/tmp/weather-poses cargo test --locked -p backmux-weather --test distances
```

The [migration index](MIGRATION.md) lists the historical conformance tests.
Their optional lab graphs and trajectory palette oracle are excluded from
the console and exporter. The distance sheet uses engine samples before
terminal quantization. Its rows show fish, dolphin, gull, swallow, mallard,
octopus and aircraft. The three columns use depths 8, 2.5 and 0.55.
The flight and dolphin tests exercise the running solver with real rain,
support edits, updrafts, ice and drainage.
