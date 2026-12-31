//! Linked-machine display colors shared with the C console.
//! Implemented in Blood (`blood/map/src/zones_cabi.blood` + `blood/cabi/src/layout_abi.blood`).

#[cfg(test)]
mod tests {
    use crate::blood_abi::bm_link_color_fg;

    #[test]
    fn palette_maps_all_eight_slots_and_defaults_to_blue() {
        unsafe {
            assert_eq!(bm_link_color_fg(0), 75);
            assert_eq!(bm_link_color_fg(1), 209);
            assert_eq!(bm_link_color_fg(2), 177);
            assert_eq!(bm_link_color_fg(3), 44);
            assert_eq!(bm_link_color_fg(4), 203);
            assert_eq!(bm_link_color_fg(5), 114);
            assert_eq!(bm_link_color_fg(6), 212);
            assert_eq!(bm_link_color_fg(7), 180);
            assert_eq!(bm_link_color_fg(8), 75);
            assert_eq!(bm_link_color_fg(u8::MAX), 75);
        }
    }
}
