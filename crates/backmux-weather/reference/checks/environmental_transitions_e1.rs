//! Persistent environmental world & 24-transition acceptance tests (`BM-124`,
//! `weathersim.md` §7–§11, `Environmental-State-and-Backmux-Snow.md` Parts I–III, §D3, §E/E1).
use crate::EngineWorld;
use backmux_weather::{
    environmental_system_catalog, environmental_transition_catalog, EnvImpulse, EnvironmentReport,
    FrontKind, PatchFluxStep, SnowSeverity, SurfacePatchLedger,
};
use fluitty_scene_api::{CellBgTint, PlayableBounds, WorldConfig};
use std::collections::BTreeSet;

fn make_world(cols: u16, rows: u16) -> EngineWorld {
    let mut world = EngineWorld::new(WorldConfig {
        world_seed: 2026_1228,
        ..Default::default()
    });
    world.set_viewport(cols, rows);
    world.set_ground_bounds(PlayableBounds::for_viewport(cols, rows));
    world
}

#[test]
fn catalog_has_48_systems_24_transitions_and_zero_birds_or_crickets() {
    let systems = environmental_system_catalog();
    let transitions = environmental_transition_catalog();
    assert_eq!(systems.len(), 48);
    assert_eq!(transitions.len(), 24);
    for (i, sys) in systems.iter().enumerate() {
        assert_eq!(sys.id as usize, i + 1);
        let lower = sys.name.to_ascii_lowercase();
        assert!(
            !lower.contains("bird") && !lower.contains("cricket"),
            "ambient wildlife forbidden in FluiTTY: {}",
            sys.name
        );
    }
    for (i, tr) in transitions.iter().enumerate() {
        assert_eq!(tr.id as usize, i + 1);
        assert!(!tr.systems.is_empty());
    }
}

#[test]
fn e1_history_test_15mm_swe_plus_3mm_rain_minus_2mm_melt_and_checkpoint() {
    // Path A (snow history): 15 mm SWE + 3 mm rain - 2 mm melt, retention = 3.0 mm
    // -> 13 mm SWE snow, 3 mm liquid stored, 2 mm runoff.
    let mut path_a = SurfacePatchLedger::with_initial(15.0, 0.0, 0.0);
    let runoff_a = path_a.advance(PatchFluxStep {
        rain_mm: 3.0,
        snow_melt_mm: 2.0,
        retention_capacity_mm: 3.0,
        ..Default::default()
    });
    assert!((path_a.swe_mm - 13.0).abs() < 1e-9);
    assert!((path_a.liquid_mm - 3.0).abs() < 1e-9);
    assert!((runoff_a - 2.0).abs() < 1e-9);
    assert!((path_a.cumulative_runoff_mm - 2.0).abs() < 1e-9);
    assert!(path_a.verify_mass_balance());

    // Path B (dry history): same 3 mm rain on bare ground -> 0 mm SWE, 3 mm liquid, 0 mm runoff.
    let mut path_b = SurfacePatchLedger::with_initial(0.0, 0.0, 0.0);
    let runoff_b = path_b.advance(PatchFluxStep {
        rain_mm: 3.0,
        retention_capacity_mm: 3.0,
        ..Default::default()
    });
    assert!((path_b.swe_mm - 0.0).abs() < 1e-9);
    assert!((path_b.liquid_mm - 3.0).abs() < 1e-9);
    assert!((runoff_b - 0.0).abs() < 1e-9);
    assert!(path_b.verify_mass_balance());
    assert!(
        path_a.swe_mm > path_b.swe_mm && path_a.cumulative_runoff_mm > path_b.cumulative_runoff_mm,
        "identical current forcing must yield distinct histories"
    );

    // Checkpoint/restore on EngineWorld preserves snow & hydrology stock faithfully.
    let mut world = make_world(80, 24);
    world.apply_environment_report(&EnvironmentReport {
        ambient_c: -3.0,
        snow_severity: SnowSeverity::Heavy,
        ..Default::default()
    });
    for _ in 0..90 {
        world.step_ns(16_000_000);
    }
    let cp = world.checkpoint_environment();
    assert!(cp.drift_fill > 0.0);

    let mut restored = make_world(80, 24);
    restored.restore_environment(&cp);
    assert!((restored.checkpoint_environment().drift_fill - cp.drift_fill).abs() < 1e-6);
    assert_eq!(restored.environment_stock().patch_ledger, cp.patch_ledger);
}

