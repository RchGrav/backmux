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
