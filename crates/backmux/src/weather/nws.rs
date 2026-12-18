//! National Weather Service observations, active CAP alerts, hourly forecast
//! fallback, and NOAA SWPC planetary K-index solar/geomagnetic activity.
use super::alerts::{geomagnetic_latitude_deg, parse_alerts, parse_swpc_kp, Alert};
use serde_json::Value;
use std::time::Duration;

// The NWS icon families, with precipitation kept independent so a
// single observation can include both fog and rain.
#[repr(u8)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(super) enum Air {
    #[default]
    Normal,
    Fog,
    Haze,
    Smoke,
    Dust,
    Heat,
    Cold,
    Blizzard,
    Ice,
    Sleet,
    Tornado,
    Hurricane,
    Tropical,
    Wind,
}

fn atmosphere(code: &str, windy: bool, p: &Value) -> Air {
    let has = |name: &str| {
        p["presentWeather"]
            .as_array()
            .is_some_and(|items| items.iter().any(|v| v["weather"] == name))
    };
    match code {
        "fog" => Air::Fog,
        "haze" => Air::Haze,
        "smoke" => Air::Smoke,
        "dust" => Air::Dust,
        "hot" => Air::Heat,
        "cold" => Air::Cold,
        "blizzard" => Air::Blizzard,
        "fzra" | "rain_fzra" | "snow_fzra" => Air::Ice,
        "sleet" | "snow_sleet" | "rain_sleet" => Air::Sleet,
        "tornado" => Air::Tornado,
        "hurricane" => Air::Hurricane,
        "tropical_storm" => Air::Tropical,
        _ if has("ice_pellets") || has("hail") || has("small_hail") => Air::Sleet,
        _ if has("freezing_rain") || has("freezing_drizzle") => Air::Ice,
        _ if has("fog_mist") || has("fog") => Air::Fog,
        _ if has("smoke") => Air::Smoke,
        _ if has("haze") => Air::Haze,
        _ if windy => Air::Wind,
        _ => Air::Normal,
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Report {
    pub air: Air,
    pub cloud: f32,
    pub wind: f32,
    pub gust: f32,
    pub rain: f32,
    pub temp_c: Option<f32>,
    pub kp: Option<f32>,
    pub alert: Option<Alert>,
    pub snow: bool,
    pub thunder: bool,
    pub forecast: bool,
    pub expires: i64,
}

#[derive(Default, Clone)]
pub(super) struct Grid {
    station: String,
    hourly: String,
    until: i64,
    alert: Option<Alert>,
    alert_until: i64,
    pub kp: Option<f32>,
    kp_until: i64,
}

pub(super) fn timestamp(v: &Value) -> Option<i64> {
    let s = v.as_str()?;
    let seconds = crate::acp::records::parse_rfc3339_ms(s)? as i64 / 1000;
    if s.ends_with('Z') {
        return Some(seconds);
    }
    let offset = s.get(s.len().checked_sub(6)?..)?;
    let sign = match offset.as_bytes()[0] {
        b'+' => 1,
        b'-' => -1,
        _ => return None,
    };
    let hours = offset[1..3].parse::<i64>().ok()?;
    let minutes = offset[4..].parse::<i64>().ok()?;
    Some(seconds - sign * (hours * 3600 + minutes * 60))
}

fn rain_intensity(p: &Value, forecast: bool, wet: bool) -> f32 {
    if let Some(items) = p["presentWeather"].as_array() {
        for item in items {
            if item["weather"] == "drizzle" {
                return 0.08;
            }
            if item["weather"] == "rain" {
                return match item["intensity"].as_str() {
                    Some("light") => 0.2,
                    Some("heavy") => 1.,
                    _ => 0.55,
                };
            }
        }
    }
    if !wet {
        return 0.;
    }
    let label = if forecast {
        "shortForecast"
    } else {
        "textDescription"
    };
    let desc = p[label].as_str().unwrap_or_default().to_ascii_lowercase();
    if desc.contains("heavy") || desc.contains("torrential") {
        1.
    } else if desc.contains("drizzle") {
        0.08
    } else if desc.contains("light rain") || desc.contains("sprinkle") {
        0.2
    } else {
        0.55
    }
}

fn parse_temperature_c(p: &Value, forecast: bool) -> Option<f32> {
    let c = if forecast {
        let val = p["temperature"].as_f64()?;
        if p["temperatureUnit"].as_str() == Some("C") {
            val
        } else {
            (val - 32.0) * (5.0 / 9.0)
        }
    } else {
        let val = p["temperature"]["value"].as_f64()?;
        if p["temperature"]["unitCode"]
            .as_str()
            .is_some_and(|u| u.ends_with("degF"))
        {
            (val - 32.0) * (5.0 / 9.0)
        } else {
            val
        }
    } as f32;
    (c.is_finite() && (-85.0..=65.0).contains(&c)).then_some(c)
}

fn parse(p: &Value, now: i64, forecast: bool) -> Option<Report> {
    let expires = if forecast {
        if timestamp(&p["startTime"])? > now {
            return None;
        }
        timestamp(&p["endTime"])?
    } else {
        let observed = timestamp(&p["timestamp"])?;
        if observed > now + 300 {
            return None;
        }
        observed + 5400
    };
    if expires <= now {
        return None;
    }
    let path = p["icon"].as_str()?.split('?').next()?;
    let code = path
        .split("/day/")
        .nth(1)
        .or_else(|| path.split("/night/").nth(1))?
        .split([',', '/'])
        .next()?;
    let windy = code.starts_with("wind_");
    let code = code.strip_prefix("wind_").unwrap_or(code);
    let mut air = atmosphere(code, windy, p);
    let temp_c = parse_temperature_c(p, forecast);
    if air == Air::Normal {
        if temp_c.is_some_and(|t| t >= 35.0) {
            air = Air::Heat;
        } else if temp_c.is_some_and(|t| t <= -12.0) {
            air = Air::Cold;
        }
    }
    let storm_icon = code.starts_with("tsra");
    let thunder = storm_icon
        && (!forecast
            || p["shortForecast"]
                .as_str()
                .is_none_or(|text| text.to_ascii_lowercase().contains("thunder")));
    let snow = matches!(
        code,
        "snow" | "rain_snow" | "snow_sleet" | "snow_fzra" | "blizzard" | "sleet"
    );
    let wet = storm_icon
        || code.starts_with("rain")
        || matches!(
            code,
            "fzra" | "snow_fzra" | "sleet" | "rain_sleet" | "hurricane" | "tropical_storm" | "tornado"
        );
    let cloud = match code {
        "skc" | "hot" | "cold" => 0.,
        "few" => 0.2,
        "sct" => 0.45,
        "bkn" => 0.76,
        "haze" | "smoke" | "dust" | "fog" => 0.28,
        "rain_showers_hi" | "tsra_hi" => 0.45,
        "rain_showers" | "tsra_sct" => 0.72,
        _ => 1.,
    };
    let (speed, gust_kmh, angle) = if forecast {
        let compass = [
            "N", "NNE", "NE", "ENE", "E", "ESE", "SE", "SSE", "S", "SSW", "SW", "WSW", "W", "WNW",
            "NW", "NNW",
        ];
        let direction = compass
            .iter()
            .position(|x| p["windDirection"] == *x)
            .unwrap_or(0);
        let speeds = p["windSpeed"]
            .as_str()
            .unwrap_or_default()
            .split_whitespace()
            .filter_map(|v| v.parse::<f32>().ok());
        let (sum, count) = speeds.fold((0., 0), |(s, n), v| (s + v, n + 1));
        let kmh = sum * 1.60934 / count.max(1) as f32;
        let gust = p["windGust"]
            .as_str()
            .and_then(|s| s.split_whitespace().find_map(|v| v.parse::<f32>().ok()))
            .map_or(kmh, |mph| mph * 1.60934);
        (kmh, gust, direction as f32 * 22.5)
    } else {
        let unit_factor = |u: Option<&str>| match u {
            Some("wmoUnit:m_s-1") => 3.6,
            Some("wmoUnit:kt") => 1.852,
            _ => 1.,
        };
        let speed = p["windSpeed"]["value"].as_f64().unwrap_or_default() as f32
            * unit_factor(p["windSpeed"]["unitCode"].as_str());
        let gust = p["windGust"]["value"].as_f64().unwrap_or_default() as f32
            * unit_factor(p["windGust"]["unitCode"].as_str());
        (
            speed,
            gust.max(speed),
            p["windDirection"]["value"].as_f64().unwrap_or_default() as f32,
        )
    };
    // NWS reports where wind comes from. Positive screen x is east.
    let wind = (-angle.to_radians().sin() * speed / 40.).clamp(-1., 1.);
    let gust = (gust_kmh / 60.).clamp(0., 1.);
    let rain = match air {
        Air::Hurricane | Air::Tornado => 1.,
        Air::Tropical => 0.88,
        _ => rain_intensity(p, forecast, wet),
    };
    Some(Report {
        air,
        cloud,
        wind,
        gust,
        rain,
        temp_c,
        kp: None,
        alert: None,
        snow,
        thunder,
        forecast,
        expires,
    })
}

pub(super) fn fetch(point: &str, coords: (f64, f64), grid: &mut Grid, now: i64) -> Option<Report> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .max_redirects(0)
        .timeout_global(Some(Duration::from_secs(8)))
        .build()
        .into();
    let get = |url: &str| -> Option<Value> {
        let allowed = url.starts_with("https://api.weather.gov/")
            || url == "https://services.swpc.noaa.gov/products/noaa-planetary-k-index.json";
        if !allowed {
            return None;
        }
        agent
            .get(url)
            .header(
                "User-Agent",
                "Backmux/0.6.7 (https://github.com/RchGrav/backmux)",
            )
            .header("Accept", "application/geo+json, application/json")
            .call()
            .ok()?
            .body_mut()
            .with_config()
            .limit(4_000_000)
            .read_json()
            .ok()
    };

    // NOAA SWPC planetary K-index is global and applies even outside US NWS station grids.
    if grid.kp_until <= now && geomagnetic_latitude_deg(coords.0, coords.1).abs() >= 44.0 {
        if let Some(v) = get("https://services.swpc.noaa.gov/products/noaa-planetary-k-index.json") {
            grid.kp = parse_swpc_kp(&v).or(grid.kp);
            grid.kp_until = now + 1800;
        } else {
            grid.kp_until = now + 600;
        }
    }

    if grid.until <= now {
        let data = get(&format!("https://api.weather.gov/points/{point}"))?;
        let p = &data["properties"];
        grid.hourly = p["forecastHourly"].as_str()?.into();
        grid.station = p["observationStations"]
            .as_str()
            .and_then(get)
            .and_then(|v| {
                v["features"][0]["properties"]["stationIdentifier"]
                    .as_str()
                    .map(String::from)
            })
            .unwrap_or_default();
        grid.until = now + if grid.station.is_empty() { 900 } else { 86400 };
    }

    if grid.alert_until <= now {
        let alert_url = format!(
            "https://api.weather.gov/alerts/active?point={:.4},{:.4}",
            coords.0, coords.1
        );
        if let Some(v) = get(&alert_url) {
            grid.alert = parse_alerts(&v, now);
            grid.alert_until = now + 180;
        } else {
            grid.alert_until = now + 120;
        }
    }

    let observed = (!grid.station.is_empty())
        .then(|| {
            let url = format!(
                "https://api.weather.gov/stations/{}/observations/latest",
                grid.station
            );
            get(&url).and_then(|v| parse(&v["properties"], now, false))
        })
        .flatten();
    let mut report = select(observed, now, || get(&grid.hourly))?;
    report.alert = grid.alert;
    report.kp = grid.kp;
    if report.air == Air::Normal {
        if let Some(hint) = report.alert.and_then(|a| a.air_hint) {
            report.air = hint;
        }
    }
    Some(report)
}

// A station may be miles away and reporting the previous hour. Only
// override a stale dry reading for likely precipitation at the actual grid.
fn select(
    observed: Option<Report>,
    now: i64,
    hourly: impl FnOnce() -> Option<Value>,
) -> Option<Report> {
    if observed.is_some_and(|r| r.rain > 0. || r.snow || now - (r.expires - 5400) < 1200) {
        return observed;
    }
    let forecast = hourly().and_then(|v| {
        v["properties"]["periods"].as_array()?.iter().find_map(|p| {
            let r = parse(p, now, true)?;
            let likely = p["probabilityOfPrecipitation"]["value"]
                .as_f64()
                .unwrap_or_default()
                >= 70.;
            (observed.is_none() || (likely && (r.rain > 0. || r.snow))).then_some(r)
        })
    });
    forecast.or(observed)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rain_strength_direction_temperature_and_gusts() {
        for (angle, side) in [(90, -1.), (270, 1.), (0, 0.), (180, 0.)] {
            for (kind, level) in [("light", 0.2), ("moderate", 0.55), ("heavy", 1.)] {
                let p = serde_json::json!({"timestamp":"2026-01-01T12:00:00Z","icon":"/night/rain",
                "windDirection":{"value":angle},"windSpeed":{"value":20},
                "windGust":{"value":45,"unitCode":"wmoUnit:km_h-1"},
                "temperature":{"value":-3.5,"unitCode":"wmoUnit:degC"},
                "presentWeather":[{"weather":"rain","intensity":kind}]});
                let r = parse(&p, timestamp(&p["timestamp"]).unwrap(), false).unwrap();
                assert!((r.wind - side * 0.5).abs() < 0.001);
                assert!((r.gust - 0.75).abs() < 0.001);
                assert_eq!(r.temp_c, Some(-3.5));
                assert_eq!(r.rain, level);
            }
        }
        let p = serde_json::json!({"shortForecast":"Light Rain","windDirection":"W",
        "windSpeed":"5 to 15 mph","windGust":"30 mph",
        "temperature":50,"temperatureUnit":"F",
        "startTime":"2026-01-01T12:00:00Z",
        "endTime":"2026-01-01T13:00:00Z","icon":"/day/rain,90"});
        let r = parse(&p, timestamp(&p["startTime"]).unwrap(), true).unwrap();
        assert_eq!(r.rain, 0.2);
        assert!((r.temp_c.unwrap() - 10.0).abs() < 0.01);
        assert!(r.gust > 0.75);
        assert!((r.wind - 0.402).abs() < 0.001);
    }
    #[test]
    fn observation_and_forecast() {
        let p = serde_json::json!({"timestamp":"2026-01-01T12:00:00+00:00","icon":"https://api.weather.gov/icons/land/night/tsra?size=medium","windDirection":{"value":270},"windSpeed":{"value":20}});
        let now = timestamp(&p["timestamp"]).unwrap();
        let r = parse(&p, now, false).unwrap();
        assert!(r.thunder && r.rain > 0. && r.wind > 0.4);
        assert!(parse(&p, now + 6000, false).is_none());
        let p = serde_json::json!({"startTime":"2026-01-01T07:00:00-05:00","endTime":"2026-01-01T08:00:00-05:00","icon":"https://api.weather.gov/icons/land/day/snow,60"});
        assert!(parse(&p, now, true).unwrap().snow);
        assert!(parse(&p, now + 3600, true).is_none());
    }
    #[test]
    fn stale_dry_station_yields_to_likely_local_rain() {
        let dry = serde_json::json!({"timestamp":"2026-01-01T12:00:00Z","icon":"/night/bkn"});
        let now = timestamp(&dry["timestamp"]).unwrap();
        let obs = parse(&dry, now, false);
        let hour = |chance: u8| {
            Some(serde_json::json!({"properties":{"periods":[{
                "startTime":"2026-01-01T12:00:00Z","endTime":"2026-01-01T13:00:00Z",
                "icon":"/night/tsra,90","shortForecast":"Rain","probabilityOfPrecipitation":{"value":chance}
            }]}}))
        };
        assert!(!select(obs, now, || panic!()).unwrap().forecast);
        assert!(!select(obs, now + 1800, || hour(30)).unwrap().forecast);
        assert!(!select(obs, now + 1800, || None).unwrap().forecast);
        let r = select(obs, now + 1800, || hour(87)).unwrap();
        assert!(r.forecast && r.rain > 0. && !r.thunder);
    }
    #[test]
    #[ignore = "requires the NWS service"]
    fn live() {
        let now = unsafe { libc::time(std::ptr::null_mut()) } as i64;
        let r = fetch("38.8977,-77.0365", (38.8977, -77.0365), &mut Grid::default(), now).unwrap();
        eprintln!("{r:?}");
    }
}
