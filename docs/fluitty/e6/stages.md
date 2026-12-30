# FluiTTY RC2 Full-Path Stage Profiler & V13/V14 Scaling Report

- **Hardware / OS**: `linux` / `x86_64` (`available_parallelism = 32`)
- **Last Measured Sink Boundary**: `kernel_pipe_write_accept`
- **Steady-State Heap Allocation Counter**: `enabled (GlobalAlloc atomic counter)`
- **Seed / Warmup / Measured Frames**: `194` / `8` / `80`

## 1. Whole-Path 8-Stage Latency Breakdown (`p50 / p99` µs)

| Workload | Grid | SrcCommit | Sim | Extract | Layout | Raster | Compose | Encode | WriteAccept | Total (`p50 / p95 / p99 / worst` µs) | Drop 60Hz |
| :--- | :---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `W1a_empty_clean_tui_baseline` | `252x70` | 0.00/0.00 | 0.04/0.20 | 0.00/0.00 | 0.00/0.00 | 0.00/0.00 | 0.02/0.04 | 0.00/0.00 | 0.00/0.00 | **0.06 / 0.19 / 0.22 / 0.24** | 0 |
| `W1b_single_changed_glyph_inline` | `252x70` | 1.69/2.31 | 0.18/0.19 | 0.00/0.00 | 0.00/0.00 | 0.00/0.00 | 2.07/2.73 | 0.90/1.23 | 16.08/19.18 | **20.98 / 21.99 / 28.80 / 37.16** | 0 |
| `W2_252x70_four_pane_drag_and_typing` | `252x70` | 1.80/2.45 | 0.00/0.00 | 0.00/0.00 | 1.25/1.53 | 0.00/0.00 | 106.33/140.20 | 10.70/14.03 | 16.85/24.50 | **137.21 / 153.88 / 172.44 / 175.22** | 0 |
| `W3_v13_1m_sleepers_1_particle_1_glyph_quiesce` | `252x70` | 0.03/3.38 | 1.30/6.83 | 0.02/0.52 | 0.00/0.00 | 0.02/0.62 | 0.04/13.61 | 0.00/1.74 | 0.00/20.75 | **1.41 / 33.11 / 39.82 / 52.65** | 0 |
| `D1_weather_memory_blizzard_snowman_stone_stack_basin_1w` | `252x70` | 8.58/13.57 | 3200.24/4672.25 | 3567.10/6581.08 | 0.62/1.38 | 5434.69/8017.24 | 1115.67/1762.21 | 571.62/980.38 | 549.79/759.44 | **14517.32 / 18189.61 / 23075.68 / 23440.88** | 9 |
| `D1_weather_memory_blizzard_snowman_stone_stack_basin_32w` | `252x70` | 7.31/14.20 | 2844.84/5518.85 | 1118.65/1499.17 | 0.37/0.93 | 2850.11/5870.09 | 610.73/843.22 | 658.58/958.29 | 610.80/937.49 | **8803.49 / 11229.95 / 12276.12 / 13116.77** | 0 |
| `D2_living_type_showcase_mid_edit_handoff_1w` | `252x70` | 8.73/17.43 | 11878.13/13157.29 | 3361.88/4099.23 | 0.99/1.73 | 5165.73/5888.13 | 1083.60/1213.47 | 544.89/648.22 | 483.64/706.15 | **22642.95 / 23818.50 / 24196.77 / 27720.51** | 80 |
| `D2_living_type_showcase_mid_edit_handoff_32w` | `252x70` | 7.33/15.40 | 3629.71/7765.54 | 1116.01/1722.38 | 0.59/1.70 | 2771.41/6394.82 | 557.19/877.12 | 615.74/1046.05 | 569.17/1011.45 | **9258.34 / 13398.67 / 15963.77 / 16998.98** | 1 |
| `D3_dual_surface_drum_curved_uv_pick_1w` | `252x70` | 17.14/287.20 | 14800.67/16648.58 | 3338.49/3972.99 | 0.83/1.60 | 4858.73/5885.93 | 1149.51/1354.68 | 497.93/619.09 | 444.94/724.68 | **25190.57 / 27967.33 / 28462.85 / 28720.86** | 80 |
| `D3_dual_surface_drum_curved_uv_pick_32w` | `252x70` | 10.45/236.94 | 6923.19/7832.09 | 1046.34/1435.91 | 0.32/0.88 | 2590.89/4134.13 | 519.70/760.68 | 550.72/751.39 | 492.64/727.89 | **12160.02 / 13357.43 / 14671.81 / 15768.68** | 0 |
| `D4_destructible_sand_impact_fracture_bed_1w` | `252x70` | 6.97/15.83 | 12417.00/13689.37 | 3454.29/3692.19 | 0.61/1.28 | 4904.02/5417.04 | 1057.51/1222.96 | 520.64/844.05 | 428.95/714.02 | **22895.16 / 23966.36 / 24526.80 / 76660.82** | 80 |
| `D4_destructible_sand_impact_fracture_bed_32w` | `252x70` | 5.29/7.37 | 3411.75/3813.22 | 1016.08/1355.74 | 0.26/0.75 | 2480.64/3422.38 | 541.74/777.19 | 577.10/920.60 | 484.11/695.32 | **8489.34 / 9704.14 / 10358.18 / 55262.04** | 1 |
| `D5_bytecode_transitions_burn_crt_decrypt_melt_1w` | `252x70` | 8.02/17.10 | 13293.32/17076.75 | 3201.73/3665.31 | 0.95/1.84 | 4600.47/5470.40 | 1091.43/1565.49 | 475.46/702.00 | 383.47/632.83 | **23241.11 / 27030.83 / 28199.82 / 28409.11** | 80 |
| `D5_bytecode_transitions_burn_crt_decrypt_melt_32w` | `252x70` | 6.07/10.88 | 6201.19/7891.51 | 977.69/1302.27 | 0.48/1.23 | 2471.19/3205.41 | 567.50/767.46 | 582.30/803.72 | 478.85/608.49 | **11355.79 / 12530.61 / 13280.73 / 15651.30** | 0 |
| `D6_orbital_loom_and_wave_fields_1w` | `252x70` | 10.15/22.78 | 13440.78/15956.32 | 3337.55/4159.71 | 0.74/3.88 | 4903.38/7805.88 | 1026.20/1385.78 | 497.81/711.84 | 450.99/672.17 | **23742.60 / 28105.00 / 29882.86 / 30188.16** | 80 |
| `D6_orbital_loom_and_wave_fields_32w` | `252x70` | 7.34/11.57 | 6262.61/7607.52 | 1130.50/1473.79 | 0.41/1.01 | 2613.71/4056.18 | 512.93/841.86 | 621.09/855.72 | 519.30/710.18 | **11653.32 / 13325.94 / 13892.94 / 16487.24** | 0 |

