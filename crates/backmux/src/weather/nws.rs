//! National Weather Service observations, with the current forecast hour as fallback.
use super::rain;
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
    pub rain: f32,
    pub snow: bool,
    pub snow_strength: u8,
    pub thunder: bool,
    pub forecast: bool,
    pub expires: i64,
    pub description: [u8; 32],
    pub fahrenheit: Option<f32>,
    pub kmh: Option<f32>,
}

#[derive(Default, Clone)]
pub(super) struct Grid {
    station: String,
    hourly: String,
    until: i64,
}

pub(super) fn timestamp(v: &Value) -> Option<i64> {
    let s = v.as_str()?;
    Some(crate::util::sys::parse_rfc3339_ms(s)? as i64 / 1000)
}

fn rain_intensity(p: &Value, forecast: bool, wet: bool) -> f32 {
    if let Some(items) = p["presentWeather"].as_array() {
        for item in items {
            if item["weather"] == "drizzle" {
                return rain::DRIZZLE;
            }
            if item["weather"] == "rain" {
                return match item["intensity"].as_str() {
                    Some("light") => rain::LIGHT,
                    Some("heavy") => rain::HEAVY,
                    _ => rain::MODERATE,
                };
            }
        }
    }
    let label = if forecast {
        "shortForecast"
    } else {
        "textDescription"
    };
    let desc = p[label].as_str().unwrap_or_default().to_ascii_lowercase();
    if desc.contains("no rain") || desc.contains("rain-free") {
        0.
    } else if desc.contains("drizzle") {
        rain::DRIZZLE
    } else if !wet && !desc.contains("rain") && !desc.contains("sprinkle") {
        0.
    } else if desc.contains("torrential") || desc.contains("downpour") {
        rain::TORRENT
    } else if desc.contains("heavy") {
        rain::HEAVY
    } else if desc.contains("light rain") || desc.contains("sprinkle") {
        rain::LIGHT
    } else {
        rain::MODERATE
    }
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
    let path = p["icon"].as_str().unwrap_or_default().split('?').next()?;
    let code = path
        .split("/day/")
        .nth(1)
        .or_else(|| path.split("/night/").nth(1))
        .or_else(|| {
            p["presentWeather"]
                .as_array()
                .filter(|v| !v.is_empty())
                .map(|_| "")
        })?
        .split([',', '/'])
        .next()?;
    let windy = code.starts_with("wind_");
    let code = code.strip_prefix("wind_").unwrap_or(code);
    let air = atmosphere(code, windy, p);
    let storm_icon = code.starts_with("tsra")
        || p["presentWeather"]
            .as_array()
            .is_some_and(|items| items.iter().any(|item| item["weather"] == "thunderstorm"));
    let thunder = storm_icon
        && (!forecast
            || p["shortForecast"]
                .as_str()
                .is_none_or(|text| text.to_ascii_lowercase().contains("thunder")));
    // Icon probabilities describe likelihood. Only reported intensity or
    // an explicit qualifier changes the snowfall and accumulation rates.
    let observation = p["presentWeather"].as_array().and_then(|items| {
        items.iter().find(|w| {
            matches!(
                w["weather"].as_str(),
                Some("snow" | "snow_grains" | "snow_showers")
            )
        })
    });
    let description = p[if forecast {
        "shortForecast"
    } else {
        "textDescription"
    }]
    .as_str()
    .unwrap_or_default()
    .to_ascii_lowercase();
    let intensity = observation
        .and_then(|w| w["intensity"].as_str())
        .unwrap_or_default();
    let snow_strength = if air == Air::Blizzard || description.contains("blizzard") {
        3
    } else if intensity == "heavy" || description.contains("heavy snow") {
        2
    } else if intensity == "light"
        || description.contains("light snow")
        || description.contains("flurr")
    {
        1
    } else {
        0
    };
    let snow = observation.is_some()
        || matches!(
            code,
            "snow" | "rain_snow" | "snow_sleet" | "snow_fzra" | "blizzard" | "sleet"
        );
    let wet = storm_icon
        || code.starts_with("rain")
        || matches!(
            code,
            "fzra" | "snow_fzra" | "hurricane" | "tropical_storm" | "tornado"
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
    let (speed, angle) = if forecast {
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
        (sum * 1.60934 / count.max(1) as f32, direction as f32 * 22.5)
    } else {
        let speed = p["windSpeed"]["value"].as_f64().unwrap_or_default() as f32;
        let factor = match p["windSpeed"]["unitCode"].as_str() {
            Some("wmoUnit:m_s-1") => 3.6,
            Some("wmoUnit:kt") => 1.852,
            _ => 1.,
        };
        (
            speed * factor,
            p["windDirection"]["value"].as_f64().unwrap_or_default() as f32,
        )
    };
    // NWS reports where wind comes from. Positive screen x is east.
    let wind = (-angle.to_radians().sin() * speed / 40.).clamp(-1., 1.);
    let rain = match air {
        Air::Hurricane | Air::Tornado => 1.,
        Air::Tropical => 0.88,
        _ => rain_intensity(p, forecast, wet),
    };
    Some(Report {
        air,
        cloud,
        wind,
        rain,
        snow,
        snow_strength,
        thunder,
        forecast,
        expires,
        description: super::alerts::text(
            p[if forecast {
                "shortForecast"
            } else {
                "textDescription"
            }]
            .as_str()
            .unwrap_or(""),
        ),
        fahrenheit: if forecast {
            p["temperature"].as_f64().map(|t| {
                if p["temperatureUnit"] == "C" {
                    t * 1.8 + 32.
                } else {
                    t
                }
            })
        } else {
            p["temperature"]["value"].as_f64().map(|t| t * 1.8 + 32.)
        }
        .map(|t| t as f32),
        kmh: (if forecast {
            p["windSpeed"].is_string()
        } else {
            p["windSpeed"]["value"].is_number()
        })
        .then_some(speed),
    })
}

pub(super) fn get(url: &str) -> Option<Value> {
    if !url.starts_with("https://api.weather.gov/") {
        return None;
    }
    let opts = crate::http_client::RequestOpts {
        timeout: Duration::from_secs(8),
        max_bytes: 4_000_000,
        ..Default::default()
    };
    crate::http_client::get_json(
        url,
        &[
            (
                "User-Agent",
                "Backmux/0.6.3 (https://github.com/RchGrav/backmux)",
            ),
            ("Accept", "application/geo+json"),
        ],
        &[],
        &opts,
    )
    .ok()
}

pub(super) fn fetch(point: &str, grid: &mut Grid, now: i64) -> Option<Report> {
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
    let observed = (!grid.station.is_empty())
        .then(|| {
            let url = format!(
                "https://api.weather.gov/stations/{}/observations/latest",
                grid.station
            );
            get(&url).and_then(|v| parse(&v["properties"], now, false))
        })
        .flatten();
    select(observed, now, || get(&grid.hourly))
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
    fn snow_intensity_is_independent_of_probability() {
        for (text, expected) in [
            ("Light Snow", 1),
            ("Flurries", 1),
            ("Snow", 0),
            ("Heavy Snow", 2),
            ("Blizzard", 3),
        ] {
            let p = serde_json::json!({"shortForecast":text, "icon":"/day/snow,90",
                 "startTime":"2026-01-01T12:00:00Z","endTime":"2026-01-01T13:00:00Z"});
            let r = parse(&p, timestamp(&p["startTime"]).unwrap(), true).unwrap();
            assert!(r.snow);
            assert_eq!(r.snow_strength, expected);
        }
        let p = serde_json::json!({"timestamp":"2026-01-01T12:00:00Z",
             "presentWeather":[{"weather":"snow","intensity":"heavy"}]});
        let r = parse(&p, timestamp(&p["timestamp"]).unwrap(), false).unwrap();
        assert!(r.snow);
        assert_eq!(r.snow_strength, 2);
    }

    #[test]
    fn rain_strength_and_direction() {
        for (angle, side) in [(90, -1.), (270, 1.), (0, 0.), (180, 0.)] {
            for (kind, level) in [("light", 0.2), ("moderate", 0.55), ("heavy", 0.8)] {
                let p = serde_json::json!({"timestamp":"2026-01-01T12:00:00Z","icon":"/night/rain",
                "windDirection":{"value":angle},"windSpeed":{"value":20},
                "presentWeather":[{"weather":"rain","intensity":kind}]});
                let r = parse(&p, timestamp(&p["timestamp"]).unwrap(), false).unwrap();
                assert!((r.wind - side * 0.5).abs() < 0.001);
                assert_eq!(r.rain, level);
            }
        }
        let p = serde_json::json!({"shortForecast":"Light Rain","windDirection":"W",
        "windSpeed":"5 to 15 mph","startTime":"2026-01-01T12:00:00Z",
        "endTime":"2026-01-01T13:00:00Z","icon":"/day/rain,90"});
        let r = parse(&p, timestamp(&p["startTime"]).unwrap(), true).unwrap();
        assert_eq!(r.rain, 0.2);
        assert!((r.wind - 0.402).abs() < 0.001);
    }
    #[test]
    fn observed_drizzle_and_forecast_downpour_have_distinct_rates() {
        let p = serde_json::json!({"timestamp":"2026-01-01T12:00:00Z",
            "presentWeather":[{"weather":"drizzle"}]});
        let now = timestamp(&p["timestamp"]).unwrap();
        assert_eq!(parse(&p, now, false).unwrap().rain, rain::DRIZZLE);
        for (description, level) in [
            ("No rain", 0.),
            ("Light Rain", rain::LIGHT),
            ("Rain", rain::MODERATE),
            ("Heavy Rain", rain::HEAVY),
            ("Torrential Rain", rain::TORRENT),
        ] {
            let p = serde_json::json!({"startTime":"2026-01-01T12:00:00Z",
                "endTime":"2026-01-01T13:00:00Z","icon":"/day/rain,90",
                "shortForecast":description});
            assert_eq!(parse(&p, now, true).unwrap().rain, level);
        }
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
        let r = fetch("38.8977,-77.0365", &mut Grid::default(), now).unwrap();
        eprintln!("{r:?}");
    }
}
