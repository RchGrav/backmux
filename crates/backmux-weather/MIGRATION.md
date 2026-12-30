# Weather conformance tests

This list tracks 78 application tests from FluiTTY `4ce59bb9`. The first column gives each test name in Backmux. The second identifies additional engine tests at FluiTTY `8a053a35` when a separate primitive-level regression exists.

Run `cargo test --locked -p backmux-weather --features lab-fixtures` from the workspace root. Four suites covering live barriers, drifts, phase changes and retained output also run by default. The other ten suites and the historical reference executable require `lab-fixtures`. The reference code is compiled only for its own test executable. Historical scenes in `fluitty-effects` are available only with the lab feature. The console uses its production API.

## tests/rc2/reference/checks/environmental_transitions_e1.rs

Backmux runs [`reference/checks/environmental_transitions_e1.rs`](reference/checks/environmental_transitions_e1.rs).

| Original and external test | Additional engine coverage |
|---|---|
| `catalog_has_48_systems_24_transitions_and_zero_birds_or_crickets` | Application suite |
| `e1_history_test_15mm_swe_plus_3mm_rain_minus_2mm_melt_and_checkpoint` | Application suite |
| `sun_plus_rain_and_distant_rain_42deg_rainbow_with_zero_local_rain` | Application suite |
| `rain_ending_never_erases_surface_water_then_sun_glints_and_dries` | Application suite |
| `heavy_calm_rain_vs_light_windy_rain_independent_deflection` | Application suite |
| `dry_thunderstorm_thundersnow_and_non_flat_cloud_to_cloud_sheet_lightning` | Application suite |
| `ground_blizzard_from_old_stock_at_zero_fresh_precip_and_glaze_shaded_thaw` | Application suite |
| `cyclone_bands_eye_lull_and_wind_reversal` | Application suite |

## tests/rc2/reference/checks/packages.rs

Backmux runs [`reference/checks/packages.rs`](reference/checks/packages.rs).

| Original and external test | Additional engine coverage |
|---|---|
| `labels_neither_select_a_runtime_nor_duplicate_emission` | Application suite |

## tests/rc2/reference/checks/rc2_clock_pointer_v09.rs

Backmux runs [`reference/checks/rc2_clock_pointer_v09.rs`](reference/checks/rc2_clock_pointer_v09.rs).

| Original and external test | Additional engine coverage |
|---|---|
| `v09_per_step_rational_clock_64ms_matches_four_16ms_from_tick_20` | Application suite |
| `v09_pointer_sweeps_30_250_1000_hz_and_batched_catchup_converge_with_zero_extra_steps` | Application suite |
| `v09_turnback_interior_sweep_preserved_and_queue_overflow_protects_ownership` | Application suite |

## tests/rc2/reference/checks/rc2_env_v01_v09.rs

Backmux runs [`reference/checks/rc2_env_v01_v09.rs`](reference/checks/rc2_env_v01_v09.rs).

| Original and external test | Additional engine coverage |
|---|---|
| `v01_env_coupling_suppression_normalization_and_no_emit_snowman` | Application suite |
| `v01_generic_emit_to_thermal_plan_executes_identically_in_runtime_and_core` | Application suite |

## tests/rc2/reference/checks/rc2_snowman_stability_v11.rs

Backmux runs [`reference/checks/rc2_snowman_stability_v11.rs`](reference/checks/rc2_snowman_stability_v11.rs).

| Original and external test | Additional engine coverage |
|---|---|
| `blizzard_410_tick_snowman_keeps_unbroken_head_features_and_monotonic_head_age` | Application suite |
| `forced_two_tick_vertical_micro_bounce_preserves_features_and_reattaches_on_tick_three` | Application suite |
| `genuine_toppling_immediately_resets_head_features_and_scarf` | Application suite |
| `can_grab_at_is_read_only_on_sky_snow_and_balls` | Application suite |

## tests/rc2/reference/checks/snow_physics_s13.rs

Backmux runs [`reference/checks/snow_physics_s13.rs`](reference/checks/snow_physics_s13.rs).

| Original and external test | Additional engine coverage |
|---|---|
| `s13_1_surface_growth_probes` | Application suite |
| `s13_2_sweep_plow_and_curl_probes` | Application suite |
| `s13_3_spring_throw_and_floor_impact_thresholds` | Application suite |
| `appendix_b_snowman_head_scarf_and_base_tug` | Application suite |
| `ball_cap_bursts_oldest_on_thirteenth_body` | Application suite |
| `s3_2_severity_coefficients_and_continuous_bias_without_reset` | Application suite |

