//! A place on the bar for a button the user has dragged out of the row.
//! The other buttons keep their places, so it takes the nearest free one.
use crate::bar::BarItemOut;
use std::slice;

/// The left column nearest to `want` where `width` columns are free, with a
/// blank column on both sides. The bar starts at column 1.
fn free_spot(placed: &[BarItemOut], tcols: i32, width: i32, want: i32) -> Option<i32> {
    let clear = |x: i32| placed.iter().all(|b| x + width < i32::from(b.x0) || x > i32::from(b.x1));
    (1..=tcols - width).filter(|&x| clear(x)).min_by_key(|x| (x - want).abs())
}

/// -1 when the bar has no room for it.
///
/// # Safety
/// `placed` points to `count` items, or is null when there are none.
#[no_mangle]
pub unsafe extern "C" fn bm_bar_free_spot(placed: *const BarItemOut, count: usize, tcols: i32, width: i32, want: i32) -> i32 {
    let items = if placed.is_null() { &[] } else { slice::from_raw_parts(placed, count) };
    free_spot(items, tcols, width, want).unwrap_or(-1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn button(x0: u16, x1: u16) -> BarItemOut {
        BarItemOut { x0, x1, slot_index: 0, group: 0, action: 0, payload: 0, flags: 0 }
    }

    #[test]
    fn a_dragged_button_takes_the_nearest_free_columns() {
        let bar = [button(1, 4), button(5, 11), button(40, 48), button(70, 79)];
        assert_eq!(free_spot(&bar, 80, 7, 25), Some(25));
        assert_eq!(free_spot(&bar, 80, 7, 0), Some(12), "beside the left buttons");
        assert_eq!(free_spot(&bar, 80, 7, 38), Some(32), "in front of the middle one");
        assert_eq!(free_spot(&bar, 80, 7, 44), Some(49), "behind the middle one");
        assert_eq!(free_spot(&bar, 80, 7, 500), Some(62), "beside the right buttons");
        assert_eq!(free_spot(&[button(0, 20)], 24, 7, 10), None);
        assert_eq!(free_spot(&[], 8, 7, 0), Some(1), "the bar starts at column 1");
        assert_eq!(free_spot(&[], 7, 7, 3), None);
    }
}
