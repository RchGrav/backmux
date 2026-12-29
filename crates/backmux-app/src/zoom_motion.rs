//! FluiTTY 1.0 RC2 §5 & §8.2: `C¹`-continuous Hermite zoom pose & maximize
//! policy state machine (`KeepResolution` vs `FitApplication`, `V06`).

use crate::fixed_id::FixedId;
use libc::c_char;
use std::ffi::CStr;

const EMPTY_CSTR: &CStr = c"";

#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ZoomPolicy {
    KeepResolution = 0,
    FitApplication = 1,
}

impl ZoomPolicy {
    pub const fn from_u8(v: u8) -> Self {
        if v == 1 {
            Self::FitApplication
        } else {
            Self::KeepResolution
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ZoomRect {
    pub r0: i32,
    pub c0: i32,
    pub r1: i32,
    pub c1: i32,
}

impl ZoomRect {
    pub fn cols(self) -> u16 {
        (self.c1 - self.c0).max(1) as u16
    }

    pub fn rows(self) -> u16 {
        (self.r1 - self.r0).max(1) as u16
    }
}

/// 1D cubic Hermite segment reducing to `q(u) = 3u² - 2u³` for rest-to-rest
/// (`v0 == 0, v1 == 0`) and preserving exact `(pos, vel)` on interruption (§8.2).
#[derive(Clone, Copy, Debug, Default)]
struct Hermite1D {
    p0: f64,
    v0: f64,
    p1: f64,
}

impl Hermite1D {
    fn eval(self, elapsed_ms: f64, duration_ms: f64) -> (f64, f64) {
        if duration_ms <= 0.0 || elapsed_ms >= duration_ms {
            return (self.p1, 0.0);
        }
        if elapsed_ms <= 0.0 {
            return (self.p0, self.v0);
        }
        let u = (elapsed_ms / duration_ms).clamp(0.0, 1.0);
        let u2 = u * u;
        let u3 = u2 * u;
        let h00 = 2.0 * u3 - 3.0 * u2 + 1.0;
        let h10 = u3 - 2.0 * u2 + u;
        let h01 = -2.0 * u3 + 3.0 * u2;
        let m0 = self.v0 * duration_ms;
        let pos = h00 * self.p0 + h10 * m0 + h01 * self.p1;
        let dh00 = 6.0 * u2 - 6.0 * u;
        let dh10 = 3.0 * u2 - 4.0 * u + 1.0;
        let dh01 = -6.0 * u2 + 6.0 * u;
        let vel = (dh00 * self.p0 + dh10 * m0 + dh01 * self.p1) / duration_ms;
        (pos, vel)
    }
}

pub struct BmZoomMotion {
    policy: ZoomPolicy,
    pane_id: FixedId,
    tracks: [Hermite1D; 4],
    target: ZoomRect,
    start_ms: i64,
    duration_ms: f64,
    active: bool,
    pending_settle: bool,
}

impl BmZoomMotion {
    pub fn new(policy: ZoomPolicy) -> Self {
        Self {
            policy,
            pane_id: FixedId::EMPTY,
            tracks: [Hermite1D::default(); 4],
            target: ZoomRect::default(),
            start_ms: 0,
            duration_ms: 0.0,
            active: false,
            pending_settle: false,
        }
    }

    pub const fn policy(&self) -> ZoomPolicy {
        self.policy
    }

    pub fn set_policy(&mut self, policy: ZoomPolicy) {
        self.policy = policy;
    }

    pub const fn is_active(&self) -> bool {
        self.active
    }

    pub fn cancel(&mut self) {
        self.active = false;
        self.pending_settle = false;
        self.pane_id.clear();
    }

    pub fn begin(
        &mut self,
        pane_id: &str,
        from_if_idle: ZoomRect,
        target: ZoomRect,
        now_ms: i64,
        duration_ms: f64,
    ) {
        if pane_id.is_empty() {
            self.cancel();
            return;
        }
        let targets = [
            f64::from(target.r0),
            f64::from(target.c0),
            f64::from(target.r1),
            f64::from(target.c1),
        ];
        if self.active && self.pane_id == pane_id {
            let elapsed = (now_ms - self.start_ms).max(0) as f64;
            for (track, &target_value) in self.tracks.iter_mut().zip(&targets) {
                let (p_cur, v_cur) = track.eval(elapsed, self.duration_ms);
                *track = Hermite1D {
                    p0: p_cur,
                    v0: v_cur,
                    p1: target_value,
                };
            }
        } else {
            let starts = [
                f64::from(from_if_idle.r0),
                f64::from(from_if_idle.c0),
                f64::from(from_if_idle.r1),
                f64::from(from_if_idle.c1),
            ];
            for ((track, &start_value), &target_value) in
                self.tracks.iter_mut().zip(&starts).zip(&targets)
            {
                *track = Hermite1D {
                    p0: start_value,
                    v0: 0.0,
                    p1: target_value,
                };
            }
        }
        self.pane_id.set(pane_id);
        self.target = target;
        self.start_ms = now_ms;
        self.duration_ms = duration_ms.max(0.0);
        let same_pose = !self.active && from_if_idle == target;
        self.active = self.duration_ms > 0.0 && !same_pose;
        self.pending_settle = true;
    }

    pub fn sample_f64(&self, now_ms: i64) -> ([f64; 4], [f64; 4]) {
        let elapsed = (now_ms - self.start_ms).max(0) as f64;
        let mut p = [0.0; 4];
        let mut v = [0.0; 4];
        for i in 0..4 {
            let (pi, vi) = self.tracks[i].eval(elapsed, self.duration_ms);
            p[i] = pi;
            v[i] = vi;
        }
        (p, v)
    }

    pub fn sample(&mut self, now_ms: i64) -> Option<ZoomRect> {
        if !self.active {
            return None;
        }
        let elapsed = (now_ms - self.start_ms).max(0) as f64;
        if elapsed >= self.duration_ms {
            self.active = false;
            return None;
        }
        let (p, _) = self.sample_f64(now_ms);
        Some(ZoomRect {
            r0: p[0].round() as i32,
            c0: p[1].round() as i32,
            r1: p[2].round() as i32,
            c1: p[3].round() as i32,
        })
    }

    pub fn take_settled_fit(
        &mut self,
        current_committed_cols: u16,
        current_committed_rows: u16,
    ) -> Option<(u16, u16)> {
        if self.active || !self.pending_settle {
            return None;
        }
        self.pending_settle = false;
        if self.policy == ZoomPolicy::KeepResolution {
            return None;
        }
        let cols = self.target.cols();
        let rows = self.target.rows();
        if cols == current_committed_cols && rows == current_committed_rows {
            None
        } else {
            Some((cols, rows))
        }
    }
}

#[no_mangle]
pub extern "C" fn bm_zoom_motion_new() -> *mut BmZoomMotion {
    Box::into_raw(Box::new(BmZoomMotion::new(ZoomPolicy::FitApplication)))
}

#[no_mangle]
pub unsafe extern "C" fn bm_zoom_motion_free(zm: *mut BmZoomMotion) {
    if !zm.is_null() {
        drop(Box::from_raw(zm));
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_zoom_motion_set_policy(zm: *mut BmZoomMotion, policy: u8) {
    if let Some(z) = zm.as_mut() {
        z.set_policy(ZoomPolicy::from_u8(policy));
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_zoom_motion_policy(zm: *const BmZoomMotion) -> u8 {
    zm.as_ref()
        .map_or(ZoomPolicy::FitApplication as u8, |z| z.policy() as u8)
}

#[no_mangle]
pub unsafe extern "C" fn bm_zoom_motion_begin(
    zm: *mut BmZoomMotion,
    pane_id: *const c_char,
    from_if_idle: ZoomRect,
    target: ZoomRect,
    now_ms: i64,
    duration_ms: f64,
) {
    let Some(z) = zm.as_mut() else {
        return;
    };
    let id = if pane_id.is_null() {
        ""
    } else {
        CStr::from_ptr(pane_id).to_str().unwrap_or("")
    };
    z.begin(id, from_if_idle, target, now_ms, duration_ms);
}

#[no_mangle]
pub unsafe extern "C" fn bm_zoom_motion_sample(
    zm: *mut BmZoomMotion,
    now_ms: i64,
    out_rect: *mut ZoomRect,
) -> bool {
    let Some(z) = zm.as_mut() else {
        return false;
    };
    let Some(r) = z.sample(now_ms) else {
        return false;
    };
    if !out_rect.is_null() {
        *out_rect = r;
    }
    true
}

#[no_mangle]
pub unsafe extern "C" fn bm_zoom_motion_active(zm: *const BmZoomMotion) -> bool {
    zm.as_ref().is_some_and(BmZoomMotion::is_active)
}

#[no_mangle]
pub unsafe extern "C" fn bm_zoom_motion_pane_id(zm: *const BmZoomMotion) -> *const c_char {
    match zm.as_ref() {
        Some(z) if !z.pane_id.is_empty() => z.pane_id.as_c_ptr(),
        _ => EMPTY_CSTR.as_ptr(),
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_zoom_motion_cancel(zm: *mut BmZoomMotion) {
    if let Some(z) = zm.as_mut() {
        z.cancel();
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_zoom_motion_take_settled_fit(
    zm: *mut BmZoomMotion,
    current_committed_cols: u16,
    current_committed_rows: u16,
    out_cols: *mut u16,
    out_rows: *mut u16,
) -> bool {
    let Some(z) = zm.as_mut() else {
        return false;
    };
    let Some((c, r)) = z.take_settled_fit(current_committed_cols, current_committed_rows) else {
        return false;
    };
    if !out_cols.is_null() {
        *out_cols = c;
    }
    if !out_rows.is_null() {
        *out_rows = r;
    }
    true
}