## 2. Structural Work, V13 Sleeper Isolation & Steady-State Heap Allocations

| Workload | Touched Rows | Dirty Tiles | Max Dirty Cells/f | Max Braille Inspected | Max Sleeper Visits | Max Unchanged Scanned | Jobs / Inline | Steady Allocs (cnt / B) | Wire Bytes | Quiescent |
| :--- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | :---: |
| `W1a_empty_clean_tui_baseline` | 0 | 0 | 0 | **0** | **0** | **0** | 0 / 0 | 0 / 0 B | 0 | true |
| `W1b_single_changed_glyph_inline` | 80 | 80 | 1 | **0** | **0** | **0** | 0 / 160 | 960 / 1185120 B | 4431 | true |
| `W2_252x70_four_pane_drag_and_typing` | 1214 | 6264 | 585 | **0** | **0** | **0** | 0 / 160 | 9872 / 2491008 B | 104677 | true |
| `W3_v13_1m_sleepers_1_particle_1_glyph_quiesce` | 37 | 41 | 4 | **1** | **0** | **0** | 0 / 154 | 412 / 460894 B | 2278 | true |
| `D1_weather_memory_blizzard_snowman_stone_stack_basin_1w` | 5600 | 229154 | 17599 | **17538** | **0** | **0** | 0 / 458 | 36200 / 6539899 B | 31831580 | true |
| `D1_weather_memory_blizzard_snowman_stone_stack_basin_32w` | 5600 | 229154 | 17599 | **17538** | **0** | **0** | 800 / 58 | 40470 / 29252579 B | 31831580 | true |
| `D2_living_type_showcase_mid_edit_handoff_1w` | 5519 | 224705 | 17510 | **17316** | **0** | **0** | 0 / 400 | 10743 / 11064600 B | 30240087 | true |
| `D2_living_type_showcase_mid_edit_handoff_32w` | 5519 | 224705 | 17510 | **17316** | **0** | **0** | 800 / 0 | 16730 / 14993040 B | 30240087 | true |
| `D3_dual_surface_drum_curved_uv_pick_1w` | 5504 | 216932 | 17366 | **17170** | **0** | **0** | 0 / 480 | 15605 / 57160318 B | 27648441 | true |
| `D3_dual_surface_drum_curved_uv_pick_32w` | 5504 | 216932 | 17366 | **17170** | **0** | **0** | 880 / 0 | 21491 / 44817042 B | 27648441 | true |
| `D4_destructible_sand_impact_fracture_bed_1w` | 5528 | 224620 | 17451 | **17190** | **0** | **0** | 0 / 401 | 12787 / 37948473 B | 30085056 | true |
| `D4_destructible_sand_impact_fracture_bed_32w` | 5528 | 224620 | 17451 | **17190** | **0** | **0** | 803 / 0 | 18963 / 47680945 B | 30085056 | true |
| `D5_bytecode_transitions_burn_crt_decrypt_melt_1w` | 5529 | 212738 | 17572 | **17437** | **0** | **0** | 0 / 400 | 12956 / 32335300 B | 26357974 | true |
| `D5_bytecode_transitions_burn_crt_decrypt_melt_32w` | 5529 | 212738 | 17572 | **17437** | **0** | **0** | 1108 / 0 | 35486 / 51928004 B | 26357974 | true |
| `D6_orbital_loom_and_wave_fields_1w` | 5571 | 217798 | 17367 | **17249** | **0** | **0** | 0 / 480 | 19732 / 50611664 B | 27943035 | true |
| `D6_orbital_loom_and_wave_fields_32w` | 5571 | 217798 | 17367 | **17249** | **0** | **0** | 880 / 0 | 22641 / 38956600 B | 27943035 | true |

