//! FluiTTY 1.0 RC2 §5: Lower-left viewport pinning, cropped wide-glyph guard,
//! continuation-cell resolution, transient scrollbar thumb math, and minimal
//! cursor-reveal panning.
//! Implemented in Blood (`blood/receiver/src/viewport.blood` + `blood/cabi/src/viewport_abi.blood`).
#![allow(dead_code)]

use crate::blood_abi;

/// Exact §5 lower-left viewport mapping between committed source `(C, R)` and
/// visible pane content capacity `(W, H)`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ViewportMap {
    pub visible_cols: u16,
    pub visible_rows: u16,
    pub max_x: u16,
    pub max_y: u16,
    pub src_x: u16,
    pub src_y: u16,
    pub dst_x: u16,
    pub dst_y: u16,
}

impl ViewportMap {
    pub fn compute(
        source_cols: u16,
        source_rows: u16,
        pane_cols: u16,
        pane_rows: u16,
        pan_right: u16,
        pan_up: u16,
    ) -> Self {
        unsafe {
            blood_abi::bm_viewport_compute(
                source_cols,
                source_rows,
                pane_cols,
                pane_rows,
                pan_right,
                pan_up,
            )
        }
    }

    pub fn pane_to_mouse_cell(&self, pane_col: i32, pane_row: i32) -> Option<(u16, u16)> {
        let mut sc = 0u16;
        let mut sr = 0u16;
        unsafe {
            blood_abi::bm_viewport_pane_to_mouse(*self, pane_col, pane_row, &mut sc, &mut sr)
                .then_some((sc, sr))
        }
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn pane_to_selection_cell<F>(
        &self,
        pane_col: i32,
        pane_row: i32,
        mut width_at: F,
    ) -> Option<(u16, u16)>
    where
        F: FnMut(u16, u16) -> u8,
    {
        let (sc, sr) = self.pane_to_mouse_cell(pane_col, pane_row)?;
        let rel_col = sc - self.src_x;
        let w = width_at(sc, sr);
        if is_cropped_wide_cell(rel_col, self.visible_cols, w) {
            return Some((sc, sr));
        }
        if w == 0 && sc > 0 && width_at(sc - 1, sr) == 2 {
            Some((sc - 1, sr))
        } else {
            Some((sc, sr))
        }
    }

    pub fn source_to_pane(&self, src_col: i32, src_row: i32) -> Option<(u16, u16)> {
        let mut pc = 0u16;
        let mut pr = 0u16;
        unsafe {
            blood_abi::bm_viewport_source_to_pane(*self, src_col, src_row, &mut pc, &mut pr)
                .then_some((pc, pr))
        }
    }
}

#[inline]
pub fn is_cropped_wide_cell(rel_col: u16, visible_cols: u16, cell_width: u8) -> bool {
    unsafe { blood_abi::bm_viewport_is_cropped_wide(rel_col, visible_cols, cell_width) }
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ScrollbarThumb {
    pub thumb: u16,
    pub offset: u16,
    pub visible: bool,
}

impl ScrollbarThumb {
    pub fn compute(
        track_len: u16,
        visible_extent: u16,
        source_extent: u16,
        source_origin: u16,
    ) -> Option<Self> {
        let g = unsafe {
            blood_abi::bm_viewport_scrollbar(track_len, visible_extent, source_extent, source_origin)
        };
        g.visible.then_some(g)
    }

    pub fn drag_offset_to_origin(
        track_len: u16,
        visible_extent: u16,
        source_extent: u16,
        thumb_offset: i32,
    ) -> Option<u16> {
        let mut origin = 0u16;
        unsafe {
            blood_abi::bm_viewport_scrollbar_drag(
                track_len,
                visible_extent,
                source_extent,
                thumb_offset,
                &mut origin,
            )
            .then_some(origin)
        }
    }
}

pub fn reveal_cursor_minimal_pan(
    (source_cols, source_rows): (u16, u16),
    (pane_cols, pane_rows): (u16, u16),
    (cursor_col, cursor_row): (u16, u16),
    (pan_right, pan_up): (&mut u16, &mut u16),
) {
    unsafe {
        blood_abi::bm_viewport_reveal_cursor(
            source_cols,
            source_rows,
            pane_cols,
            pane_rows,
            cursor_col,
            cursor_row,
            pan_right,
            pan_up,
        );
    }
}

#[cfg(test)]
pub(crate) use crate::zoom_motion::{BmZoomMotion, ZoomPolicy, ZoomRect};

#[cfg(test)]
#[path = "viewport_tests.rs"]
mod tests;
