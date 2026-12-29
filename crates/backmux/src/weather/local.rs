//! Local daylight runs on wall time. Only the background worker contacts NWS.
use super::alerts::{text, Alerts, Details};
use super::location::{coordinates, discover, geocode, Point};
use super::nws::{fetch, Air, Grid, Report};
use std::os::{fd::AsRawFd, unix::net::UnixDatagram};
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
    pub celsius: f32,
    pub snow_severity: u8,
    pub snow: u8,
    pub thunder: u8,
    pub source: u8,
    pub air: Air,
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
            celsius: f32::NAN,
            snow_severity: 0,
            snow: 0,
            thunder: 0,
            source: 0,
            air: Air::Normal,
        }
    }
}
#[derive(Default)]
struct Cache {
    setting: String,
    point: Option<Point>,
    place: String,
    locate_after: Option<Instant>,
    report: Option<Report>,
    next: Option<Instant>,
    busy: bool,
    grid: Grid,
    alerts: Alerts,
    generation: u64,
}
static CACHE: OnceLock<Mutex<Cache>> = OnceLock::new();
static EVENTS: OnceLock<Option<(UnixDatagram, UnixDatagram)>> = OnceLock::new();

fn events() -> Option<&'static (UnixDatagram, UnixDatagram)> {
    EVENTS
        .get_or_init(|| {
            let pair = UnixDatagram::pair().ok()?;
            pair.0.set_nonblocking(true).ok()?;
            pair.1.set_nonblocking(true).ok()?;
            Some(pair)
        })
        .as_ref()
}

#[no_mangle]
extern "C" fn bm_weather_fd() -> i32 {
    events().map_or(-1, |p| p.0.as_raw_fd())
}
#[no_mangle]
extern "C" fn bm_weather_received() {
    if let Some(p) = events() {
        while p.0.recv(&mut [0]).is_ok() {}
    }
}
#[no_mangle]
unsafe extern "C" fn bm_weather_ack(id: *const c_char) {
    if let (Some(cache), Ok(id)) = (CACHE.get(), CStr::from_ptr(id).to_str()) {
        if let Ok(mut c) = cache.lock() {
            c.alerts.acknowledge(id)
        }
    }
}

impl Cache {
    fn location(&mut self, lookup: impl FnOnce() -> Option<Point>) -> Option<Point> {
        if self.setting == "off" {
            return None;
        }
        if let Some(coords) = coordinates(&self.setting) {
            return Some(coords);
        }
        if self.locate_after.is_some_and(|t| t > Instant::now()) {
            return self.point;
        }
        let found = if matches!(self.setting.as_str(), "" | "auto") {
            lookup()
        } else {
            geocode(&self.setting).map(|(point, place)| {
                self.place = place;
                point
            })
        };
        let ttl = if found.is_some() { 3600 } else { 300 };
        self.locate_after = Some(Instant::now() + Duration::from_secs(ttl));
        found.or(self.point)
    }

    fn update(mut self, cache: &Mutex<Cache>, now: i64) {
        let point = self.location(discover);
        if self.point != point {
            self.grid = Grid::default();
        }
        let token = point.map(|(lat, lon)| {
            if self.setting.is_empty() || self.setting == "auto" {
                format!("{lat:.2},{lon:.2}")
            } else {
                format!("{lat:.4},{lon:.4}")
            }
        });
        let alerts = token.as_deref().and_then(|p| Alerts::fetch(p, now));
        {
            let Ok(mut c) = cache.lock() else {
                return;
            };
            if c.generation != self.generation {
                return;
            }
            if c.point != point {
                c.report = None;
                c.alerts = Alerts::default();
            }
            c.point = point;
            c.place = self.place;
            c.locate_after = self.locate_after;
            c.alerts.refresh(alerts);
        }
        if let Some(p) = events() {
            let _ = p.1.send(&[1]);
        }
        let report = token.and_then(|p| fetch(&p, &mut self.grid, now));
        if let Ok(mut c) = cache.lock() {
            if c.generation != self.generation {
                return;
            }
            c.busy = false;
            c.grid = self.grid;
            c.next = Some(Instant::now() + Duration::from_secs(120));
            if report.is_some() {
                c.report = report
            }
        }
        if let Some(p) = events() {
            let _ = p.1.send(&[1]);
        }
    }
}

fn reading(setting: &str, now: i64, info: &mut Details) -> (Option<Point>, Option<Report>, u8) {
    let cache = CACHE.get_or_init(Default::default);
    let Ok(mut c) = cache.lock() else {
        return (None, None, 2);
    };
    if c.setting != setting {
        *c = Cache {
            setting: setting.to_owned(),
            point: coordinates(setting),
            generation: c.generation.wrapping_add(1),
            ..Default::default()
        };
    }
    if setting == "off" {
        return (None, None, 0);
    }
    if !c.busy && c.next.is_none_or(|t| Instant::now() >= t) {
        c.busy = true;
        let work = Cache {
            setting: c.setting.clone(),
            point: c.point,
            place: c.place.clone(),
            locate_after: c.locate_after,
            grid: c.grid.clone(),
            generation: c.generation,
            ..Default::default()
        };
        let result = std::thread::Builder::new()
            .name("backmux-weather".into())
            .spawn(move || work.update(cache, now));
        if result.is_err() {
            c.busy = false;
            c.next = Some(Instant::now() + Duration::from_secs(300));
        }
    }
    c.alerts.describe(now, info);
    if let Some((lat, lon)) = c.point {
        info.place = text(&format!("{}  {lat:.4}, {lon:.4}", c.place));
    }
    if let Some(r) = c.report {
        let mut label = String::from_utf8_lossy(&r.description)
            .trim_end_matches('\0')
            .to_string();
        if let Some(t) = r.fahrenheit {
            label.push_str(&format!("  {t:.0} F"));
        }
        if let Some(v) = r.kmh {
            label.push_str(&format!("  Wind {:.0} mph", v / 1.60934));
        }
        info.conditions = text(&label);
        if r.expires <= now {
            return (c.point, None, 5);
        }
        (c.point, Some(r), if r.forecast { 4 } else { 3 })
    } else {
        (c.point, None, if c.busy { 1 } else { 2 })
    }
}

#[test]
fn overrides_and_cache_bypass_ip_lookup() {
    let mut c = Cache::default();
    c.point = c.location(|| Some((1., 2.)));
    assert_eq!(c.location(|| panic!()), Some((1., 2.)));
    c.setting = "40,-75".into();
    assert_eq!(c.location(|| panic!()), Some((40., -75.)));
    c.setting = "off".into();
    assert_eq!(c.location(|| panic!()), None);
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
unsafe extern "C" fn bm_local_sky(location: *const c_char, info: &mut Details) -> Sky {
    let now = libc::time(std::ptr::null_mut());
    let mut tm: libc::tm = std::mem::zeroed();
    let point = CStr::from_ptr(location).to_str().unwrap_or_default();
    *info = std::mem::zeroed();
    let (coords, report, source) = reading(point, now as i64, info);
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
    Sky {
        arc,
        daylight,
        cloud: r.cloud,
        wind: r.wind,
        rain: r.rain,
        latitude: lat.to_radians() as f32,
        sidereal: sidereal(now as i64, lon),
        moon: lunar_phase(now as i64),
        celsius: r.fahrenheit.map_or(f32::NAN, |f| (f - 32.) / 1.8),
        snow_severity: r.snow_severity,
        snow: r.snow as u8,
        thunder: r.thunder as u8,
        air: r.air,
        source,
    }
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
