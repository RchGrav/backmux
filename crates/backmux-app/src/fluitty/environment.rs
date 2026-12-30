//! Translate the weather service's observation once per change. FluiTTY
//! retains accumulated material across subsequent reports.
use super::*;

pub(super) const OPEN: u8 = 3; // BM_DRAIN_OPEN

impl Input {
    pub(super) fn report(&self) -> EnvironmentReport {
        let mut report = EnvironmentReport {
            ambient_c: if self.celsius.is_finite() {
                self.celsius
            } else {
                -1.5
            },
            wind_x: self.wind,
            rain_flux: self.rain,
            water_flow: self.water_flow.min(2),
            drainage: self.drainage.min(OPEN),
            inhabitants: self.inhabitants,
            drain_open: self.drainage == OPEN,
            precip_rate_scale: if self.snow || self.rain > 0. {
                f32::from(self.percent.clamp(20, 500)) / 100.
            } else {
                0.
            },
            mixed_rain_snow: if self.rain <= 0. {
                0.
            } else if self.snow {
                0.5
            } else {
                1.
            },
            snow_severity: match (self.snow, self.severity) {
                (false, _) => SnowSeverity::Off,
                (_, 1) => SnowSeverity::Light,
                (_, 2) => SnowSeverity::Heavy,
                (_, 3) => SnowSeverity::Blizzard,
                _ => SnowSeverity::Ordinary,
            },
            ..Default::default()
        };
        if self.local {
            [
                report.solar_arc,
                report.daylight,
                report.cloud_cover,
                report.latitude_rad,
                report.sidereal_rad,
                report.lunar_phase,
            ] = self.sky;
            report.thunder_intensity = f32::from(self.thunder);
            report.fog_density = f32::from(self.air == 1);
            report.smoke_haze = f32::from(matches!(self.air, 2 | 3));
            report.freezing_rain_mix = f32::from(self.air == 8);
        }
        report
    }
}

// Interpolate from the last applied report on every reversal. Keep the
// stronger snow class through a fade and normalize the rate by its bias.
pub(super) fn between(
    a: EnvironmentReport,
    b: EnvironmentReport,
    elapsed: i64,
) -> EnvironmentReport {
    if elapsed <= 0 {
        return a;
    }
    if elapsed >= 1600 {
        return b;
    }
    let t = elapsed as f32 / 1600.;
    let t = t * t * (3. - 2. * t);
    let mix = |x: f32, y: f32| x + (y - x) * t;
    let mut r = b;
    let sa = a.snow_severity.coeffs().0 as f32;
    let sb = b.snow_severity.coeffs().0 as f32;
    if sa > sb {
        r.snow_severity = a.snow_severity;
    }
    let snow = mix(
        sa * a.precip_rate_scale * (1. - a.mixed_rain_snow),
        sb * b.precip_rate_scale * (1. - b.mixed_rain_snow),
    );
    let rain = mix(
        a.precip_rate_scale * a.mixed_rain_snow,
        b.precip_rate_scale * b.mixed_rain_snow,
    );
    r.precip_rate_scale = rain
        + if sa.max(sb) > 0. {
            snow / sa.max(sb)
        } else {
            0.
        };
    r.mixed_rain_snow = if r.precip_rate_scale > 0. {
        rain / r.precip_rate_scale
    } else {
        0.
    };
    r.rain_flux = mix(a.rain_flux, b.rain_flux);
    r.wind_x = mix(a.wind_x, b.wind_x);
    r.ambient_c = mix(a.ambient_c, b.ambient_c);
    r.cloud_cover = mix(a.cloud_cover, b.cloud_cover);
    r.fog_density = mix(a.fog_density, b.fog_density);
    r.smoke_haze = mix(a.smoke_haze, b.smoke_haze);
    r.thunder_intensity = mix(a.thunder_intensity, b.thunder_intensity);
    r
}

// The same console thread owns the session during PTY delivery and paint.
#[no_mangle]
pub(super) unsafe extern "C" fn bm_scene_scroll(
    handle: *mut c_void,
    left: i32,
    right: i32,
    top: i32,
    bottom: i32,
    lines: i32,
) {
    let Some(scene) = (unsafe { handle.cast::<Sink>().as_mut() }).and_then(|s| s.scene.as_mut())
    else {
        return;
    };
    let (rows, cols) = scene.shape;
    let x = |v: i32| v.clamp(0, i32::from(cols)) as u16;
    let y = |v: i32| v.clamp(0, i32::from(rows)) as u16;
    if x(left) < x(right) && y(top) < y(bottom) && lines > 0 {
        let impulse = EnvImpulse::ScrollUpdraft {
            col_start: x(left),
            col_end: x(right),
            top_row: y(top),
            bottom_row: y(bottom),
            lines_up: u16::try_from(lines).unwrap_or(u16::MAX),
        };
        scene.engine.apply_env_impulse(impulse);
        if scene.sidecar.is_attached() {
            let now = scene.engine.world().sim_time_ns();
            let payload = serde_json::json!({"LayoutOrSupportChange": {
                "cols": cols, "rows": rows, "playable_bounds": scene.engine.ground_bounds(),
                "support_revision": scene.revision.commit_seq, "updraft": impulse, "applied_ns": now
            }});
            scene.record_global(now, payload.to_string());
        }
    }
}
