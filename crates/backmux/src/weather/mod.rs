//! Inert compatibility stubs for retired weather physics and NWS polling.
//! Preserves `backmux config set/get fx-location` validation without starting
//! background threads, network requests, or Braille overlays.

use std::ffi::{c_char, CStr};

fn valid_location_str(raw: &str) -> Option<String> {
    let s = raw.trim();
    if s.is_empty() || s.len() >= 64 || s.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return None;
    }
    if s.eq_ignore_ascii_case("auto") {
        return Some("auto".to_string());
    }
    if s.eq_ignore_ascii_case("off") {
        return Some("off".to_string());
    }
    if let Some((a, b)) = s.split_once(',') {
        if let (Ok(lat), Ok(lon)) = (a.trim().parse::<f64>(), b.trim().parse::<f64>()) {
            if lat.is_finite()
                && lon.is_finite()
                && (-90.0..=90.0).contains(&lat)
                && (-180.0..=180.0).contains(&lon)
            {
                return Some(format!("{},{}", a.trim(), b.trim()));
            }
            return None;
        }
    }
    Some(s.to_string())
}

#[no_mangle]
pub unsafe extern "C" fn bm_weather_location(
    input: *const c_char,
    out: *mut c_char,
    cap: usize,
) -> bool {
    if input.is_null() || out.is_null() || cap == 0 {
        return false;
    }
    let Ok(raw) = CStr::from_ptr(input).to_str() else {
        return false;
    };
    let Some(norm) = valid_location_str(raw) else {
        return false;
    };
    let bytes = norm.as_bytes();
    if bytes.len() + 1 > cap {
        return false;
    }
    std::ptr::copy_nonoverlapping(bytes.as_ptr(), out.cast(), bytes.len());
    *out.add(bytes.len()) = 0;
    true
}

#[no_mangle]
pub extern "C" fn bm_weather_fd() -> i32 {
    -1
}

#[no_mangle]
pub extern "C" fn bm_weather_received() {}

#[no_mangle]
pub extern "C" fn bm_weather_ack(_id: *const c_char) {}

#[no_mangle]
pub extern "C" fn bm_weather_button(
    _details: *const std::ffi::c_void,
    _weather: bool,
    _now_ms: i64,
) -> i32 {
    0
}

#[no_mangle]
pub unsafe extern "C" fn bm_rain_index(name: *const c_char) -> i32 {
    if name.is_null() {
        return -1;
    }
    match CStr::from_ptr(name).to_str().unwrap_or("") {
        "bands" => 0,
        "report" => 1,
        "drizzle" => 2,
        "light" => 3,
        "moderate" => 4,
        "heavy" => 5,
        "torrent" => 6,
        _ => -1,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn weather_location_stub_validates_coordinates_and_off() {
        assert_eq!(valid_location_str("off").as_deref(), Some("off"));
        assert_eq!(valid_location_str("auto").as_deref(), Some("auto"));
        assert_eq!(valid_location_str("02139").as_deref(), Some("02139"));
        assert_eq!(valid_location_str("Cambridge, MA").as_deref(), Some("Cambridge, MA"));
        assert_eq!(valid_location_str("40,-75").as_deref(), Some("40,-75"));
        assert_eq!(valid_location_str("30,181"), None);
        assert_eq!(valid_location_str(""), None);
    }
}