#[test]
fn sun_plus_rain_and_distant_rain_42deg_rainbow_with_zero_local_rain() {
    let mut world = make_world(100, 30);
    // Sun + distant shower with ZERO local rain must produce a 42-degree rainbow.
    world.apply_environment_report(&EnvironmentReport {
        solar_arc: 0.22,
        daylight: 0.95,
        sunlight_override: Some(0.9),
        cloud_cover: 0.35,
        rain_flux: 0.0,
        distant_rain_flux: 0.75,
        ambient_c: 14.0,
        ..Default::default()
    });
    for _ in 0..40 {
        world.step_ns(16_000_000);
    }
    assert!(
        world.env_sim().atmos.rainbow_intensity > 0.2,
        "sun + distant rain with zero local rain must generate rainbow"
    );
    assert_eq!(world.environment_stock().airborne_raindrops, 0);

    let mut tints: Vec<CellBgTint> = Vec::new();
    world.collect_cell_bg_tints(&mut tints);
    assert!(!tints.is_empty(), "atmospheric sky/rainbow tints expected");

    // Simultaneous sun + local rain (sunshower) coexists cleanly.
    world.apply_environment_report(&EnvironmentReport {
        solar_arc: 0.22,
        daylight: 0.95,
        sunlight_override: Some(0.85),
        cloud_cover: 0.4,
        rain_flux: 0.55,
        distant_rain_flux: 0.0,
        ambient_c: 15.0,
        ..Default::default()
    });
    for _ in 0..45 {
        world.step_ns(16_000_000);
    }
    assert!(world.environment_stock().airborne_raindrops > 0);
    assert!(world.env_sim().atmos.rainbow_intensity > 0.15);
}

#[test]
fn rain_ending_never_erases_surface_water_then_sun_glints_and_dries() {
    let mut world = make_world(80, 24);
    world.apply_environment_report(&EnvironmentReport {
        ambient_c: 12.0,
        cloud_cover: 0.85,
        rain_flux: 0.85,
        wind_x: 0.25,
        ..Default::default()
    });
    for _ in 0..160 {
        world.step_ns(16_000_000);
    }
    let water_during = world.environment_stock().surface_water_volume;
    assert!(water_during > 1.0, "rain must accumulate surface water");

    // Stop rain immediately (rain_flux = 0.0): existing puddles MUST NOT vanish!
    world.apply_environment_report(&EnvironmentReport {
        ambient_c: 16.0,
        daylight: 1.0,
        sunlight_override: Some(0.95),
        cloud_cover: 0.1,
        rain_flux: 0.0,
        drain_open: false,
        ..Default::default()
    });
    world.step_ns(16_000_000);
    let water_after_stop = world.environment_stock().surface_water_volume;
    assert!(
        water_after_stop > water_during * 0.8,
        "stopping rain must not erase standing water ({water_during} -> {water_after_stop})"
    );

    // Let already-airborne raindrops finish landing (no erasure), then verify sun slowly dries.
    for _ in 0..400 {
        world.step_ns(16_000_000);
        if world.environment_stock().airborne_raindrops == 0
            && world.environment_stock().retained_bead_volume < 0.05
        {
            break;
        }
    }
    assert_eq!(world.environment_stock().airborne_raindrops, 0);
    let water_after_landing = world.environment_stock().surface_water_volume;
    assert!(water_after_landing >= water_during);
    for _ in 0..240 {
        world.step_ns(16_000_000);
    }
    let water_after_sun = world.environment_stock().surface_water_volume;
    assert!(
        water_after_sun < water_after_landing,
        "sunlight must gradually dry surface water ({water_after_landing} -> {water_after_sun})"
    );
}

