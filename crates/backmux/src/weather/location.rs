//! Resolve the console host's approximate location without persisting an IP or coordinates.
use serde_json::Value;
use std::time::Duration;

pub(super) type Point = (f64, f64);

pub(super) fn coordinates(s: &str) -> Option<Point> {
    let (lat, lon) = s.split_once(',')?;
    valid(lat.parse().ok()?, lon.parse().ok()?)
}

fn valid(lat: f64, lon: f64) -> Option<Point> {
    (lat.abs() <= 90. && lon.abs() <= 180.).then_some((lat, lon))
}

fn decode(v: &Value) -> Option<Point> {
    if v["success"] == false {
        return None;
    }
    if let Some(loc) = v["loc"].as_str() {
        return coordinates(loc);
    }
    valid(v["latitude"].as_f64()?, v["longitude"].as_f64()?)
}

pub(super) fn discover() -> Option<Point> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .max_redirects(0)
        .timeout_global(Some(Duration::from_secs(5)))
        .build()
        .into();
    ["https://ipwho.is/", "https://ipinfo.io/json"]
        .into_iter()
        .find_map(|url| {
            let v: Value = agent
                .get(url)
                .header("User-Agent", "Backmux (https://github.com/RchGrav/backmux)")
                .call()
                .ok()?
                .body_mut()
                .with_config()
                .limit(65536)
                .read_json()
                .ok()?;
            decode(&v)
        })
}

#[test]
fn responses() {
    use serde_json::json;
    assert_eq!(
        decode(&json!({"latitude":42.2,"longitude":-71.1,"success":true})),
        Some((42.2, -71.1))
    );
    assert_eq!(decode(&json!({"loc":"-37.1,144.2"})), Some((-37.1, 144.2)));
    for v in [
        json!({"success":false,"latitude":0,"longitude":0}),
        json!({"loc":"91,3"}),
        json!({"loc":"NaN,0"}),
        json!({}),
    ] {
        assert!(decode(&v).is_none());
    }
}

fn normalize(input: &str) -> Option<String> {
    let s = input.trim();
    if matches!(s, "auto" | "off") || (s.len() == 5 && s.bytes().all(|c| c.is_ascii_digit())) {
        return Some(s.into());
    }
    if let Some((a, b)) = coordinates(s) {
        return Some(format!("{a:.4},{b:.4}"));
    }
    let mut parts = s.split(',');
    let place = parts.next()?.trim();
    let name = |v: &str| {
        v.chars().filter(|c| c.is_alphabetic()).count() >= 2
            && v.chars().all(|c| c.is_alphabetic() || " .'-".contains(c))
    };
    if !name(place)
        || parts.next().is_some_and(|state| !name(state.trim()))
        || parts.next().is_some()
    {
        return None;
    }
    Some(s.into())
}

#[no_mangle]
unsafe extern "C" fn bm_weather_location(
    input: *const libc::c_char,
    out: *mut u8,
    capacity: usize,
) -> bool {
    let Ok(s) = std::ffi::CStr::from_ptr(input).to_str() else {
        return false;
    };
    let Some(value) = normalize(s) else {
        return false;
    };
    if value.len() >= capacity.min(64) {
        return false;
    }
    std::ptr::copy_nonoverlapping(value.as_ptr(), out, value.len());
    *out.add(value.len()) = 0;
    true
}

fn result(v: &Value, query: &str) -> Option<(Point, String)> {
    let item = v["results"].as_array()?.iter().find(|r| {
        if r["country_code"] != "US" {
            return false;
        }
        if query.bytes().all(|b| b.is_ascii_digit()) {
            return r["postcodes"]
                .as_array()
                .is_some_and(|codes| codes.iter().any(|s| s == query));
        }
        let city = query.split(',').next().unwrap_or("").trim();
        r["name"]
            .as_str()
            .is_some_and(|n| n.to_lowercase() == city.to_lowercase())
    })?;
    Some((
        decode(item)?,
        format!("{}, {}", item["name"].as_str()?, item["admin1"].as_str()?),
    ))
}

pub(super) fn geocode(query: &str) -> Option<(Point, String)> {
    let query = normalize(query)?;
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .max_redirects(0)
        .timeout_global(Some(Duration::from_secs(6)))
        .build()
        .into();
    let v: Value = agent
        .get("https://geocoding-api.open-meteo.com/v1/search")
        .query("name", &query)
        .query("countryCode", "US")
        .query("count", "10")
        .call()
        .ok()?
        .body_mut()
        .with_config()
        .limit(65536)
        .read_json()
        .ok()?;
    result(&v, &query)
}

#[test]
fn place_and_zip() {
    for bad in [
        "91,0",
        "30,181",
        "30",
        "nan,42",
        "\n",
        "New\nYork",
        "0213",
        "A,3",
    ] {
        assert_eq!(normalize(bad), None);
    }
    let v = serde_json::json!({"results":[{"name":"Cambridge","admin1":"Massachusetts","country_code":"US","latitude":42.37,"longitude":-71.1,"postcodes":["02139"]}]});
    for query in ["Cambridge", "Cambridge, MA", "02139"] {
        assert_eq!(
            result(&v, &normalize(query).unwrap()).unwrap().0,
            (42.37, -71.1)
        );
    }
    assert!(result(&v, "02138").is_none());
    assert!(result(&v, "Camb").is_none());
    assert!(result(&Value::Null, "02139").is_none());
}
