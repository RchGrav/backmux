//! Terminal zones. The panel supplies input and a snapshot of map ownership.
//! A confirmation applies only to the pair of terminals that prompted it.

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct Choice {
    source: i32,
    target: i32,
    owner: i32,
    pane: i32,
    open_panel: bool,
    yes: bool,
    apply: bool,
}

const SELECT: i32 = 0;
const TOGGLE: i32 = 1;
const ACCEPT: i32 = 2;
const YES: i32 = 3;

#[no_mangle]
pub extern "C" fn bm_zone_decide(
    mut choice: Choice,
    event: i32,
    current: i32,
    owner: i32,
    local: bool,
) -> Choice {
    if !(0..9).contains(&choice.target) || choice.source != current {
        return Choice::default();
    }
    choice.apply = false;
    match event {
        SELECT => {
            choice.yes = owner != 0 && local;
            choice.owner = if current == choice.target { 0 } else { owner };
            choice.apply = choice.owner == 0;
        }
        TOGGLE if choice.owner != 0 => choice.yes = !choice.yes,
        ACCEPT | YES if choice.owner != 0 && choice.owner == owner => {
            choice.apply = event == YES || choice.yes;
            choice.owner = 0;
        }
        _ => return Choice::default(),
    }
    choice
}

/// Splits and drops use the diagonal first, then the remaining two cells.
#[no_mangle]
pub extern "C" fn bm_free_subquad(occupied: u32) -> i32 {
    [0, 3, 1, 2]
        .into_iter()
        .find(|q| occupied & (1 << q) == 0)
        .unwrap_or(-1)
}

/// Search visible free homes first, then the rest of this zone.
#[no_mangle]
pub extern "C" fn bm_pull_home(free_homes: u64, visible: u64) -> i32 {
    let free = free_homes & ((1u64 << 36) - 1);
    let available = if free & visible != 0 {
        free & visible
    } else {
        free
    };
    for pane in 0..9 {
        let start = pane * 4;
        let q = bm_free_subquad(!(available >> start) as u32);
        if q >= 0 {
            return start + q;
        }
    }
    -1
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

#[derive(Default)]
pub struct Windows([Window; 9]);

/// # Safety
/// The console borrows the compositor's window table on the loop thread.
#[no_mangle]
pub unsafe extern "C" fn bm_zone_window(table: *const Windows, zone: i32) -> Window {
    table
        .as_ref()
        .and_then(|w| w.0.get(zone as usize))
        .copied()
        .unwrap_or_default()
}

/// # Safety
/// Only the owning compositor thread may update the table. No borrow escapes.
#[no_mangle]
pub unsafe extern "C" fn bm_zone_remember(table: *mut Windows, zone: i32, window: Window) -> bool {
    let Some(old) = table.as_mut().and_then(|w| w.0.get_mut(zone as usize)) else {
        return false;
    };
    if !(0..6).contains(&window.x)
        || !(0..6).contains(&window.y)
        || !(1..=6).contains(&window.width)
        || !(1..=6).contains(&window.height)
        || !(0..=6).contains(&window.shown_w)
        || !(0..=6).contains(&window.shown_h)
        || window.cols < 0
        || window.rows < 0
        || *old == window
    {
        return false;
    }
    *old = window;
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pull_prefers_visible_homes_and_falls_back_within_the_zone() {
        assert_eq!(bm_pull_home(0, u64::MAX), -1);
        assert_eq!(bm_pull_home(1 << 36, 0), -1);
        assert_eq!(bm_pull_home(0b1111_0001 | (1 << 8), 0b1110_0000), 7);
        assert_eq!(bm_pull_home(0b1110_0000 | (1 << 8), 0b1111), 7);
        assert_eq!(bm_pull_home(1 << 35, 0), 35);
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
            assert_eq!(bm_free_subquad(occupied), expected);
            occupied |= 1 << expected;
        }
        assert_eq!(bm_free_subquad(occupied), -1);
    }

    #[test]
    fn confirmation_checks_owners_and_defaults_by_location() {
        let request = Choice {
            target: 4,
            ..Choice::default()
        };
        assert!(bm_zone_decide(request, SELECT, 0, 0, false).apply);
        let local = bm_zone_decide(request, SELECT, 0, 17, true);
        assert!(local.yes && !local.apply);
        assert!(bm_zone_decide(local, ACCEPT, 0, 17, true).apply);
        let pending = bm_zone_decide(request, SELECT, 0, 17, false);
        assert!(!pending.apply);
        assert!(!bm_zone_decide(pending, ACCEPT, 0, 17, false).apply);
        assert!(!bm_zone_decide(pending, YES, 0, 18, false).apply);
        assert!(!bm_zone_decide(pending, YES, 2, 17, false).apply);
        let yes = bm_zone_decide(pending, TOGGLE, 0, 17, false);
        assert!(bm_zone_decide(yes, ACCEPT, 0, 17, false).apply);
    }
}