#[test]
fn heavy_calm_rain_vs_light_windy_rain_independent_deflection() {
    let mut calm_heavy = make_world(80, 24);
    calm_heavy.apply_environment_report(&EnvironmentReport {
        ambient_c: 10.0,
        rain_flux: 0.90,
        wind_x: 0.0,
        ..Default::default()
    });
    let mut windy_light = make_world(80, 24);
    windy_light.apply_environment_report(&EnvironmentReport {
        ambient_c: 10.0,
        rain_flux: 0.20,
        wind_x: 1.25,
        ..Default::default()
    });
    for _ in 0..50 {
        calm_heavy.step_ns(16_000_000);
        windy_light.step_ns(16_000_000);
    }
    let avg_vx = |w: &EngineWorld| -> f32 {
        let drops = &w.env_sim().hydro.drops;
        assert!(!drops.is_empty());
        drops.iter().map(|d| d.vx.abs()).sum::<f32>() / (drops.len() as f32)
    };
    assert!(
        calm_heavy.env_sim().hydro.drops.len() > windy_light.env_sim().hydro.drops.len(),
        "heavy calm rain must have more drops than light windy rain"
    );
    assert!(
        avg_vx(&windy_light) > avg_vx(&calm_heavy) + 0.5,
        "light windy rain must deflect much harder than heavy calm rain"
    );
}

#[test]
fn dry_thunderstorm_thundersnow_and_non_flat_cloud_to_cloud_sheet_lightning() {
    let mut world = make_world(100, 30);
    // Dry thunderstorm: thunder_intensity > 0 with ZERO rain and ZERO snow.
    world.apply_environment_report(&EnvironmentReport {
        ambient_c: 26.0,
        cloud_cover: 0.75,
        rain_flux: 0.0,
        snow_severity: SnowSeverity::Off,
        thunder_intensity: 0.9,
        ..Default::default()
    });
    world.apply_env_impulse(EnvImpulse::LightningStrike {
        sheet_cloud_to_cloud: Some(true),
    });
    let stock = world.environment_stock();
    assert_eq!(stock.airborne_raindrops, 0);
    assert_eq!(stock.airborne_flakes, 0);
    assert!(stock.cloud_to_cloud_sheet);
    assert!(stock.active_lightning_segments >= 8);

    // Verify cloud-to-cloud sheet lightning does NOT clip to a flat horizontal band!
    let mut ys: Vec<f32> = Vec::new();
    let mut distinct_rows: BTreeSet<i32> = BTreeSet::new();
    for seg in &world.env_sim().hydro.bolt_segments {
        ys.push(seg.y0);
        ys.push(seg.y1);
        distinct_rows.insert((seg.y0 / 4.0).floor() as i32);
        distinct_rows.insert((seg.y1 / 4.0).floor() as i32);
    }
    let y_min = ys.iter().copied().fold(f32::INFINITY, f32::min);
    let y_max = ys.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    assert!(
        y_max - y_min >= 8.0 && distinct_rows.len() >= 3,
        "cloud-to-cloud sheet lightning must span curved vertical depth, not clip to a flat band (span={:.2}, rows={})",
        y_max - y_min,
        distinct_rows.len()
    );

    // Thundersnow: active snow + lightning simultaneously.
    world.apply_environment_report(&EnvironmentReport {
        ambient_c: -4.0,
        cloud_cover: 0.9,
        snow_severity: SnowSeverity::Blizzard,
        thunder_intensity: 0.85,
        lightning_strike_seq: 1,
        ..Default::default()
    });
    for _ in 0..10 {
        world.step_ns(16_000_000);
    }
    let ts_stock = world.environment_stock();
    assert!(ts_stock.airborne_flakes > 0);
    assert!(ts_stock.active_lightning_segments > 0);
}

