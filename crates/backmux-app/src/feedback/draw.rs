//! Paint only the live frame. The broker's grid and the screenshot's source
//! never contain the reticle or viewing border.
use super::{Feedback, Point, FADE_MS};
use crate::cell::*;
use std::ffi::{c_char, CStr};
use std::slice;

#[repr(C)]
pub struct Pane {
    id: *const c_char,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
}

#[derive(Default)]
pub(super) struct Overlay {
    position: Option<Point>,
    saved: Vec<(usize, BackmuxCell)>,
}

struct Frame<'a> {
    cells: &'a mut [BackmuxCell],
    under: &'a mut Vec<(usize, BackmuxCell)>,
    rows: i32,
    cols: i32,
}

impl Frame<'_> {
    fn cell(&mut self, x: i32, y: i32) -> Option<&mut BackmuxCell> {
        if x < 0 || y < 0 || x >= self.cols || y >= self.rows {
            return None;
        }
        let index = y as usize * self.cols as usize + x as usize;
        let cell = &mut self.cells[index];
        self.under.push((index, *cell));
        Some(cell)
    }

    fn tint_center(cell: &mut BackmuxCell, pressed: bool) {
        let accent: [u8; 3] = if pressed { [255, 196, 74] } else { [0, 229, 255] };
        let base_bg = if cell.attrs & BACKMUX_ATTR_REVERSE != 0 {
            let vis_bg = if cell.flags & BACKMUX_CELL_FG_DEFAULT != 0 {
                [220, 224, 232]
            } else if cell.flags & BACKMUX_CELL_FG_INDEXED != 0 && cell.fg == [0, 0, 0] {
                indexed_rgb(cell.fg_idx)
            } else {
                cell.fg
            };
            // Preserve the reverse cell's visual foreground (its stored bg) when clearing REVERSE.
            if cell.flags & BACKMUX_CELL_BG_DEFAULT != 0 {
                cell.fg = [22, 24, 28];
                cell.fg_idx = 0;
                cell.flags &= !(BACKMUX_CELL_FG_DEFAULT | BACKMUX_CELL_FG_INDEXED);
            } else {
                cell.fg = cell.bg;
                cell.fg_idx = cell.bg_idx;
                cell.flags &= !(BACKMUX_CELL_FG_DEFAULT | BACKMUX_CELL_FG_INDEXED);
                if cell.flags & BACKMUX_CELL_BG_INDEXED != 0 {
                    cell.flags |= BACKMUX_CELL_FG_INDEXED;
                }
            }
            cell.attrs &= !BACKMUX_ATTR_REVERSE;
            vis_bg
        } else if cell.flags & BACKMUX_CELL_BG_DEFAULT != 0 {
            [22, 24, 28]
        } else if cell.flags & BACKMUX_CELL_BG_INDEXED != 0 && cell.bg == [0, 0, 0] {
            indexed_rgb(cell.bg_idx)
        } else {
            cell.bg
        };
        for i in 0..3 {
            cell.bg[i] = ((u16::from(base_bg[i]) * 13 + u16::from(accent[i]) * 7 + 10) / 20) as u8;
        }
        cell.bg_idx = 0;
        cell.flags &= !(BACKMUX_CELL_BG_DEFAULT | BACKMUX_CELL_BG_INDEXED);
    }

    fn pointer(&mut self, at: Point, pressed: bool, ring: bool) {
        let (mut x, y) = (at.x, at.y);
        let Some(center) = self.cell(x, y) else {
            return;
        };
        if center.width == 0 && x > 0 {
            x -= 1;
        }
        let center = self.cell(x, y).unwrap();
        let wide = center.width == 2;
        Self::tint_center(center, pressed);
        let right = x + i32::from(wide);
        if wide {
            if let Some(second) = self.cell(right, y) {
                Self::tint_center(second, pressed);
            }
        }
        if !ring {
            return;
        }
        let arms = if pressed {
            [" ┏┻┓ ", "╺┫ ┣╸", " ┗┳┛ "]
        } else {
            [" ╭┴╮ ", "╶┤ ├╴", " ╰┬╯ "]
        };
        for (line, text) in arms.iter().enumerate() {
            for (column, glyph) in text.chars().enumerate() {
                if glyph == ' ' {
                    continue;
                }
                let col = if column > 2 { right } else { x } + column as i32 - 2;
                let row = y + line as i32 - 1;
                let Some(cell) = self.cell(col, row) else {
                    continue;
                };
                if cell.width != 1 {
                    continue;
                }
                let bg_flags = if cell.attrs & BACKMUX_ATTR_REVERSE != 0 {
                    cell.bg = cell.fg;
                    cell.bg_idx = cell.fg_idx;
                    let mut f = 0;
                    if cell.flags & BACKMUX_CELL_FG_DEFAULT != 0 {
                        f |= BACKMUX_CELL_BG_DEFAULT;
                    }
                    if cell.flags & BACKMUX_CELL_FG_INDEXED != 0 {
                        f |= BACKMUX_CELL_BG_INDEXED;
                    }
                    f
                } else {
                    cell.flags & (BACKMUX_CELL_BG_DEFAULT | BACKMUX_CELL_BG_INDEXED)
                };
                cell.ch = glyph as u32;
                cell.width = 1;
                cell.marks = 0;
                cell.link = 0;
                cell.attrs = BACKMUX_ATTR_BOLD;
                cell.fg = if pressed {
                    [255, 196, 74]
                } else {
                    [0, 229, 255]
                };
                cell.fg_idx = 0;
                cell.flags = bg_flags;
            }
        }
    }

    fn border(&mut self, pane: &Pane, max_y: i32, alpha: i64) {
        let left = pane.x - 1;
        let right = pane.x + pane.width;
        let top = pane.y - 1;
        let bottom = pane.y + pane.height;
        let max_x = self.cols - 1;
        let mut tint = |x: i32, y: i32, clipped: bool| {
            let Some(cell) = self.cell(x, y) else { return };
            let rule = !clipped && matches!(cell.ch, 0x2500..=0x257f);
            if !clipped && !rule {
                return;
            }
            let reverse = cell.attrs & BACKMUX_ATTR_REVERSE != 0;
            let (color, default, indexed) = if rule != reverse {
                (
                    &mut cell.fg,
                    BACKMUX_CELL_FG_DEFAULT,
                    BACKMUX_CELL_FG_INDEXED,
                )
            } else {
                (
                    &mut cell.bg,
                    BACKMUX_CELL_BG_DEFAULT,
                    BACKMUX_CELL_BG_INDEXED,
                )
            };
            // Where a terminal edge clips the line, tint the outside cells.
            // Keep their characters and every row and column of program space.
            let target = if rule { [255, 59, 48] } else { [132, 35, 37] };
            if cell.flags & default != 0 || (cell.flags & indexed != 0 && *color == [0; 3]) {
                *color = if rule { [128; 3] } else { [22, 24, 28] };
            }
            for (channel, goal) in color.iter_mut().zip(target) {
                *channel =
                    ((i64::from(*channel) * (FADE_MS - alpha) + goal * alpha) / FADE_MS) as u8;
            }
            cell.flags &= !(default | indexed);
        };
        for x in left.max(0)..=right.min(max_x) {
            tint(x, top.max(0), top < 0);
            tint(x, bottom.min(max_y), bottom > max_y);
        }
        for y in pane.y..bottom {
            tint(left.max(0), y, left < 0);
            tint(right.min(max_x), y, right > max_x);
        }
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_feedback_draw(
    state: &mut Feedback,
    cells: *mut BackmuxCell,
    rows: i32,
    cols: i32,
    pane_rows: i32,
    panes: *const Pane,
    count: usize,
    now: i64,
    animate: bool,
) {
    let overlay = &mut state.overlay;
    overlay.saved.clear();
    overlay.position = state.pointer.position;
    if cells.is_null() || rows <= 0 || cols <= 0 {
        return;
    }
    let mut frame = Frame {
        cells: slice::from_raw_parts_mut(cells, rows as usize * cols as usize),
        under: &mut overlay.saved,
        rows,
        cols,
    };
    for pane in slice::from_raw_parts(panes, count) {
        let id = CStr::from_ptr(pane.id).to_bytes();
        if let Some(end) = state.viewed.get(id) {
            if *end > now {
                frame.border(
                    pane,
                    pane_rows.min(rows) - 1,
                    if animate {
                        (*end - now).min(FADE_MS)
                    } else {
                        FADE_MS
                    },
                );
            }
        }
    }
    let p = &state.pointer;
    if let Some(at) = p.position {
        if p.hide > now || (p.control && p.pressed) {
            let pressed = p.pressed || p.pulse > now;
            frame.pointer(at, pressed, p.reticle > now || pressed);
        }
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_feedback_restore(
    state: &Feedback,
    cells: *mut BackmuxCell,
    rows: i32,
    cols: i32,
    x: &mut u16,
    y: &mut u16,
) -> bool {
    // Shared edges and the pointer can overlap. Undo in reverse paint order.
    let frame = slice::from_raw_parts_mut(cells, rows as usize * cols as usize);
    for &(index, cell) in state.overlay.saved.iter().rev() {
        if let Some(out) = frame.get_mut(index) {
            *out = cell;
        }
    }
    if let Some(at) = state.overlay.position {
        if (0..cols).contains(&at.x) && (0..rows).contains(&at.y) {
            *x = at.x as u16;
            *y = at.y as u16;
            return true;
        }
    }
    false
}

#[test]
fn clean_frame_restores_every_character_and_style_across_the_border_and_reticle() {
    let mut state = Feedback::default();
    let pane = Pane {
        id: c"target".as_ptr(),
        x: 0,
        y: 1,
        width: 7,
        height: 2,
    };
    let mut frame = [BackmuxCell {
        ch: 'z' as u32,
        width: 1,
        ..Default::default()
    }; 28];
    frame[2].ch = '━' as u32;
    frame[9].ch = '界' as u32;
    frame[9].width = 2;
    frame[9].flags = BACKMUX_CELL_FG_INDEXED | BACKMUX_CELL_BG_INDEXED;
    frame[9].fg_idx = 16; // pure black popup highlight text (e.g. ST_SEL / ST_TD_TAB_ON)
    frame[9].bg_idx = 117; // cyan popup tab background
    frame[10].width = 0;
    frame[10].flags = BACKMUX_CELL_FG_INDEXED | BACKMUX_CELL_BG_INDEXED;
    frame[10].fg_idx = 16;
    frame[10].bg_idx = 117;
    // Reverse-video bar cell under reticle arm at (2, 1) -> index 9 is (2,1)? Wait: cols=7, (3,1)=10!
    // Put a reverse-video bar cell under left arm at (2, 1) => index 9? No: y=1, x=3 is index 10!
    // Wait: index 9 is (x=2, y=1), so pointer at (3, 1) hits index 10 ('width=0') and backs up to x=2 (index 9)!
    // Put reverse-video bar under left arm at (1, 1) => index 8, and indexed bg under right arm at (4, 1) => index 11:
    frame[8].attrs = BACKMUX_ATTR_REVERSE;
    frame[8].flags = BACKMUX_CELL_FG_INDEXED | BACKMUX_CELL_BG_DEFAULT;
    frame[8].fg_idx = 33;
    frame[11].bg = [33, 44, 55];
    frame[11].flags = BACKMUX_CELL_BG_INDEXED;
    frame[11].bg_idx = 238;
    let original = frame;
    let (mut x, mut y) = (0, 0);
    state.pointer.position = Some(Point { x: 3, y: 1 });
    state.pointer.reticle = 900;
    state.pointer.hide = 3000;
    unsafe {
        super::bm_feedback_view(&mut state, pane.id, 1);
        bm_feedback_draw(
            &mut state,
            frame.as_mut_ptr(),
            4,
            7,
            3,
            &pane,
            1,
            2,
            true,
        );
        assert_ne!(frame, original);
        // Center cell (index 9 & 10): keeps fg_idx=16 without flipping black into bg!
        assert_eq!(frame[9].attrs & BACKMUX_ATTR_REVERSE, 0);
        assert_eq!(frame[9].fg_idx, 16);
        assert_ne!(frame[9].bg, [0, 0, 0]);
        // Left arm over reverse-video cell (index 8): promotes fg_idx=33 into bg_idx=33!
        assert_eq!(frame[8].ch, '┤' as u32);
        assert_eq!(frame[8].bg_idx, 33);
        assert_eq!(frame[8].flags, BACKMUX_CELL_BG_INDEXED);
        // Right arm over indexed bg cell (index 11): preserves bg_idx=238!
        assert_eq!(frame[11].ch, '├' as u32);
        assert_eq!(frame[11].bg, [33, 44, 55]);
        assert_eq!(frame[11].bg_idx, 238);
        assert_eq!(frame[11].flags, BACKMUX_CELL_BG_INDEXED);
        assert_eq!(frame[14].bg, [132, 35, 37]);
        assert_eq!(frame[21], original[21]);
        assert!(bm_feedback_restore(
            &state,
            frame.as_mut_ptr(),
            4,
            7,
            &mut x,
            &mut y
        ));
    }
    assert_eq!((x, y), (3, 1));
    assert_eq!(frame, original);
}
