//! Expand occupied panes over empty panes, then map the expanded rectangles
//! back to the processes along their original edges.

#[repr(C)]
pub struct Fill {
    source: [u8; 36],
}

#[derive(Clone, Copy)]
struct Rect {
    left: usize,
    right: usize,
    top: usize,
    bottom: usize,
}

impl Rect {
    fn cells(self) -> impl Iterator<Item = usize> {
        (self.top..self.bottom).flat_map(move |y| (self.left..self.right).map(move |x| 3 * y + x))
    }

    fn grow(mut self, direction: usize) -> Option<Self> {
        match direction {
            0 if self.top > 0 => self.top -= 1,
            1 if self.bottom < 3 => self.bottom += 1,
            2 if self.left > 0 => self.left -= 1,
            3 if self.right < 3 => self.right += 1,
            _ => return None,
        }
        Some(self)
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Panes {
    occupied: u32,
    homes: u32,
    solo: u32,
    horizontal: u32,
}

struct Order<'a> {
    panes: &'a [usize],
    input: Panes,
}

impl Order<'_> {
    // Each turn adds a complete strip. If the remaining gap cannot be
    // filled by a rectangle, try the next direction. At most eight strips
    // can be added in a zone.
    fn cover(&self, owners: [u8; 9], turn: usize) -> Option<[u8; 9]> {
        if !owners.contains(&0) {
            return Some(owners);
        }
        // A process can occupy part of its own pane even if its home
        // is outside the window. Only let such panes expand after panes
        // with visible homes have tried both axes.
        for (has_home, fallback) in [(true, 0), (true, 2), (false, 0), (false, 2)] {
            for offset in 0..self.panes.len() {
                let index = (turn + offset) % self.panes.len();
                let pane = self.panes[index];
                if (self.input.homes & (1 << pane) != 0) != has_home {
                    continue;
                }
                let id = pane as u8 + 1;
                let first = owners.iter().position(|&p| p == id)?;
                let last = owners.iter().rposition(|&p| p == id)?;
                let rect = Rect {
                    left: first % 3,
                    top: first / 3,
                    right: last % 3 + 1,
                    bottom: last / 3 + 1,
                };
                let axis = if self.input.horizontal & (1 << pane) != 0 {
                    2
                } else {
                    0
                };
                for dir in 0..2 {
                    let Some(next) = rect.grow(dir ^ axis ^ fallback) else {
                        continue;
                    };
                    if next.cells().any(|i| owners[i] != 0 && owners[i] != id) {
                        continue;
                    }
                    let mut expanded = owners;
                    for i in next.cells() {
                        expanded[i] = id;
                    }
                    if let Some(full) = self.cover(expanded, index + 1) {
                        return Some(full);
                    }
                }
            }
        }
        None
    }
}

fn assign(visible: u32, input: Panes) -> Option<[u8; 9]> {
    let mut owners = [u8::MAX; 9];
    let mut order = [0; 9];
    let mut count = 0;
    for (i, owner) in owners.iter_mut().enumerate() {
        if visible & (1 << i) == 0 {
            continue;
        }
        if input.occupied & (1 << i) != 0 {
            *owner = i as u8 + 1;
            order[count] = i;
            count += 1;
        } else {
            *owner = 0;
        }
    }
    let panes = &mut order[..count];
    // Give a lone process with its home in the window first choice.
    panes.sort_unstable_by_key(|&i| (input.solo & (1 << i) == 0, i));
    Order { panes, input }.cover(owners, 0)
}

#[no_mangle]
pub extern "C" fn bm_fill_panes(x: u32, y: u32, w: u32, h: u32, input: Panes) -> Fill {
    let mut fill = Fill {
        source: std::array::from_fn(|i| i as u8),
    };
    if x >= 6 || y >= 6 || w == 0 || h == 0 || w > 6 - x || h > 6 - y || input.occupied == 0 {
        return fill;
    }
    let visible = Rect {
        left: x as usize / 2,
        top: y as usize / 2,
        right: (x + w + 1) as usize / 2,
        bottom: (y + h + 1) as usize / 2,
    }
    .cells()
    .fold(0, |mask, i| mask | (1 << i));
    let Some(owners) = assign(visible, input) else {
        return fill;
    };
    for row in y..y + h {
        for col in x..x + w {
            let pane = owners[(row / 2 * 3 + col / 2) as usize] as u32 - 1;
            let left = pane % 3 * 2;
            let top = pane / 3 * 2;
            let sx = col.clamp(left, left + 1).clamp(x, x + w - 1);
            let sy = row.clamp(top, top + 1).clamp(y, y + h - 1);
            fill.source[((row - y) * w + col - x) as usize] = ((sy - y) * w + sx - x) as u8;
        }
    }
    fill
}

#[cfg(test)]
mod tests {
    use super::*;

    fn panes(occupied: u32, solo: u32, horizontal: u32) -> Panes {
        Panes {
            occupied,
            homes: occupied,
            solo,
            horizontal,
        }
    }

    #[test]
    fn clipped_pane_keeps_its_cells_but_yields_empty_neighbors() {
        // The window starts at 1D. Only the bottom of pane 2 is visible.
        let mut input = panes(0b1011, 0b1001, 0);
        input.homes = 0b1001;
        for horizontal in 0..16 {
            input.horizontal = horizontal;
            let result = bm_fill_panes(1, 1, 3, 3, input);
            assert_eq!(&result.source[..9], &[0, 1, 2, 3, 3, 3, 6, 6, 6]);
        }
        // Moving the home at 4B outside the window lets pane 2 expand down again.
        input.homes = 1;
        input.solo = 1;
        input.horizontal = 0;
        assert_eq!(
            &bm_fill_panes(1, 1, 3, 3, input).source[..9],
            &[0, 1, 2, 3, 1, 2, 6, 1, 2]
        );
    }

    #[test]
    fn diagonal_panes_share_the_two_empty_neighbors() {
        for n in [3, 4] {
            for horizontal in [0, 16] {
                let fill = bm_fill_panes(0, 0, n, n, panes(17, 16, horizontal));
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