## tests/rc2/reference/checks/v11_basins.rs

Backmux runs [`reference/checks/v11_basins.rs`](reference/checks/v11_basins.rs).

| Original and external test | Additional engine coverage |
|---|---|
| `simultaneous_proposals_use_head_and_cannot_overdraw_a_donor` | Application suite |
| `only_explicit_connected_outlet_drains_then_breach_propagates` | Application suite |
| `frozen_drip_releases_once_and_replays_local_stock` | Application suite |
| `evaporation_is_independent_of_drainage` | Application suite |
| `precipitation_feeds_two_basins_and_one_live_ledge` | Application suite |
| `resize_in_flight_preserves_local_checkpoint_through_landing` | Application suite |

## tests/rc2/tests/e5_snow_decay_and_auto_cpu.rs

Backmux runs [`tests/e5_snow_decay_and_auto_cpu.rs`](tests/e5_snow_decay_and_auto_cpu.rs).

| Original and external test | Additional engine coverage |
|---|---|
| `e5_natural_snowfall_decay_curve_tall_viewport_quiescence_and_weather_survival` | tests/rc2/tests/e5_granular_decay_and_auto_cpu.rs e5_natural_granular_decay_curve_tall_viewport_quiescence_and_granular_survival |
| `e5_auto_policy_avoids_light_frame_worker_wakeups_on_paced_blizzard_and_tail` | tests/rc2/tests/e5_granular_decay_and_auto_cpu.rs e5_auto_policy_avoids_light_frame_worker_wakeups_on_paced_granular_and_tail |
| `e5_material_selective_plowing_leaves_unrelated_material_dormant_and_conserved` | tests/rc2/tests/e5_granular_decay_and_auto_cpu.rs e5_material_selective_plowing_leaves_unrelated_material_dormant_and_conserved |

## tests/rc2/tests/gate182.rs

Backmux runs [`tests/gate182.rs`](tests/gate182.rs).

| Original and external test | Additional engine coverage |
|---|---|
| `external_drain_cannot_spend_foundry_stock` | tests/rc2/tests/gate182.rs external_drain_cannot_spend_foundry_stock |
| `one_material_thaws_without_counting_or_spending_the_other` | tests/rc2/tests/gate182.rs one_material_thaws_without_counting_or_spending_the_other |
| `burst_moves_held_stock_to_bed_then_vapor` | tests/rc2/tests/gate182.rs burst_moves_held_stock_to_bed_then_vapor |
| `resize_preserves_stock_and_accepts_its_own_checkpoint` | tests/rc2/tests/gate182.rs resize_preserves_stock_and_accepts_its_own_checkpoint |
| `cancelled_mesh_is_reclaimed_and_survivor_tracks_solved_corners` | tests/rc2/tests/gate182.rs cancelled_mesh_is_reclaimed_and_survivor_tracks_solved_corners |
| `rolling_body_transforms_its_public_art` | tests/rc2/tests/gate182.rs rolling_body_transforms_its_public_art |
| `viewport_alone_moves_the_configured_outlet` | tests/rc2/tests/gate182.rs viewport_alone_moves_the_configured_outlet |
| `contact_islands_dispatch_on_the_world_scheduler` | tests/rc2/tests/gate182.rs contact_islands_dispatch_on_the_world_scheduler |

## tests/rc2/tests/live_barriers.rs

Backmux runs [`tests/live_barriers.rs`](tests/live_barriers.rs).

| Original and external test | Additional engine coverage |
|---|---|
| `report_legacy_and_host_roundtrip` | Application suite |
| `named_bar_and_plain_ink_stop_a_falling_body` | tests/rc2/tests/live_barriers.rs named_bar_and_plain_ink_stop_a_falling_body |

## tests/rc2/tests/live_drifts.rs

Backmux runs [`tests/live_drifts.rs`](tests/live_drifts.rs). In #233 the former
assertion that every space between words stayed blank would have required
the renderer to erase real snowfall. Occupied glyphs and unlit gaps still
match their sources. Each lit gap now requires backing canvas coverage,
and an isolated dot keeps the background obtained without that dot.
[`tests/snow_optics.rs`](tests/snow_optics.rs) exercises the North and Ridge
snowbank with the production package and an independent signed OKLab check.

