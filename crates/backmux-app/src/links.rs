//! Linked-machine display colors and helpers shared with the C console.
use libc::c_int;

/// Readable 256-color foregrounds on dark terminal backgrounds:
/// blue, orange, purple, teal, red, green, pink, brown.
const LINK_FG_PALETTE: [c_int; 8] = [75, 209, 177, 44, 203, 114, 212, 180];

/// Return the foreground palette index for a linked machine color slot.
/// Out-of-range slots fall back to blue (index 0).
#[no_mangle]
pub extern "C" fn bm_link_color_fg(color: c_int) -> c_int {
    let idx = if (0..LINK_FG_PALETTE.len() as c_int).contains(&color) {
        color as usize
    } else {
        0
    };
    LINK_FG_PALETTE[idx]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn palette_maps_all_eight_slots_and_defaults_to_blue() {
        assert_eq!(bm_link_color_fg(0), 75);
        assert_eq!(bm_link_color_fg(1), 209);
        assert_eq!(bm_link_color_fg(2), 177);
        assert_eq!(bm_link_color_fg(3), 44);
        assert_eq!(bm_link_color_fg(4), 203);
        assert_eq!(bm_link_color_fg(5), 114);
        assert_eq!(bm_link_color_fg(6), 212);
        assert_eq!(bm_link_color_fg(7), 180);
        assert_eq!(bm_link_color_fg(-1), 75);
        assert_eq!(bm_link_color_fg(8), 75);
        assert_eq!(bm_link_color_fg(999), 75);
    }
}
