//! Terminal zones. Implemented in Blood (`blood/map/src/zones_cabi.blood` +
//! `blood/cabi/src/layout_abi.blood`).

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct Choice {
    pub source: i32,
    pub target: i32,
    pub owner: i32,
    pub pane: i32,
    pub open_panel: bool,
    pub yes: bool,
    pub apply: bool,
}

/// Window geometry is zone-relative. A zero width means no prior visit.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
#[repr(C)]
pub struct Window {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub cols: i32,
    pub rows: i32,
    pub pid: i32,
    pub shown_w: i32,
    pub shown_h: i32,
    pub grid: bool,
}

#[repr(C)]
#[derive(Default)]
pub struct Windows(pub [Window; 9]);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blood_abi::{
        bm_free_subquad, bm_pull_home, bm_zone_decide, bm_zone_remember, bm_zone_window,
    };

    const SELECT: i32 = 0;

    #[test]
    fn pull_prefers_visible_homes_and_falls_back_within_the_zone() {
        unsafe {
            assert_eq!(bm_pull_home(0, u64::MAX), -1);
            assert_eq!(bm_pull_home(1 << 36, 0), -1);
            assert_eq!(bm_pull_home(0b1111_0001 | (1 << 8), 0b1110_0000), 7);
            assert_eq!(bm_pull_home(0b1110_0000 | (1 << 8), 0b1111), 7);
            assert_eq!(bm_pull_home(1 << 35, 0), 35);
        }
    }

    #[test]
    fn each_zone_retains_its_requested_size() {
        let mut table = Windows::default();
        let wide = Window {
            x: 1,
            width: 5,
            height: 2,
            shown_w: 3,
            ..Window::default()
        };
        let small = Window {
            width: 1,
            height: 1,
            ..Window::default()
        };
        unsafe {
            assert!(bm_zone_remember(&mut table, 0, wide));
            assert!(bm_zone_remember(&mut table, 1, small));
            assert!(!bm_zone_remember(&mut table, 1, small));
            assert_eq!(bm_zone_window(&table, 0), wide);
            assert_eq!(bm_zone_window(&table, 1), small);
        }
    }

    #[test]
    fn split_order_and_full_pane() {
        let mut occupied = 0;
        for expected in [0, 3, 1, 2] {
            assert_eq!(unsafe { bm_free_subquad(occupied) }, expected);
            occupied |= 1 << expected;
        }
        assert_eq!(unsafe { bm_free_subquad(occupied) }, -1);
    }

    #[test]
    fn confirmation_checks_owners_and_defaults_by_location() {
        let request = Choice {
            target: 4,
            ..Choice::default()
        };
        unsafe {
            assert!(bm_zone_decide(request, SELECT, 0, 0, false).apply);
            let local = bm_zone_decide(request, SELECT, 0, 17, true);
            assert!(local.apply && local.owner == 0);
            let remote = bm_zone_decide(request, SELECT, 0, 17, false);
            assert!(remote.apply && remote.owner == 0);
        }
    }
}
