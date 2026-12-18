//! Relative rainfall drives particle emission. These values are visual
//! intensities, not measurements of precipitation in millimetres per hour.
use std::ffi::{c_char, CStr};

pub(super) const DRIZZLE: f32 = 0.08;
pub(super) const LIGHT: f32 = 0.2;
pub(super) const MODERATE: f32 = 0.55;
pub(super) const HEAVY: f32 = 0.8;
pub(super) const TORRENT: f32 = 1.;

const OPTIONS: &[(&CStr, &CStr, f32)] = &[
    (c"bands", c"Varying", MODERATE),
    (c"report", c"Weather report", 0.),
    (c"drizzle", c"Drizzle", DRIZZLE),
    (c"light", c"Light", LIGHT),
    (c"moderate", c"Moderate", MODERATE),
    (c"heavy", c"Heavy", HEAVY),
    (c"torrent", c"Torrential", TORRENT),
];

#[repr(C)]
struct Rain {
    name: *const c_char,
    label: *const c_char,
    level: f32,
}

#[no_mangle]
unsafe extern "C" fn bm_rain_index(name: *const c_char) -> i32 {
    let key = CStr::from_ptr(name);
    OPTIONS
        .iter()
        .position(|o| o.0 == key)
        .map_or(-1, |i| i as i32)
}

#[no_mangle]
extern "C" fn bm_rain_option(index: i32) -> Rain {
    let (name, label, level) = OPTIONS[index.rem_euclid(OPTIONS.len() as i32) as usize];
    Rain {
        name: name.as_ptr(),
        label: label.as_ptr(),
        level,
    }
}

#[no_mangle]
extern "C" fn bm_rain_count() -> i32 {
    OPTIONS.len() as i32
}
