//! Active National Weather Service CAP alerts and NOAA Space Weather Prediction
//! Center (SWPC) planetary K-index geomagnetic aurora visibility.
use super::nws::{timestamp, Air};
use serde_json::Value;

pub(super) const ALERT_NONE: u8 = 0;
pub(super) const ALERT_ADVISORY: u8 = 1;
pub(super) const ALERT_WATCH: u8 = 2;
pub(super) const ALERT_WARNING: u8 = 3;

#[derive(Clone, Copy, Debug)]
pub(super) struct Alert {
    pub level: u8,
    pub event: [u8; 40],
    pub headline: [u8; 96],
    pub air_hint: Option<Air>,
}

impl Default for Alert {
    fn default() -> Self {
        Self {
            level: ALERT_NONE,
            event: [0; 40],
            headline: [0; 96],
            air_hint: None,
        }
    }
}

pub(super) fn copy_clean_cstr<const N: usize>(src: &str) -> [u8; N] {
    let mut out = [0_u8; N];
    if N <= 1 {
        return out;
    }
    let cap = N - 1;
    let mut len = 0;
    let mut prev_space = true;
    for ch in src.chars() {
        let mapped = if ch.is_control() || ch.is_whitespace() {
            ' '
        } else {
            ch
        };
        if mapped == ' ' {
            if prev_space {
                continue;
            }
            prev_space = true;
        } else {
            prev_space = false;
        }
        let mut buf = [0_u8; 4];
        let encoded = mapped.encode_utf8(&mut buf).as_bytes();
        if len + encoded.len() > cap {
            break;
        }
        out[len..len + encoded.len()].copy_from_slice(encoded);
        len += encoded.len();
    }
    while len > 0 && out[len - 1] == b' ' {
        out[len - 1] = 0;
        len -= 1;
    }
    out
}

fn classify_alert_level(event: &str, severity: &str) -> (u8, u8) {
    let lower = event.to_ascii_lowercase();
    let sev_rank = match severity {
        "Extreme" => 4,
        "Severe" => 3,
        "Moderate" => 2,
        "Minor" => 1,
        _ => 0,
    };
    let level = if lower.contains("warning") || lower.contains("emergency") {
        ALERT_WARNING
    } else if lower.contains("watch") {
        ALERT_WATCH
    } else if lower.contains("advisory") || lower.contains("statement") {
        ALERT_ADVISORY
    } else {
        match sev_rank {
            3..=4 => ALERT_WARNING,
            2 => ALERT_WATCH,
            _ => ALERT_ADVISORY,
        }
    };
    (level, sev_rank)
}

fn infer_alert_air(event: &str) -> Option<Air> {
    let lower = event.to_ascii_lowercase();
    if lower.contains("tornado") {
        Some(Air::Tornado)
    } else if lower.contains("hurricane") || lower.contains("typhoon") {
        Some(Air::Hurricane)
    } else if lower.contains("tropical storm") {
        Some(Air::Tropical)
    } else if lower.contains("blizzard") {
        Some(Air::Blizzard)
    } else if lower.contains("ice storm") || lower.contains("freezing rain") {
        Some(Air::Ice)
    } else if lower.contains("sleet") {
        Some(Air::Sleet)
    } else if lower.contains("dust") || lower.contains("sand") {
        Some(Air::Dust)
    } else if lower.contains("smoke") || lower.contains("ashfall") {
        Some(Air::Smoke)
    } else if lower.contains("dense fog") || lower.contains("freezing fog") {
        Some(Air::Fog)
    } else if lower.contains("heat") {
        Some(Air::Heat)
    } else if lower.contains("extreme cold")
        || lower.contains("wind chill")
        || lower.contains("hard freeze")
        || lower.contains("freeze warning")
    {
        Some(Air::Cold)
    } else if lower.contains("high wind") || lower.contains("wind advisory") || lower.contains("gale")
    {
        Some(Air::Wind)
    } else {
        None
    }
}

