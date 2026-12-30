//! `BM-126` single-stock environmental integration tests (`regal_fleet@DESKTOP-S529G96`
//! `630c9b8` finding): guarantees ONE unified stock for manual `20%–500%` rate scaling,
//! live reversible mixed phases, `spawn_snowman`, `throw_snowball`, and secondary-button
//! rolling/scooping on shared terrain and balls without duplicate `ParticlePool` emission.
use backmux_weather::weather_memory_plan;
use backmux_weather::EffectControls;
use backmux_weather::{EnvironmentReport, SnowSeverity};
use fluitty_host_adapter::{HostEngineSession, PointerGrabOutcome};
use fluitty_scene_api::{
    CellRecord, GlyphRef, ParamValue, PerformancePolicy, PlayableBounds, PointerPhase, ViewProfile,
    WorldConfig,
};

fn make_session(cols: u16, rows: u16) -> HostEngineSession {
    let profile = ViewProfile {
        cols,
        rows,
        endpoint_id: 126,
        epoch: 1,
        ..Default::default()
    };
    let config = WorldConfig {
        world_seed: 0x0126_0094,
        policy: PerformancePolicy::Auto,
        ..Default::default()
    };
    HostEngineSession::new(1, profile, config).expect("session")
}

#[test]
fn single_stock_no_duplicate_pool_emission_even_with_weather_memory_plan_installed() {
    let mut session = make_session(80, 24);
    let plan_id = session
        .install_plan(weather_memory_plan())
        .expect("install weather plan");
    session
        .set_plan_param(
            plan_id,
            "snow_emit",
            "rate_per_sec",
            ParamValue::Float(400.0),
        )
        .expect("high plan rate");

    // Activating EnvironmentReport claims single-stock ownership and suppresses duplicate
    // ParticlePool emission from weather_memory_plan.
    session.apply_environment_report(&EnvironmentReport {
        ambient_c: -3.0,
        snow_severity: SnowSeverity::Ordinary,
        wind_x: 0.2,
        ..Default::default()
    });
    for _ in 0..60 {
        session.step_ns(16_000_000);
    }

    let stock = session.environment_stock();
    assert_eq!(
        session.world().pool().total_particles(),
        stock.airborne_flakes + stock.airborne_raindrops,
        "shared_source must not add a second particle stream"
    );
    assert!(
        stock.airborne_flakes > 10 && stock.drift_mass > 1.0,
        "unified EnvironmentSim must own all snow flakes and terrain stock"
    );
}

#[test]
fn manual_20_to_500_percent_rate_scale_without_particle_reset() {
    let run_at_scale = |scale: f32| -> (usize, f64) {
        let mut s = make_session(80, 24);
        s.apply_environment_report(&EnvironmentReport {
            ambient_c: -3.0,
            snow_severity: SnowSeverity::Ordinary,
            precip_rate_scale: scale,
            wind_x: 0.1,
            ..Default::default()
        });
        for _ in 0..80 {
            s.step_ns(16_000_000);
        }
        let st = s.environment_stock();
        (st.airborne_flakes, st.drift_mass)
    };

    let (flakes_20, drift_20) = run_at_scale(0.2);
    let (flakes_100, drift_100) = run_at_scale(1.0);
    let (flakes_500, drift_500) = run_at_scale(5.0);

    assert!(
        flakes_20 > 0 && flakes_20 < flakes_100 && flakes_100 < flakes_500,
        "20%..500% manual rate must scale airborne flakes monotonically ({flakes_20} < {flakes_100} < {flakes_500})"
    );
    assert!(
        drift_20 > 0.0 && drift_20 < drift_100 && drift_100 < drift_500,
        "20%..500% manual rate must scale accumulated drift monotonically ({drift_20:.2} < {drift_100:.2} < {drift_500:.2})"
    );

    // Live adjustment via set_precip_rate_scale must preserve existing airborne flake positions.
    let mut live = make_session(80, 24);
    live.apply_environment_report(&EnvironmentReport {
        ambient_c: -2.0,
        snow_severity: SnowSeverity::Ordinary,
        precip_rate_scale: 1.0,
        ..Default::default()
    });
    for _ in 0..10 {
        live.step_ns(16_000_000);
    }
    let handle = live.world().material_state().tracers[0].handle;
    let position = |s: &HostEngineSession| {
        let pool = s.world().pool();
        let loc = pool.locate(handle).unwrap();
        let p = pool.page(loc.page).unwrap();
        (p.x[loc.lane], p.y[loc.lane])
    };
    let before_xy = position(&live);
    live.set_precip_rate_scale(2.5);
    assert!((live.precip_rate_scale() - 2.5).abs() < 1e-6);
    assert_eq!(
        position(&live),
        before_xy,
        "live rate scale change must not reset airborne flakes"
    );
}

