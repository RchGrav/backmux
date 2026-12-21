//! C-ABI stubs when optional `backmux` features (`ai`, `fx`) are disabled.
#![allow(dead_code)]

#[cfg(not(feature = "ai"))]
mod mcp_stubs {
    use std::ffi::{c_char, c_int, c_void};
    use std::ptr;

    unsafe fn set_disabled(err: *mut c_char, cap: usize) -> c_int {
        const MSG: &[u8] = b"MCP is not enabled in this build (FEAT_AI=0).\0";
        if !err.is_null() && cap > 0 {
            let n = MSG.len().min(cap);
            std::ptr::copy_nonoverlapping(MSG.as_ptr(), err.cast::<u8>(), n);
            *err.add(n - 1) = 0;
        }
        1
    }

    #[no_mangle]
    pub extern "C" fn bm_mcp_preference() -> *const c_char { c"".as_ptr() }
    #[no_mangle]
    pub unsafe extern "C" fn bm_mcp_check_direct(_: *const c_char, _: *const *const c_char, _: usize, err: *mut c_char, cap: usize) -> c_int {
        set_disabled(err, cap)
    }
    #[no_mangle]
    pub unsafe extern "C" fn bm_mcp_run_server(_: *const c_void, err: *mut c_char, cap: usize) -> c_int {
        set_disabled(err, cap)
    }
    #[no_mangle]
    pub unsafe extern "C" fn bm_mcp_registry_bytes(_: *mut *mut u8, len: *mut usize, err: *mut c_char, cap: usize) -> c_int {
        if !len.is_null() {
            *len = 0;
        }
        set_disabled(err, cap)
    }
    #[no_mangle]
    pub unsafe extern "C" fn bm_mcp_registry_add(_: *const c_char, _: *const c_char, _: *const c_char, _: *const *const c_char, _: usize, _: *const c_char, err: *mut c_char, cap: usize) -> c_int {
        set_disabled(err, cap)
    }
    #[no_mangle]
    pub unsafe extern "C" fn bm_mcp_registry_mode(_: *const c_char, _: *const c_char, err: *mut c_char, cap: usize) -> c_int {
        set_disabled(err, cap)
    }
    #[no_mangle]
    pub unsafe extern "C" fn bm_mcp_registry_remove(_: *const c_char, _: *const c_char, err: *mut c_char, cap: usize) -> c_int {
        set_disabled(err, cap)
    }
    #[no_mangle]
    pub unsafe extern "C" fn bm_mcp_dummy_unused() -> *const c_void { ptr::null() }
}

#[cfg(not(feature = "fx"))]
mod fx_stubs {
    use std::ffi::{c_char, c_void};
    use std::ptr;

    #[repr(C)]
    #[derive(Clone, Copy)]
    pub struct Rain { pub name: *const c_char, pub label: *const c_char, pub level: f32 }
    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    pub struct Sky {
        pub arc: f32, pub daylight: f32, pub cloud: f32, pub wind: f32, pub rain: f32,
        pub latitude: f32, pub sidereal: f32, pub moon: f32,
        pub snow: u8, pub thunder: u8, pub source: u8, pub air: u8,
    }
    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    pub struct Outlet { pub left: i32, pub head: f32, pub flow: f32, pub opening: f32, pub stream: [[u8; 14]; 4], pub travel: [f32; 14] }
    #[repr(C)]
    #[derive(Clone, Copy)]
    pub struct Water {
        pub depth: *const f32, pub cover: *const u8, pub foam: *const u8,
        pub sub_depth: *const u8, pub fx_dots: *const u8, pub fx_kind: *const u8, pub fx_tone: *const u8,
    }
    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    pub struct View { pub x: i32, pub y: i32, pub width: i32, pub height: i32, pub anchor: i32 }