/// Parse a GeoJSON `FeatureCollection` from `https://api.weather.gov/alerts/active?point=LAT,LON`
/// and return the highest-priority active actual alert.
pub(super) fn parse_alerts(json: &Value, now: i64) -> Option<Alert> {
    let features = json["features"].as_array()?;
    let mut best: Option<((u8, u8), Alert)> = None;

    for feat in features {
        let p = &feat["properties"];
        if let Some(status) = p["status"].as_str() {
            if status != "Actual" {
                continue;
            }
        }
        if let Some(exp) = timestamp(&p["ends"]).or_else(|| timestamp(&p["expires"])) {
            if exp <= now {
                continue;
            }
        }
        let Some(event_str) = p["event"].as_str().map(str::trim).filter(|s| !s.is_empty()) else {
            continue;
        };
        let severity = p["severity"].as_str().unwrap_or_default();
        let rank = classify_alert_level(event_str, severity);
        let raw_headline = p["parameters"]["NWSheadline"]
            .as_array()
            .and_then(|a| a.first())
            .and_then(Value::as_str)
            .or_else(|| p["headline"].as_str())
            .unwrap_or(event_str);

        let candidate = Alert {
            level: rank.0,
            event: copy_clean_cstr(event_str),
            headline: copy_clean_cstr(raw_headline),
            air_hint: infer_alert_air(event_str),
        };
        if best.as_ref().is_none_or(|(prev_rank, _)| rank > *prev_rank) {
            best = Some((rank, candidate));
        }
    }
    best.map(|(_, alert)| alert)
}

fn parse_kp_number(v: &Value) -> Option<f32> {
    let raw = v
        .as_f64()
        .map(|x| x as f32)
        .or_else(|| v.as_str()?.trim().parse::<f32>().ok())?;
    (raw.is_finite() && (0.0..=9.5).contains(&raw)).then_some(raw.clamp(0.0, 9.0))
}

/// Parse NOAA SWPC planetary K-index feed (`noaa-planetary-k-index.json`),
/// supporting both array-of-arrays (`[["time_tag","Kp",...], ...]`) and
/// array-of-objects (`[{"time_tag":"...","Kp":4.33}, ...]`).
pub(super) fn parse_swpc_kp(json: &Value) -> Option<f32> {
    let rows = json.as_array()?;
    for row in rows.iter().rev() {
        if let Some(arr) = row.as_array() {
            if let Some(kp) = arr.get(1).and_then(parse_kp_number) {
                return Some(kp);
            }
        } else if row.is_object() {
            for key in ["Kp", "kp_index", "kp"] {
                if let Some(kp) = parse_kp_number(&row[key]) {
                    return Some(kp);
                }
            }
        }
    }
    None
}

/// Centered geomagnetic dipole latitude in degrees (IGRF-13 north dipole pole ~80.7N, 72.7W).
pub(super) fn geomagnetic_latitude_deg(lat_deg: f64, lon_deg: f64) -> f64 {
    let lat = lat_deg.to_radians();
    let lon = lon_deg.to_radians();
    let pole_lat = 80.7_f64.to_radians();
    let pole_lon = (-72.7_f64).to_radians();
    let sin_mlat = lat.sin() * pole_lat.sin() + lat.cos() * pole_lat.cos() * (lon - pole_lon).cos();
    sin_mlat.clamp(-1.0, 1.0).asin().to_degrees()
}

