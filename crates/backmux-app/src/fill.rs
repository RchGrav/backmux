//! Expand occupied panes over empty panes, then map the expanded rectangles
//! back to the processes along their original edges.
//! Implemented in Blood (`blood/console/src/panes.blood` + `blood/cabi/src/layout_abi.blood`).

#[repr(C)]
pub struct Fill {
    pub source: [u8; 36],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Panes {
    pub occupied: u32,
    pub homes: u32,
    pub solo: u32,
    pub horizontal: u32,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blood_abi::bm_fill_panes;

    fn panes(occupied: u32, solo: u32, horizontal: u32) -> Panes {
        Panes {
            occupied,
            homes: occupied,
            solo,
            horizontal,
        }
    }

    fn assign(visible: u32, input: Panes) -> Option<[u8; 9]> {
        let mut min_c = 3usize;
        let mut max_c = 0usize;
        let mut min_r = 3usize;
        let mut max_r = 0usize;
        for i in 0..9 {
            if visible & (1 << i) != 0 {
                min_c = min_c.min(i % 3);
                max_c = max_c.max(i % 3);
                min_r = min_r.min(i / 3);
                max_r = max_r.max(i / 3);
            }
        }
        let x = (min_c * 2) as u32;
        let y = (min_r * 2) as u32;
        let w = ((max_c - min_c + 1) * 2) as u32;
        let h = ((max_r - min_r + 1) * 2) as u32;
        let fill = unsafe { bm_fill_panes(x, y, w, h, input) };
        let mut owners = [u8::MAX; 9];
        for i in 0..9 {
            if visible & (1 << i) != 0 {
                let row = (i / 3) as u32 * 2;
                let col = (i % 3) as u32 * 2;
                let s = fill.source[((row - y) * w + (col - x)) as usize] as u32;
                let sr = y + s / w;
                let sc = x + s % w;
                owners[i] = ((sr / 2) * 3 + (sc / 2) + 1) as u8;
            }
        }
        Some(owners)
    }

    #[test]
    fn clipped_pane_keeps_its_cells_but_yields_empty_neighbors() {
        // The window starts at 1D. Only the bottom of pane 2 is visible.
        let mut input = panes(0b1011, 0b1001, 0);
        input.homes = 0b1001;
        for horizontal in 0..16 {
            input.horizontal = horizontal;
            let result = unsafe { bm_fill_panes(1, 1, 3, 3, input) };
            assert_eq!(&result.source[..9], &[0, 1, 2, 3, 3, 3, 6, 6, 6]);
        }
        // Moving the home at 4B outside the window lets pane 2 expand down again.
        input.homes = 1;
        input.solo = 1;
        input.horizontal = 0;
        assert_eq!(
            &unsafe { bm_fill_panes(1, 1, 3, 3, input) }.source[..9],
            &[0, 1, 2, 3, 1, 2, 6, 1, 2]
        );
    }

    #[test]
    fn diagonal_panes_share_the_two_empty_neighbors() {
        for n in [3, 4] {
            for horizontal in [0, 16] {
                let fill = unsafe { bm_fill_panes(0, 0, n, n, panes(17, 16, horizontal)) };
                for i in 0..n * n {
                    let source = fill.source[i as usize] as u32;
                    let fifth = if horizontal == 0 {
                        i % n >= 2
                    } else {
                        i / n >= 2
                    };
                    assert_eq!(source % n >= 2, fifth);
                    assert_eq!(source / n >= 2, fifth);
                }
            }
        }
    }

    #[test]
    fn preferred_axis_precedes_a_neighbors_fallback() {
        // A full-height lead on the left, then the transposed arrangement.
        for solo in [1, 129] {
            assert_eq!(
                assign(0b011_011_011, panes(0b010_010_011, solo, 0)).unwrap(),
                [1, 2, 255, 1, 5, 255, 1, 8, 255]
            );
        }
        assert_eq!(
            assign(0b111_111, panes(0b111_001, 1, 0b111_111)).unwrap(),
            [1, 1, 1, 4, 5, 6, 255, 255, 255]
        );
    }

    #[test]
    fn every_nonempty_zone_has_a_rectangular_cover() {
        for occupied in 1..512 {
            for horizontal in [0, 511, 0x155, 0xaa] {
                let owners = assign(511, panes(occupied, 0, horizontal)).unwrap();
                for (i, &p) in owners.iter().enumerate() {
                    assert!((1..=9).contains(&p));
                    if occupied & (1 << i) != 0 {
                        assert_eq!(p as usize, i + 1);
                    }
                }
            }
        }
    }
}
