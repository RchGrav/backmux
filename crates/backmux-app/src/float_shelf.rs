//! Unit tests for Blood's `bm_float_*` and `bm_shelf_*` C ABI exports.

#[cfg(test)]
mod tests {
    use crate::blood_abi;
    use crate::float_mgr::FLOAT_NONE;

    #[test]
    fn pane_focus_never_auto_dodges_or_auto_shelves_floats() {
        unsafe {
            let mgr = blood_abi::bm_float_mgr_open();
            assert_ne!(mgr, 0);
            blood_abi::bm_float_open(mgr, 1, 0, 0, 30, 12, 0, 0);
            blood_abi::bm_float_open(mgr, 4, 10, 4, 50, 16, 44, 11);
            assert!(!blood_abi::bm_float_on_pane_focus(
                mgr,
                c"p1".as_ptr(),
                0,
                0,
                30,
                40,
                30,
                100,
                1000,
                FLOAT_NONE
            ));
            assert!(!blood_abi::bm_float_is_shelved(mgr, 1));
            let (mut x, mut y, mut w, mut h) = (0i16, 0i16, 0u16, 0u16);
            assert!(blood_abi::bm_float_rect(mgr, 1, &mut x, &mut y, &mut w, &mut h));
            assert_eq!((x, y), (0, 0));

            assert!(!blood_abi::bm_float_on_pane_focus(
                mgr,
                c"p1".as_ptr(),
                0,
                0,
                24,
                80,
                24,
                80,
                2000,
                FLOAT_NONE
            ));
            assert!(!blood_abi::bm_float_is_shelved(mgr, 4));
            assert!(blood_abi::bm_float_rect(mgr, 4, &mut x, &mut y, &mut w, &mut h));
            assert_eq!((x, y, w, h), (10, 4, 50, 16));
            blood_abi::bm_float_mgr_close(mgr);

            // Multi-pane overlap must also leave the window in place rather than auto-shelving.
            let mp = blood_abi::bm_float_mgr_open();
            blood_abi::bm_float_open(mp, 1, 1, 1, 60, 20, 0, 0);
            assert!(!blood_abi::bm_float_on_pane_focus(
                mp,
                c"p1".as_ptr(),
                0,
                25,
                24,
                50,
                24,
                80,
                1000,
                FLOAT_NONE
            ));
            assert!(!blood_abi::bm_float_is_shelved(mp, 1));
            blood_abi::bm_float_mgr_close(mp);
        }
    }

    #[test]
    fn manual_shelve_stays_shelved_across_focus_changes() {
        unsafe {
            let mgr = blood_abi::bm_float_mgr_open();
            blood_abi::bm_float_open(mgr, 0, 20, 2, 40, 14, 28, 6);
            blood_abi::bm_float_shelve(mgr, 0);
            assert!(!blood_abi::bm_float_on_pane_focus(
                mgr,
                c"p1".as_ptr(),
                0,
                0,
                10,
                10,
                30,
                100,
                1000,
                FLOAT_NONE
            ));
            assert!(blood_abi::bm_float_is_shelved(mgr, 0));
            assert_eq!(blood_abi::bm_float_shelf_count(mgr), 1);
            blood_abi::bm_float_mgr_close(mgr);
        }
    }
}
