//! FluiTTY 1.0 RC2 §5 & §8.2: `C¹`-continuous Hermite zoom pose & maximize
//! policy state machine (`KeepResolution` vs `FitApplication`, `V06`).
//! Implemented in Blood (`blood/receiver/src/zoom_motion.blood` + `blood/cabi/src/viewport_abi.blood`).
#![allow(dead_code)]

use crate::blood_abi;
use libc::c_char;
use std::cell::RefCell;

#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ZoomPolicy {
    KeepResolution = 0,
    FitApplication = 1,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ZoomRect {
    pub r0: i32,
    pub c0: i32,
    pub r1: i32,
    pub c1: i32,
}

thread_local! {
    static ZOOM_MOTION_PANE_ID: RefCell<[u8; 256]> = const { RefCell::new([0u8; 256]) };
}

/// Borrowed C string getter backed by Blood's `bm_blood_zoom_motion_pane_id_copy`.
#[no_mangle]
pub unsafe extern "C" fn bm_zoom_motion_pane_id(h: u64) -> *const c_char {
    ZOOM_MOTION_PANE_ID.with(|cell| {
        let mut buf = cell.borrow_mut();
        buf[0] = 0;
        let _ = blood_abi::bm_blood_zoom_motion_pane_id_copy(h, buf.as_mut_ptr(), buf.len());
        buf.as_ptr().cast::<c_char>()
    })
}

#[cfg(test)]
pub struct BmZoomMotion(u64);

#[cfg(test)]
impl BmZoomMotion {
    pub fn new(policy: ZoomPolicy) -> Self {
        let h = unsafe { blood_abi::bm_zoom_motion_new() };
        unsafe { blood_abi::bm_zoom_motion_set_policy(h, policy as u8) };
        Self(h)
    }

    pub fn is_active(&self) -> bool {
        unsafe { blood_abi::bm_zoom_motion_active(self.0) }
    }

    pub fn begin(
        &mut self,
        pane_id: &str,
        from_if_idle: ZoomRect,
        target: ZoomRect,
        now_ms: i64,
        duration_ms: f64,
    ) {
        let c_id = std::ffi::CString::new(pane_id).unwrap();
        unsafe {
            blood_abi::bm_zoom_motion_begin(
                self.0,
                c_id.as_ptr(),
                from_if_idle,
                target,
                now_ms,
                duration_ms,
            );
        }
    }

    pub fn sample_f64(&self, now_ms: i64) -> ([f64; 4], [f64; 4]) {
        let mut p = [0.0f64; 4];
        let mut v = [0.0f64; 4];
        unsafe {
            let _ = blood_abi::bm_blood_zoom_motion_sample_f64(
                self.0,
                now_ms,
                p.as_mut_ptr(),
                p.len(),
                v.as_mut_ptr(),
                v.len(),
            );
        }
        (p, v)
    }

    pub fn sample(&mut self, now_ms: i64) -> Option<ZoomRect> {
        let mut out = ZoomRect::default();
        unsafe { blood_abi::bm_zoom_motion_sample(self.0, now_ms, &mut out).then_some(out) }
    }

    pub fn take_settled_fit(&mut self, cur_cols: u16, cur_rows: u16) -> Option<(u16, u16)> {
        let mut c = 0u16;
        let mut r = 0u16;
        unsafe {
            blood_abi::bm_zoom_motion_take_settled_fit(self.0, cur_cols, cur_rows, &mut c, &mut r)
                .then_some((c, r))
        }
    }
}

#[cfg(test)]
impl Drop for BmZoomMotion {
    fn drop(&mut self) {
        unsafe { blood_abi::bm_zoom_motion_free(self.0) };
    }
}