## 3. Input-to-Visible & Settled-Pose Latency + Inline Crossover

- **Single-Glyph `FluittyScheduler` Inline Bypass vs Pool `install()` Dispatch (`252x70`)**: inline `p50 = 20.98 µs` (`p99 = 28.80 µs`) vs worker dispatch `p50 = 58.76 µs` (`p99 = 86.97 µs`) -> **2.80x faster inline** (`inline_faster = true`)

| Workload | Input -> First Visible (`p50 / p95 / p99 / worst` µs) | Input -> Settled Pose (`p50 / p99 / worst` µs) | PTY Resizes |
| :--- | ---: | ---: | ---: |
| `W1b_single_changed_glyph_inline` | 21.12 / 22.13 / 28.95 / 37.35 | — (continuous) | 0 |
| `W2_252x70_four_pane_drag_and_typing` | 137.57 / 157.08 / 175.22 / 175.46 | 3072.41 / 3156.10 / 3156.10 (n=5) | 0 |
| `W3_v13_1m_sleepers_1_particle_1_glyph_quiesce` | 29.17 / 52.65 / 65.76 / 65.76 | 3541.46 / 3541.46 / 3541.46 (n=1) | 0 |
| `D1_weather_memory_blizzard_snowman_stone_stack_basin_1w` | 14518.38 / 18190.85 / 23076.74 / 23441.56 | — (continuous) | 0 |
| `D1_weather_memory_blizzard_snowman_stone_stack_basin_32w` | 8879.41 / 11321.95 / 12357.04 / 13202.57 | — (continuous) | 0 |
| `D2_living_type_showcase_mid_edit_handoff_1w` | 22648.55 / 23819.23 / 24197.69 / 27721.35 | 1960993.95 / 1960993.95 / 1960993.95 (n=1) | 0 |
| `D2_living_type_showcase_mid_edit_handoff_32w` | 9346.02 / 13490.56 / 16049.48 / 17073.11 | 856198.08 / 856198.08 / 856198.08 (n=1) | 0 |
| `D3_dual_surface_drum_curved_uv_pick_1w` | 25191.22 / 27968.40 / 28463.88 / 28721.81 | — (continuous) | 0 |
| `D3_dual_surface_drum_curved_uv_pick_32w` | 12235.86 / 13444.53 / 14742.87 / 15840.35 | — (continuous) | 0 |
| `D4_destructible_sand_impact_fracture_bed_1w` | 22896.25 / 23967.09 / 24528.01 / 76661.42 | — (continuous) | 0 |
| `D4_destructible_sand_impact_fracture_bed_32w` | 8604.27 / 9770.22 / 10424.30 / 55339.56 | — (continuous) | 0 |
| `D5_bytecode_transitions_burn_crt_decrypt_melt_1w` | 23352.85 / 27223.50 / 28323.65 / 28409.68 | 2028772.03 / 2028772.03 / 2028772.03 (n=1) | 0 |
| `D5_bytecode_transitions_burn_crt_decrypt_melt_32w` | 11440.63 / 12611.21 / 13359.50 / 15739.71 | 973887.65 / 973887.65 / 973887.65 (n=1) | 0 |
| `D6_orbital_loom_and_wave_fields_1w` | 23743.51 / 28105.69 / 29884.13 / 30189.38 | — (continuous) | 0 |
| `D6_orbital_loom_and_wave_fields_32w` | 11742.80 / 13437.56 / 13971.94 / 16577.96 | — (continuous) | 0 |