    #[no_mangle] pub extern "C" fn bm_rain_index(_: *const c_char) -> i32 { -1 }
    #[no_mangle] pub extern "C" fn bm_rain_count() -> i32 { 0 }
    #[no_mangle] pub extern "C" fn bm_rain_option(_: i32) -> Rain { Rain { name: c"".as_ptr(), label: c"".as_ptr(), level: 0.0 } }
    #[no_mangle] pub extern "C" fn bm_weather_location(_: *const c_char, _: *mut c_char, _: usize) -> bool { false }
    #[no_mangle] pub extern "C" fn bm_local_sky(_: *const c_char, _: *mut c_void) -> Sky { Sky::default() }
    #[no_mangle] pub extern "C" fn bm_weather_button(_: *const c_void, _: bool, _: i64) -> i32 { 0 }
    #[no_mangle] pub extern "C" fn bm_weather_fd() -> i32 { -1 }
    #[no_mangle] pub extern "C" fn bm_weather_received() {}
    #[no_mangle] pub extern "C" fn bm_weather_ack(_: *const c_char) {}
    #[no_mangle] pub extern "C" fn bm_pool_create() -> *mut c_void { ptr::null_mut() }
    #[no_mangle] pub extern "C" fn bm_pool_free(_: *mut c_void) {}
    #[no_mangle] pub extern "C" fn bm_pool_ocean(_: *mut c_void) {}
    #[no_mangle] pub extern "C" fn bm_pool_anchor(_: *mut c_void, _: i32, _: i32, _: i32) {}
    #[no_mangle] pub extern "C" fn bm_pool_squall(_: *const c_void) -> f32 { 0.0 }
    #[no_mangle] pub extern "C" fn bm_pool_volume(_: *const c_void) -> f64 { 0.0 }
    #[no_mangle] pub extern "C" fn bm_pool_has_water(_: *const c_void) -> bool { false }
    #[no_mangle] pub extern "C" fn bm_pool_absorbed(_: *const c_void) -> f64 { 0.0 }
    #[no_mangle] pub extern "C" fn bm_pool_discharge(_: *mut c_void, _: *const u8, o: Outlet, _: *const c_void, _: usize) -> Outlet { o }
    #[no_mangle] pub extern "C" fn bm_pool_configure(_: *mut c_void, _: i32, _: i32, _: bool, _: f32, _: i32, _: f32, _: f32) {}
    #[no_mangle] pub extern "C" fn bm_pool_dividers(_: *mut c_void, _: *mut u8, _: i32, _: i32, _: *const c_void, _: usize, _: i32, _: i32) {}
    #[no_mangle] pub extern "C" fn bm_pool_step(_: *mut c_void, _: i32, _: i32, _: *const u8, _: *const u8) -> Water {
        Water { depth: ptr::null(), cover: ptr::null(), foam: ptr::null(), sub_depth: ptr::null(), fx_dots: ptr::null(), fx_kind: ptr::null(), fx_tone: ptr::null() }
    }
    #[no_mangle] pub extern "C" fn bm_pool_add(_: *mut c_void, _: i32, _: i32, _: f32) {}
    #[no_mangle] pub extern "C" fn bm_pool_impact(_: *mut c_void, _: i32, _: i32, _: f32, _: f32) {}
    #[no_mangle] pub extern "C" fn bm_pool_disturb(_: *mut c_void, _: i32, _: i32, _: f32, _: bool) {}
    #[no_mangle] pub extern "C" fn bm_camera_create() -> *mut c_void { ptr::null_mut() }
    #[no_mangle] pub extern "C" fn bm_camera_free(_: *mut c_void) {}
    #[no_mangle] pub extern "C" fn bm_camera_track(_: *mut c_void, _: *const c_void) {}
    #[no_mangle] pub extern "C" fn bm_camera_pan(_: *mut c_void, _: i32, _: i32) {}
    #[no_mangle] pub extern "C" fn bm_camera_frame(_: *mut c_void, _: i32, _: i32, _: i64, _: *const u8, _: bool) -> View { View::default() }
    #[no_mangle] pub extern "C" fn bm_scene_create(_: i32, _: u32) -> *mut c_void { ptr::null_mut() }
    #[no_mangle] pub extern "C" fn bm_scene_free(_: *mut c_void) {}
    #[no_mangle] pub extern "C" fn bm_scene_set_sky(_: *mut c_void, _: Sky) {}
    #[no_mangle] pub extern "C" fn bm_scene_set_life(_: *mut c_void, _: bool) {}
    #[no_mangle] pub extern "C" fn bm_scene_disturb(_: *mut c_void, _: i32, _: i32) {}
    #[no_mangle] pub extern "C" fn bm_scene_stars(_: *mut c_void, _: Sky, _: u16, _: u16, _: f32) -> *const c_void { ptr::null() }
    #[no_mangle] pub extern "C" fn bm_scene_advance(_: *mut c_void, _: i32, _: i32, _: *const u8, _: *const f32, _: u32) -> *const c_void { ptr::null() }
    #[no_mangle] pub extern "C" fn bm_dust_create(_: i32, _: i32, _: *const c_void, _: u32) -> *mut c_void { ptr::null_mut() }
    #[no_mangle] pub extern "C" fn bm_dust_draw(_: *mut c_void, _: f32) -> *const c_void { ptr::null() }
    #[no_mangle] pub extern "C" fn bm_dust_free(_: *mut c_void) {}
}