| Original and external test | Additional engine coverage |
|---|---|
| `blizzard_live_edits_and_cold_landing_replay` | tests/rc2/tests/live_drifts.rs granular_live_edits_and_cold_landing_replay |
| `frozen_deposit_drops_once_on_live_clear_and_on_restore_without_support` | tests/rc2/tests/live_drifts.rs frozen_deposit_drops_once_on_live_clear_and_on_restore_without_support |
| `unbound_profile_alone_varies_with_exposure_and_wind` | tests/rc2/tests/live_drifts.rs unbound_profile_alone_varies_with_exposure_and_wind |
| `terminal_weather_sequence` | tests/rc2/tests/live_drifts.rs terminal_granular_sequence |

## tests/rc2/tests/perf_and_interactions_bm94.rs

Backmux runs [`tests/perf_and_interactions_bm94.rs`](tests/perf_and_interactions_bm94.rs).

| Original and external test | Additional engine coverage |
|---|---|
| `bm122_bitset_damage_and_single_flush_252x70_coalescing` | tests/rc2/tests/perf_and_interactions_bm94.rs bm122_bitset_damage_and_single_flush_252x70_coalescing |
| `bm123_100x30_top_label_cascading_eliminates_empty_vertical_corridor` | tests/rc2/tests/perf_and_interactions_bm94.rs bm123_100x30_top_label_cascading_eliminates_empty_vertical_corridor |
| `bm123_100x30_bottom_bar_ground_bounds_and_braille_snowman_contrast` | Application suite |
| `bm123_y_aware_grab_full_segment_hover_wakes_divider_deflection_and_scroll_lift` | tests/rc2/tests/perf_and_interactions_bm94.rs bm123_y_aware_grab_full_segment_hover_wakes_divider_deflection_and_scroll_lift |

## tests/rc2/tests/phase_surface.rs

Backmux runs [`tests/phase_surface.rs`](tests/phase_surface.rs).

| Original and external test | Additional engine coverage |
|---|---|
| `runoff_reaches_surface_and_resumes_through_drain` | tests/rc2/tests/phase_surface.rs runoff_reaches_surface_and_resumes_through_drain |
| `disconnected_material_graph_suppresses_output_without_removing_stock` | tests/rc2/tests/phase_surface.rs disconnected_material_graph_suppresses_output_without_removing_stock |
| `depth_resolves_lights_and_toggle_retires_paths_without_drying_the_basin` | Application suite |

## tests/rc2/tests/plan_runtime_b1_b3.rs

Backmux runs [`tests/plan_runtime_b1_b3.rs`](tests/plan_runtime_b1_b3.rs).

| Original and external test | Additional engine coverage |
|---|---|
| `b1_weather_memory_plan_executes_renders_braille_settles_on_text_wakes_and_sleeps` | tests/rc2/tests/plan_runtime_b1_b3.rs b1_transfer_plan_executes_renders_braille_settles_on_text_wakes_and_sleeps |
| `b3_living_type_plan_leases_swirls_preserves_concurrent_pty_edits_and_hands_off_to_none` | tests/rc2/tests/plan_runtime_b1_b3.rs b3_living_type_plan_leases_swirls_preserves_concurrent_pty_edits_and_hands_off_to_none |

## tests/rc2/tests/production.rs

Backmux runs [`tests/production.rs`](tests/production.rs).

| Original and external test | Additional engine coverage |
|---|---|
| `graph_packages_roundtrip_and_work_without_named_dispatch` | tests/rc2/tests/production.rs graph_packages_roundtrip_and_work_without_named_dispatch |
| `stack_and_controls_use_core_clock` | tests/rc2/tests/production.rs stack_and_controls_use_core_clock |
| `cold_live_source_releases_once_and_replays_through_landing` | tests/rc2/tests/production.rs cold_live_source_releases_once_and_replays_through_landing |
| `mixed_front_sleeps_and_support_removal_wakes_without_a_tick` | tests/rc2/tests/production.rs mixed_front_sleeps_and_support_removal_wakes_without_a_tick |

## crates/fluitty-host-adapter/tests/rc2_workloads_v14_demos.rs

Backmux runs [`tests/rc2_workloads_v14_demos.rs`](tests/rc2_workloads_v14_demos.rs).
The lab fixture sets the same 160 ms return interval on `ParticlesToText`
for the new Living Type graph as on the previous `GuideToTargets` operator.
The assertion that all leases have cleared after 12 ticks remains in place.