#[test]
fn ground_blizzard_from_old_stock_at_zero_fresh_precip_and_glaze_shaded_thaw() {
    let mut world = make_world(80, 24);
    // 1. Build substantial snowpack across both shaded and exposed halves.
    world.apply_environment_report(&EnvironmentReport {
        ambient_c: -4.0,
        snow_severity: SnowSeverity::Heavy,
        wind_x: 0.1,
        ..Default::default()
    });
    for _ in 0..360 {
        world.step_ns(16_000_000);
    }
    assert!(world.environment_stock().drift_mass > 50.0);

    // 2. Ground blizzard: SnowSeverity::Off (ZERO fresh snowfall) + strong wind lifts old stock!
    world.apply_environment_report(&EnvironmentReport {
        ambient_c: -6.0,
        snow_severity: SnowSeverity::Off,
        wind_x: 1.2,
        ..Default::default()
    });
    let mut saw_saltation_powder = false;
    for _ in 0..80 {
        world.step_ns(16_000_000);
        if world.environment_stock().airborne_powder_and_spray > 0 {
            saw_saltation_powder = true;
            break;
        }
    }
    assert!(
        saw_saltation_powder,
        "strong wind over existing snowpack with SnowSeverity::Off must lift saltation powder"
    );

    // 3. Freezing rain builds glaze ice.
    world.apply_environment_report(&EnvironmentReport {
        ambient_c: -1.5,
        snow_severity: SnowSeverity::Off,
        rain_flux: 0.7,
        freezing_rain_mix: 1.0,
        wind_x: 0.2,
        ..Default::default()
    });
    for _ in 0..120 {
        world.step_ns(16_000_000);
    }
    assert!(world.environment_stock().glaze_ice_mass > 0.1);

    // 4. Thaw with shaded_fraction = 0.4 retains deeper snow in shaded left side than exposed right.
    world.apply_environment_report(&EnvironmentReport {
        ambient_c: 4.5,
        daylight: 1.0,
        sunlight_override: Some(0.9),
        rain_flux: 0.0,
        freezing_rain_mix: 0.0,
        shaded_fraction: 0.4,
        ..Default::default()
    });
    for _ in 0..60 {
        world.step_ns(16_000_000);
    }
    let drift = &world.snow_ref().drift.depth;
    let shaded_col = drift.len() / 6;
    let exposed_col = drift.len() * 5 / 6;
    assert!(
        drift[shaded_col] > drift[exposed_col],
        "shaded snow patches must survive thaw longer than exposed snow ({} vs {})",
        drift[shaded_col],
        drift[exposed_col]
    );
}

#[test]
fn cyclone_bands_eye_lull_and_wind_reversal() {
    let mut world = make_world(80, 24);
    let mut sample_wind = |progress: f32| -> f32 {
        world.apply_environment_report(&EnvironmentReport {
            ambient_c: 14.0,
            front_kind: FrontKind::CycloneBand,
            front_progress: progress,
            wind_x: 1.0,
            cloud_cover: 0.85,
            ..Default::default()
        });
        world.step_ns(16_000_000);
        world.env_sim().atmos.effective_wind_x
    };
    let w_front_wall = sample_wind(0.25);
    let w_eye_lull = sample_wind(0.50);
    let w_back_wall = sample_wind(0.75);

    assert!(w_front_wall > 0.5, "leading eyewall must blow strongly +");
    assert!(
        w_eye_lull.abs() < 0.25,
        "cyclone eye must calm wind ({w_eye_lull})"
    );
    assert!(
        w_back_wall < -0.5,
        "trailing eyewall must reverse wind sign ({w_back_wall})"
    );
}