## 4. V14 Parallel Worker Scaling & Schedule-Jitter Determinism (Rolling All-Frames Digest)

| Demonstration Workload | Workers | Wall (ms) | Whole-Path Speedup | Parallel-Stages `p50` Speedup | Sim `p50` Speedup | Variability | Exclusive Worker Slice (ms) | Frame `p99` (µs) | Input `p99` (µs) | Verified Frames | Rolling All-Frames Digest | Exact Match |
| :--- | :---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | :---: | :---: |
| `D1_weather_memory_blizzard_snowman_stone_stack_basin` | `1w (serial)` | 1190.18 | **1.00x** | **1.00x** | **1.00x** | 12.72% | 0.00 | 23075.68 | 23076.74 | 88 | `0xba03f2cb7f924cb1` | **true** |
| `D1_weather_memory_blizzard_snowman_stone_stack_basin` | `2w` | 690.77 | **1.72x** | **1.79x** | **1.59x** | 9.82% | 1137.62 | 11640.45 | 11675.97 | 88 | `0xba03f2cb7f924cb1` | **true** |
| `D1_weather_memory_blizzard_snowman_stone_stack_basin` | `32w (avail=32)` | 720.77 | **1.65x** | **1.72x** | **1.12x** | 117.55% | 2219.37 | 12276.12 | 12357.04 | 88 | `0xba03f2cb7f924cb1` | **true** |
| `D1_weather_memory_blizzard_snowman_stone_stack_basin` | `32w+jitter` | 947.73 | **1.26x** | **1.72x** | **1.11x** | 16.27% | 2327.60 | 55442.44 | 59329.28 | 88 | `0xba03f2cb7f924cb1` | **true** |
| `D2_living_type_showcase_mid_edit_handoff` | `1w (serial)` | 1819.30 | **1.00x** | **1.00x** | **1.00x** | 5.75% | 0.00 | 24196.77 | 24197.69 | 88 | `0xd09fdc5532cf2797` | **true** |
| `D2_living_type_showcase_mid_edit_handoff` | `2w` | 1237.62 | **1.47x** | **1.64x** | **1.67x** | 0.67% | 2068.69 | 30811.93 | 30859.40 | 88 | `0xd09fdc5532cf2797` | **true** |
| `D2_living_type_showcase_mid_edit_handoff` | `32w (avail=32)` | 794.76 | **2.29x** | **2.54x** | **3.27x** | 12.69% | 3218.20 | 15963.77 | 16049.48 | 88 | `0xd09fdc5532cf2797` | **true** |
| `D2_living_type_showcase_mid_edit_handoff` | `32w+jitter` | 815.68 | **2.23x** | **2.47x** | **3.18x** | 0.53% | 3365.55 | 16214.40 | 16307.38 | 88 | `0xd09fdc5532cf2797` | **true** |
| `D3_dual_surface_drum_curved_uv_pick` | `1w (serial)` | 2039.16 | **1.00x** | **1.00x** | **1.00x** | 2.06% | 0.00 | 28462.85 | 28463.88 | 88 | `0x0dfa216badc49e37` | **true** |
| `D3_dual_surface_drum_curved_uv_pick` | `2w` | 1271.83 | **1.60x** | **1.62x** | **1.56x** | 0.04% | 1972.53 | 17566.30 | 17613.66 | 88 | `0x0dfa216badc49e37` | **true** |
| `D3_dual_surface_drum_curved_uv_pick` | `32w (avail=32)` | 980.65 | **2.08x** | **2.12x** | **2.14x** | 0.75% | 2861.35 | 14671.81 | 14742.87 | 88 | `0x0dfa216badc49e37` | **true** |
| `D3_dual_surface_drum_curved_uv_pick` | `32w+jitter` | 970.01 | **2.10x** | **2.15x** | **2.14x** | 0.56% | 2849.02 | 13770.51 | 13841.66 | 88 | `0x0dfa216badc49e37` | **true** |
| `D4_destructible_sand_impact_fracture_bed` | `1w (serial)` | 1885.51 | **1.00x** | **1.00x** | **1.00x** | 0.54% | 0.00 | 24526.80 | 24528.01 | 88 | `0x12db32eebc748bb3` | **true** |
| `D4_destructible_sand_impact_fracture_bed` | `2w` | 1097.90 | **1.72x** | **1.78x** | **1.75x** | 1.60% | 1893.77 | 14702.45 | 14743.19 | 88 | `0x12db32eebc748bb3` | **true** |
| `D4_destructible_sand_impact_fracture_bed` | `32w (avail=32)` | 725.44 | **2.60x** | **2.78x** | **3.64x** | 2.32% | 2926.81 | 10358.18 | 10424.30 | 88 | `0x12db32eebc748bb3` | **true** |
| `D4_destructible_sand_impact_fracture_bed` | `32w+jitter` | 755.87 | **2.49x** | **2.72x** | **3.51x** | 1.13% | 3097.69 | 13029.26 | 13106.81 | 88 | `0x12db32eebc748bb3` | **true** |
| `D5_bytecode_transitions_burn_crt_decrypt_melt` | `1w (serial)` | 1839.66 | **1.00x** | **1.00x** | **1.00x** | 0.36% | 0.00 | 28199.82 | 28323.65 | 88 | `0xfec177b62412061f` | **true** |
| `D5_bytecode_transitions_burn_crt_decrypt_melt` | `2w` | 1062.80 | **1.73x** | **1.76x** | **1.71x** | 2.26% | 1712.82 | 15741.48 | 15778.19 | 88 | `0xfec177b62412061f` | **true** |
| `D5_bytecode_transitions_burn_crt_decrypt_melt` | `32w (avail=32)` | 900.43 | **2.04x** | **2.10x** | **2.14x** | 4.30% | 2686.08 | 13280.73 | 13359.50 | 88 | `0xfec177b62412061f` | **true** |
| `D5_bytecode_transitions_burn_crt_decrypt_melt` | `32w+jitter` | 885.17 | **2.08x** | **2.16x** | **2.17x** | 1.54% | 2670.69 | 13953.21 | 13991.47 | 88 | `0xfec177b62412061f` | **true** |
| `D6_orbital_loom_and_wave_fields` | `1w (serial)` | 1933.90 | **1.00x** | **1.00x** | **1.00x** | 0.77% | 0.00 | 29882.86 | 29884.13 | 88 | `0x3e850511b8901877` | **true** |
| `D6_orbital_loom_and_wave_fields` | `2w` | 1632.85 | **1.18x** | **1.14x** | **1.11x** | 0.85% | 2571.22 | 24610.39 | 24666.21 | 88 | `0x3e850511b8901877` | **true** |
| `D6_orbital_loom_and_wave_fields` | `32w (avail=32)` | 944.42 | **2.05x** | **2.08x** | **2.15x** | 13.57% | 3107.77 | 13892.94 | 13971.94 | 88 | `0x3e850511b8901877` | **true** |
| `D6_orbital_loom_and_wave_fields` | `32w+jitter` | 898.41 | **2.15x** | **2.17x** | **2.20x** | 4.59% | 2883.34 | 13026.34 | 13104.77 | 88 | `0x3e850511b8901877` | **true** |