#[test]
fn live_reversible_mixed_phase_and_unified_snowman_rolling_on_shared_terrain() {
    let mut session = make_session(80, 24);

    // 1. Pure snow builds shared terrain snowpack.
    let mut report = EnvironmentReport {
        ambient_c: -2.5,
        snow_severity: SnowSeverity::Heavy,
        mixed_rain_snow: 0.0,
        precip_rate_scale: 1.5,
        wind_x: 0.15,
        ..Default::default()
    };
    session.apply_environment_report(&report);
    for _ in 0..100 {
        session.step_ns(16_000_000);
    }
    let snow_only = session.environment_stock();
    assert!(snow_only.airborne_flakes > 0 && snow_only.drift_mass > 10.0);
    assert_eq!(snow_only.airborne_raindrops, 0);

    // 2. Shift smoothly to mixed phase (0.5): snow & rain coexist on the same terrain.
    report.mixed_rain_snow = 0.5;
    report.ambient_c = 0.5;
    session.apply_environment_report(&report);
    for _ in 0..45 {
        session.step_ns(16_000_000);
    }
    let mixed = session.environment_stock();
    assert!(
        mixed.airborne_flakes > 0 && mixed.airborne_raindrops > 0 && mixed.drift_mass > 5.0,
        "mixed phase must run both snow and rain on shared terrain"
    );

    // 3. Shift to pure rain (1.0): accumulates surface water without erasing snowpack immediately.
    report.mixed_rain_snow = 1.0;
    report.ambient_c = 1.5;
    session.apply_environment_report(&report);
    for _ in 0..90 {
        session.step_ns(16_000_000);
    }
    let rain_phase = session.environment_stock();
    assert!(rain_phase.surface_water_volume > 0.5 && rain_phase.drift_mass > 0.5);

    // 4. Reverse back to pure snow (0.0) at sub-zero temperature: snow resumes on retained terrain.
    report.mixed_rain_snow = 0.0;
    report.ambient_c = -3.0;
    session.apply_environment_report(&report);
    for _ in 0..60 {
        session.step_ns(16_000_000);
    }
    let back_to_snow = session.environment_stock();
    assert!(
        back_to_snow.airborne_flakes > 0 && back_to_snow.drift_mass > rain_phase.drift_mass,
        "reversing mixed phase back to snow must resume accumulating on shared terrain"
    );

    // 5. Unified spawn_snowman, throw_snowball, and secondary pointer operate on EnvironmentSim.
    let before_pool = session.world().pool().total_particles();
    let sm_id = session.spawn_snowman(0.5);
    assert!(sm_id > 0);
    assert_eq!(session.snowman_count(), 1);
    assert_eq!(session.environment_stock().snowman_count, 1);
    assert_eq!(
        session.world().pool().total_particles(),
        before_pool,
        "The assembled stack must not emit duplicate particle stock"
    );

    assert_eq!(session.snowball_count(), 3, "one three-body stack");
    let balls_before_grab = session.snowball_count();
    let floor_row = 23.0;
    assert_eq!(
        session.handle_pointer_event_timed(true, PointerPhase::Down, 12.0, floor_row, 1000),
        PointerGrabOutcome::ConsumedByEffect
    );
    for step in 1..=8 {
        session.handle_pointer_event_timed(
            true,
            PointerPhase::Drag,
            12.0 + (step as f32),
            floor_row,
            1000 + step * 16,
        );
        // RC2 §8 / V09: pointer reports never step physics inline; integrate at tick boundaries.
        session.step_ns(16_000_000);
    }
    session.handle_pointer_event_timed(true, PointerPhase::Up, 20.0, floor_row, 1144);
    session.step_ns(16_000_000);
    assert!(
        session.snowball_count() > balls_before_grab,
        "secondary-button grab/roll must create and roll a ball directly in unified EnvironmentSim stock"
    );

    let thrown_id = session.throw_snowball(10.0, 12.0, 14.0, 4.0, 45.0);
    assert!(thrown_id > 0);
    assert_eq!(
        session.snowball_count(),
        session.environment_stock().snowball_count
    );
}