| Original and external test | Additional engine coverage |
|---|---|
| `v14_all_six_public_demos_match_across_1w_2w_nw_and_stage_wide_jitter` | crates/fluitty-host-adapter/tests/rc2_workloads_v14_demos.rs v14_all_six_public_demos_match_across_1w_2w_nw_and_stage_wide_jitter |
| `state_hash_distinguishes_physical_stone_stack_positions_and_matches_across_workers` | crates/fluitty-host-adapter/tests/rc2_workloads_v14_demos.rs state_hash_distinguishes_physical_stone_stack_positions_and_matches_across_workers |

## tests/rc2/tests/retained_120.rs

Backmux runs [`tests/retained_120.rs`](tests/retained_120.rs).

| Original and external test | Additional engine coverage |
|---|---|
| `interactive_retained_frame_uses_one_commit_without_standalone_raster` | tests/rc2/tests/retained_120.rs interactive_retained_frame_uses_one_commit_without_standalone_raster |

## tests/rc2/tests/t2_checkpoints_digests.rs

Backmux runs [`tests/t2_checkpoints_digests.rs`](tests/t2_checkpoints_digests.rs).

| Original and external test | Additional engine coverage |
|---|---|
| `t2_keyed_rng_package_digests_and_viewer_independent_simulation_digest` | tests/rc2/tests/t2_checkpoints_digests.rs t2_keyed_rng_package_digests_and_viewer_independent_simulation_digest |
| `t2_pre_and_post_boundary_checkpoints_reproduce_next_steps_bit_identically` | tests/rc2/tests/t2_checkpoints_digests.rs t2_pre_and_post_boundary_checkpoints_reproduce_next_steps_bit_identically |
| `t2_fluid_advect_basin_pour_changes_digest_and_restores_identical_multitick_trajectory` | tests/rc2/tests/t2_checkpoints_digests.rs t2_fluid_advect_basin_pour_changes_digest_and_restores_identical_multitick_trajectory |
| `t2_mesh_constraints_pins_and_topology_affect_simulation_digest_and_checkpoint` | tests/rc2/tests/t2_checkpoints_digests.rs t2_mesh_constraints_pins_and_topology_affect_simulation_digest_and_checkpoint |
| `t2_checkpoint_replays_owned_projectile_through_fracture_and_cancel` | tests/rc2/tests/t2_checkpoints_digests.rs t2_checkpoint_replays_owned_projectile_through_fracture_and_cancel |

## tests/rc2/tests/unified_env_stock_bm94.rs

Backmux runs [`tests/unified_env_stock_bm94.rs`](tests/unified_env_stock_bm94.rs).

| Original and external test | Additional engine coverage |
|---|---|
| `single_stock_no_duplicate_pool_emission_even_with_weather_memory_plan_installed` | tests/rc2/tests/unified_env_stock_bm94.rs single_stock_no_duplicate_pool_emission_even_with_transfer_plan_installed |
| `manual_20_to_500_percent_rate_scale_without_particle_reset` | tests/rc2/tests/unified_env_stock_bm94.rs manual_20_to_500_percent_rate_scale_without_particle_reset |
| `live_reversible_mixed_phase_and_unified_snowman_rolling_on_shared_terrain` | tests/rc2/tests/unified_env_stock_bm94.rs live_reversible_mixed_phase_and_unified_granular_rolling_on_shared_terrain |
| `repro_100x30_col70_snowman_plus_5s_blizzard_preserves_rows_22_28_face_scarf_arms_and_dense_air` | Application suite |

## tests/rc2/tests/visual_resume.rs

Backmux runs [`tests/visual_resume.rs`](tests/visual_resume.rs).

| Original and external test | Additional engine coverage |
|---|---|
| `immediate_and_next_frame_resume_with_live_text` | tests/rc2/tests/visual_resume.rs immediate_and_next_frame_resume_with_live_text |

## tests/rc2/tests/weather_snowman_glyphs.rs

Backmux runs [`tests/weather_snowman_glyphs.rs`](tests/weather_snowman_glyphs.rs).

| Original and external test | Additional engine coverage |
|---|---|
| `plan_boundary_rain_snow_blending_wind_and_rain_slot_reclamation` | Application suite |
| `visible_thermal_thaw_removes_parked_snow_grains_and_clears_canvas` | Application suite |
| `rolling_snowball_scoops_parked_snow_stacks_snowman_and_melts_on_thaw` | Application suite |
| `real_glyph_coverage_embedded_ascii_and_host_unifont_bitmaps` | Application suite |
| `blizzard_410_tick_composed_cells_preserve_snowman_nose_scarf_and_white_torso` | Application suite |
