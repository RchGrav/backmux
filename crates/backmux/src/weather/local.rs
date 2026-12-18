//! Local daylight runs on wall time. Only the background worker contacts NWS
//! and NOAA SWPC, while continuous sky states cross-fade smoothly across updates.
use super::alerts::{aurora_visibility, Alert};
use super::location::{coordinates, discover, Point};
use super::nws::{fetch, Air, Grid, Report};
use std::{
    ffi::{c_char, CStr},
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub(super) struct Sky {
    pub arc: f32, // sunrise 0, noon 0.5, sunset 1
    pub daylight: f32,
    pub cloud: f32,
    pub wind: f32,
    pub rain: f32,
    pub latitude: f32,
    pub sidereal: f32,
    pub moon: f32,
    pub temp_c: f32,
    pub gust: f32,
    pub aurora: f32,
    pub snow: u8,
    pub thunder: u8,
    pub source: u8,
    pub air: Air,
    pub temp_known: u8,
    pub alert_level: u8,
    pub pad: [u8; 2],
    pub alert_event: [u8; 40],
    pub alert_headline: [u8; 96],
}

impl Default for Sky {
    fn default() -> Self {
        Self {
            arc: 0.5,
            daylight: 1.,
            cloud: 0.,
            wind: 0.,
            rain: 0.,
            latitude: 0.,
            sidereal: 0.,
            moon: 0.5,
            temp_c: 15.,
            gust: 0.,
            aurora: 0.,
            snow: 0,
            thunder: 0,
            source: 0,
            air: Air::Normal,
            temp_known: 0,
            alert_level: 0,
            pad: [0; 2],
            alert_event: [0; 40],
            alert_headline: [0; 96],
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct Smoothed {
    cloud: f32,
    wind: f32,
    rain: f32,
    gust: f32,
    aurora: f32,
    temp_c: f32,
    source: u8,
    at: Instant,
}

#[derive(Default)]
struct Cache {
    setting: String,
    point: Option<Point>,
    locate_after: Option<Instant>,
    report: Option<Report>,
    smoothed: Option<Smoothed>,
    next: Option<Instant>,
    busy: bool,
    grid: Grid,
}

static CACHE: OnceLock<Mutex<Cache>> = OnceLock::new();

impl Cache {
    fn location(&self, lookup: impl FnOnce() -> Option<Point>) -> (Option<Point>, Option<Instant>) {
        if !matches!(self.setting.as_str(), "" | "auto") {
            return (coordinates(&self.setting), None);
        }
        if self.locate_after.is_some_and(|t| t > Instant::now()) {
            return (self.point, self.locate_after);
        }
        let found = lookup();
        // Recheck on long-running consoles so moving networks changes the sky.
        let ttl = if found.is_some() { 3600 } else { 300 };
        (
            found.or(self.point),
            Some(Instant::now() + Duration::from_secs(ttl)),
        )
    }
}

fn snap_zero(v: f32) -> f32 {
    if v.abs() < 0.004 {
        0.0
    } else {
        v
    }
}

fn smooth_towards(cur: f32, target: f32, alpha: f32) -> f32 {
    snap_zero(cur + alpha * (target - cur))
}

fn reading(setting: &str, now: i64) -> (Option<Point>, Option<Report>, Option<f32>, u8) {
    let cache = CACHE.get_or_init(Default::default);
    let Ok(mut c) = cache.lock() else {
        return (None, None, None, 2);
    };
    if c.setting != setting {
        *c = Cache {
            setting: setting.to_owned(),
            point: coordinates(setting),
            ..Default::default()
        }
    }
    if !c.busy && c.next.is_none_or(|n| Instant::now() >= n) {
        c.busy = true;
        let mut work = Cache {
            setting: c.setting.clone(),
            point: c.point,
            locate_after: c.locate_after,
            grid: c.grid.clone(),
            ..Default::default()
        };
        let result = std::thread::Builder::new()
            .name("backmux-weather".into())
            .spawn(move || {
                let (point, locate_after) = work.location(discover);
                if work.point != point {
                    work.grid = Grid::default()
                }
                let report = point.and_then(|(lat, lon)| {
                    let token = if work.setting.is_empty() || work.setting == "auto" {
                        format!("{lat:.2},{lon:.2}")
                    } else {
                        format!("{lat:.4},{lon:.4}")
                    };
                    fetch(&token, (lat, lon), &mut work.grid, now)
                });
                if let Ok(mut c) = cache.lock() {
                    if c.setting != work.setting {
                        return;
                    }
                    c.busy = false;
                    if c.point != point {
                        c.report = None;
                        c.smoothed = None;
                    }
                    c.point = point;
                    c.locate_after = locate_after;
                    c.grid = work.grid;
                    let delay = report.map_or(300, |r| (r.expires - now).clamp(60, 600) as u64);
                    c.next = Some(Instant::now() + Duration::from_secs(delay));
                    if report.is_some() {
                        c.report = report
                    }
                }
            });
        if result.is_err() {
            c.busy = false;
            c.next = Some(Instant::now() + Duration::from_secs(300))
        }
    }
    let kp = c.grid.kp;
    match c.report.filter(|r| r.expires > now) {
        Some(r) => (c.point, Some(r), kp, if r.forecast { 4 } else { 3 }),
        None if c.report.is_some() => (c.point, c.report, kp, 5),
        None => (c.point, c.report, kp, if c.busy { 1 } else { 2 }),
    }
}

fn apply_smoothing(sky: &mut Sky) {
    let Some(cache) = CACHE.get() else {
        return;
    };
    let Ok(mut c) = cache.lock() else {
        return;
    };
    let now = Instant::now();
    match c.smoothed {
        Some(mut prev) if prev.source >= 3 || sky.source < 3 => {
            let dt = now.saturating_duration_since(prev.at).as_secs_f32();
            let alpha = (dt * 0.24).clamp(0.08, 1.0);
            prev.cloud = smooth_towards(prev.cloud, sky.cloud, alpha);
            prev.wind = smooth_towards(prev.wind, sky.wind, alpha);
            prev.rain = smooth_towards(prev.rain, sky.rain, alpha);
            prev.gust = smooth_towards(prev.gust, sky.gust, alpha);
            prev.aurora = smooth_towards(prev.aurora, sky.aurora, alpha);
            if sky.temp_known != 0 {
                prev.temp_c += alpha * (sky.temp_c - prev.temp_c);
            }
            prev.source = sky.source;
            prev.at = now;
            sky.cloud = prev.cloud;
            sky.wind = prev.wind;
            sky.rain = prev.rain;
            sky.gust = prev.gust;
            sky.aurora = prev.aurora;
            if sky.temp_known != 0 {
                sky.temp_c = prev.temp_c;
            }
            c.smoothed = Some(prev);
        }
        _ => {
            // Snap immediately on first live report so initial attach shows real conditions.
            c.smoothed = Some(Smoothed {
                cloud: sky.cloud,
                wind: sky.wind,
                rain: sky.rain,
                gust: sky.gust,
                aurora: sky.aurora,
                temp_c: sky.temp_c,
                source: sky.source,
                at: now,
            });
        }
    }
}

#[test]
fn overrides_and_cache_bypass_ip_lookup() {
    let mut c = Cache::default();
    let (point, until) = c.location(|| Some((1., 2.)));
    c.point = point;
    c.locate_after = until;
    assert_eq!(c.location(|| panic!()).0, Some((1., 2.)));
    c.setting = "40,-75".into();
    assert_eq!(c.location(|| panic!()).0, Some((40., -75.)));
    c.setting = "off".into();
    assert_eq!(c.location(|| panic!()).0, None);
}

// NOAA Solar Calculation Details, fractional year and apparent horizon.
// Use UTC plus longitude so daylight follows the location even over SSH.
fn solar(lat: f64, lon: f64, day: i32, minute: f64) -> (f32, f32) {
    let g = std::f64::consts::TAU / 365. * (day as f64 + minute / 1440. - 0.5);
    let eq = 229.18
        * (0.000075 + 0.001868 * g.cos()
            - 0.032077 * g.sin()
            - 0.014615 * (2. * g).cos()
            - 0.040849 * (2. * g).sin());
    let dec = 0.006918 - 0.399912 * g.cos() + 0.070257 * g.sin() - 0.006758 * (2. * g).cos()
        + 0.000907 * (2. * g).sin()
        - 0.002697 * (3. * g).cos()
        + 0.00148 * (3. * g).sin();
    let lat = lat.to_radians();
    let hour = (minute + eq + 4. * lon).rem_euclid(1440.) - 720.;
    let horizon = (90.833_f64.to_radians().cos() - lat.sin() * dec.sin()) / (lat.cos() * dec.cos());
    if horizon >= 1. {
        return (0., 0.);
    }
    let half = 4. * horizon.clamp(-1., 1.).acos().to_degrees();
    let light = if horizon <= -1. {
        1.
    } else {
        ((half - hour.abs() + 20.) / 40.).clamp(0., 1.)
    };
    (
        (0.5 + hour / (2. * half)).clamp(0., 1.) as f32,
        light as f32,
    )
}

// Mean sidereal angle in radians, UTC approximates UT1 at terminal resolution.
// https://aa.usno.navy.mil/faq/GAST
fn sidereal(now: i64, longitude: f64) -> f32 {
    let days = (now as f64 - 946728000.) / 86400.;
    (280.46061837 + 360.98564736629 * days + longitude)
        .rem_euclid(360.)
        .to_radians() as f32
}

// Synodic lunar phase in [0, 1): 0 = new moon, 0.5 = full moon.
fn lunar_phase(now: i64) -> f32 {
    ((now as f64 - 947_182_440.) / 2_551_442.8).rem_euclid(1.) as f32
}

#[no_mangle]
unsafe extern "C" fn bm_local_sky(location: *const c_char) -> Sky {
    let now = libc::time(std::ptr::null_mut());
    let mut tm: libc::tm = std::mem::zeroed();
    let point = CStr::from_ptr(location).to_str().unwrap_or_default();
    let (coords, report, cached_kp, source) = if point == "off" {
        (None, None, None, 0)
    } else {
        reading(point, now as i64)
    };
    let Some((lat, lon)) = coords else {
        libc::localtime_r(&now, &mut tm);
        let m = (tm.tm_hour * 60 + tm.tm_min) as f32 + tm.tm_sec as f32 / 60.;
        return Sky {
            arc: ((m - 360.) / 720.).clamp(0., 1.),
            daylight: ((380. - (m - 720.).abs()) / 40.).clamp(0., 1.),
            sidereal: sidereal(now as i64, tm.tm_gmtoff as f64 / 240.),
            moon: lunar_phase(now as i64),
            source,
            ..Sky::default()
        };
    };
    libc::gmtime_r(&now, &mut tm);
    let (arc, daylight) = solar(
        lat,
        lon,
        tm.tm_yday,
        (tm.tm_hour * 60 + tm.tm_min) as f64 + tm.tm_sec as f64 / 60.,
    );

    let r = report.unwrap_or_default();
    let kp = r.kp.or(cached_kp).unwrap_or(1.5);
    let aurora = aurora_visibility(lat, lon, daylight, r.cloud, kp);
    let Alert {
        level: alert_level,
        event: alert_event,
        headline: alert_headline,
        ..
    } = r.alert.unwrap_or_default();

    let mut sky = Sky {
        arc,
        daylight,
        cloud: r.cloud,
        wind: r.wind,
        rain: r.rain,
        latitude: lat.to_radians() as f32,
        sidereal: sidereal(now as i64, lon),
        moon: lunar_phase(now as i64),
        temp_c: r.temp_c.unwrap_or(15.0),
        gust: r.gust,
        aurora,
        snow: r.snow as u8,
        thunder: r.thunder as u8,
        source,
        air: r.air,
        temp_known: u8::from(r.temp_c.is_some()),
        alert_level,
        pad: [0; 2],
        alert_event,
        alert_headline,
    };
    apply_smoothing(&mut sky);
    sky
}

#[test]
fn daylight_follows_longitude_and_season() {
    let at = |hour| solar(40., -75., 171, hour * 60.);
    assert_eq!(at(5.).1, 0.);
    assert!(at(10.).0 < 0.1 && at(10.).1 > 0.);
    assert!((at(17.).0 - 0.5).abs() < 0.01);
    assert!(at(23.).0 > 0.8);
    assert_eq!(solar(40., -75., 355, 600.).1, 0.);
    assert_eq!(solar(80., 0., 171, 0.).1, 1.);
    assert_eq!(solar(80., 0., 355, 720.).1, 0.);
}