#[test]
fn repro_100x30_col70_snowman_plus_5s_blizzard_preserves_rows_22_28_face_scarf_arms_and_dense_air()
{
    // Exact regal_fleet@DESKTOP-S529G96 100x30 native TUI reproducer (BM-127):
    // PlayableBounds(1, 29, 0, 100), snowman at col 70, 100% Blizzard, wind +0.85, -1.5C, 5s.
    let (cols, rows) = (100u16, 30u16);
    let mut session = make_session(cols, rows);
    session.set_ground_bounds(Some(PlayableBounds::new(1, 29, 0, cols)));

    // Enable unified EnvironmentSim (as host does on startup) -> Ctrl-Space e m (col 70) -> Ctrl-Space e b.
    session.apply_environment_report(&EnvironmentReport {
        ambient_c: -1.5,
        snow_severity: SnowSeverity::Off,
        ..Default::default()
    });
    session.spawn_snowman(0.70);
    assert_eq!(session.snowman_count(), 1);

    session.apply_environment_report(&EnvironmentReport {
        ambient_c: -1.5,
        snow_severity: SnowSeverity::Blizzard,
        precip_rate_scale: 1.0,
        wind_x: 0.85,
        cloud_cover: 0.85,
        ..Default::default()
    });
    for _ in 0..312 {
        session.step_ns(16_000_000);
    }
    session.flush_canvas();

    let base_cells = vec![CellRecord::default(); usize::from(rows) * usize::from(cols)];
    let composed = session.compose_cells(Some(1), rows, cols, &base_cells, &[], None);

    // 1. Snowman spans full 6+ rows (~rows 22..28) around col 70 with zero spill into row 29.
    let mut top_snowman_row = rows;
    let mut bot_snowman_row = 0u16;
    let mut saw_scarf = false;
    let mut scarf_center_rows = std::collections::BTreeSet::new();
    let mut white_torso_cells = 0usize;
    let mut red_torso_bleed_cells = 0usize;
    let mut saw_nose = false;
    let mut saw_left_arm = false;
    let mut saw_right_arm = false;
    let mut saw_eye_cutout = false;
    for r in 20..29u16 {
        for c in 63..=78u16 {
            let cell = composed[usize::from(r) * usize::from(cols) + usize::from(c)];
            let GlyphRef::Scalar(ch) = cell.glyph else {
                continue;
            };
            if !('\u{2801}'..='\u{28ff}').contains(&ch) {
                continue;
            }
            if (68..=72).contains(&c) && r >= 22 {
                top_snowman_row = top_snowman_row.min(r);
                bot_snowman_row = bot_snowman_row.max(r);
            }
            let [red, green, blue] = cell.fg.rgb;
            let is_red_scarf = red >= 190 && red > green.saturating_add(80) && green < 100;
            if is_red_scarf {
                saw_scarf = true;
                if (69..=71).contains(&c) {
                    scarf_center_rows.insert(r);
                    if r >= 25 {
                        red_torso_bleed_cells += 1;
                    }
                }
            }
            if (25..=28).contains(&r)
                && (69..=71).contains(&c)
                && blue >= 190
                && red.abs_diff(green) <= 25
            {
                white_torso_cells += 1;
            }
            if red >= 220 && green >= 100 && blue < 80 {
                saw_nose = true;
            }
            if red >= 150 && green >= 95 && red > blue.saturating_add(70) && red < 215 {
                if c < 70 {
                    saw_left_arm = true;
                } else if c > 70 {
                    saw_right_arm = true;
                }
            }
            if (22..=24).contains(&r) && (68..=72).contains(&c) && ch != '\u{28ff}' {
                saw_eye_cutout = true;
            }
        }
    }
    assert!(
        top_snowman_row <= 23 && bot_snowman_row == 28,
        "snowman must span rows 22/23..28, not narrow cone 25..28 (got {top_snowman_row}..={bot_snowman_row})"
    );
    assert!(saw_scarf, "crimson scarf must be visible during blizzard");
    assert!(
        scarf_center_rows.len() <= 1 && red_torso_bleed_cells == 0,
        "red scarf across center cols 69..=71 must stay confined to 1 neck row (rows={scarf_center_rows:?}, bleed={red_torso_bleed_cells})"
    );
    assert!(
        white_torso_cells >= 9,
        "center torso & base rows 25..=28 cols 69..=71 must stay snow-white (white_cells={white_torso_cells})"
    );
    assert!(
        saw_nose,
        "orange carrot nose must be visible during blizzard"
    );
    assert!(
        saw_left_arm && saw_right_arm,
        "both left and right bark twig arms must be visible during blizzard (L={saw_left_arm}, R={saw_right_arm})"
    );
    assert!(
        saw_eye_cutout,
        "negative-space coal-eye cutouts must stay open in head rows during blizzard"
    );

    // 2. Zero snow/snowman spill into row 29 (outside PlayableBounds(1, 29, 0, 100)).
    let row29_lit = (0..cols)
        .filter(|&c| {
            matches!(
                composed[29 * usize::from(cols) + usize::from(c)].glyph,
                GlyphRef::Scalar(ch) if ('\u{2801}'..='\u{28ff}').contains(&ch)
            )
        })
        .count();
    assert_eq!(
        row29_lit, 0,
        "PlayableBounds row_end=29 must leave row 29 untouched"
    );

    // 3. Airborne blizzard density in open sky (rows 2..21) must be visibly dense, not ~100 dots.
    let air_braille_cells = (2..21u16)
        .flat_map(|r| (0..cols).map(move |c| (r, c)))
        .filter(|&(r, c)| {
            matches!(
                composed[usize::from(r) * usize::from(cols) + usize::from(c)].glyph,
                GlyphRef::Scalar(ch) if ('\u{2801}'..='\u{28ff}').contains(&ch)
            )
        })
        .count();
    assert!(
        air_braille_cells >= 250 && session.environment_stock().airborne_flakes >= 400,
        "100x30 100% blizzard must have dense airborne snow (cells={air_braille_cells}, flakes={})",
        session.environment_stock().airborne_flakes
    );
}