/// Natural auroral oval visibility in `[0.0, 1.0]` given coordinates, daylight,
/// cloud cover, and NOAA SWPC planetary `Kp` (`0..=9`).
pub(super) fn aurora_visibility(
    lat_deg: f64,
    lon_deg: f64,
    daylight: f32,
    cloud: f32,
    kp: f32,
) -> f32 {
    let night = ((0.38 - daylight) / 0.30).clamp(0.0, 1.0);
    if night <= 0.0 {
        return 0.0;
    }
    let mlat = geomagnetic_latitude_deg(lat_deg, lon_deg).abs() as f32;
    let kp = kp.clamp(0.0, 9.0);
    // NOAA SWPC horizon viewline (~100-300 km emission altitude is visible several
    // degrees equatorward of the zenith oval): G3/G4 storms reach ~46.5 deg mlat.
    let equatorward_boundary = 65.0 - 2.45 * kp;
    if mlat <= equatorward_boundary {
        return 0.0;
    }
    let oval = ((mlat - equatorward_boundary) / 6.0).clamp(0.0, 1.0);
    let activity = 0.62 + 0.38 * (kp / 6.0).min(1.0);
    let clear = 1.0 - 0.68 * cloud.clamp(0.0, 1.0);
    (night * oval * activity * clear).clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::CStr;

    #[test]
    fn parses_and_ranks_nws_active_alerts() {
        let now = 1_765_000_000;
        let feed = serde_json::json!({
            "features": [
                {
                    "properties": {
                        "status": "Test",
                        "event": "Tornado Warning",
                        "severity": "Extreme",
                        "expires": "2099-01-01T00:00:00Z"
                    }
                },
                {
                    "properties": {
                        "status": "Actual",
                        "event": "Dense Fog Advisory",
                        "severity": "Minor",
                        "headline": "Dense Fog Advisory until 9 AM",
                        "expires": "2099-01-01T00:00:00Z"
                    }
                },
                {
                    "properties": {
                        "status": "Actual",
                        "event": "Winter Storm Warning",
                        "severity": "Severe",
                        "parameters": { "NWSheadline": ["Heavy snow and gusty winds expected tonight"] },
                        "expires": "2099-01-01T00:00:00Z"
                    }
                }
            ]
        });
        let alert = parse_alerts(&feed, now).expect("active alert");
        assert_eq!(alert.level, ALERT_WARNING);
        let ev = CStr::from_bytes_until_nul(&alert.event).unwrap().to_str().unwrap();
        let hl = CStr::from_bytes_until_nul(&alert.headline).unwrap().to_str().unwrap();
        assert_eq!(ev, "Winter Storm Warning");
        assert_eq!(hl, "Heavy snow and gusty winds expected tonight");
    }

    #[test]
    fn swpc_kp_and_geomagnetic_aurora_oval_follow_latitude_and_activity() {
        let table = serde_json::json!([
            ["time_tag", "Kp", "a_running", "station_count"],
            ["2026-12-17 18:00:00.000", "2.33", "9", "8"],
            ["2026-12-17 21:00:00.000", "6.67", "112", "8"]
        ]);
        assert!((parse_swpc_kp(&table).unwrap() - 6.67).abs() < 0.01);

        let objects = serde_json::json!([
            {"time_tag": "2026-12-17T18:00:00Z", "Kp": 3.0},
            {"time_tag": "2026-12-17T21:00:00Z", "Kp": 7.33}
        ]);
        assert!((parse_swpc_kp(&objects).unwrap() - 7.33).abs() < 0.01);

        // Fairbanks, AK (64.84N, 147.72W) sees aurora even under quiet Kp=1.3 at night, never at noon.
        assert!(aurora_visibility(64.84, -147.72, 0.0, 0.1, 1.3) > 0.15);
        assert_eq!(aurora_visibility(64.84, -147.72, 1.0, 0.0, 8.0), 0.0);

        // New York / Boston (~41N, 74W -> ~50.5 deg geomag) is dark at Kp=2, lit during G3/G4 Kp=7.5 storm!
        assert_eq!(aurora_visibility(40.71, -74.01, 0.0, 0.1, 2.0), 0.0);
        assert!(aurora_visibility(40.71, -74.01, 0.0, 0.1, 7.5) > 0.20);

        // Miami (25.76N, 80.19W) stays outside the oval even at Kp=7.5.
        assert_eq!(aurora_visibility(25.76, -80.19, 0.0, 0.0, 7.5), 0.0);
    }
}
