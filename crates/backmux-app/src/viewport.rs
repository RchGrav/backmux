//! FluiTTY 1.0 RC2 §5: Lower-left viewport pinning, cropped wide-glyph guard,
//! continuation-cell resolution, transient scrollbar thumb math, and minimal
//! cursor-reveal panning.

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
        let visible_cols = source_cols.min(pane_cols);
        let visible_rows = source_rows.min(pane_rows);
        let max_x = source_cols.saturating_sub(pane_cols);
        let max_y = source_rows.saturating_sub(pane_rows);
        let src_x = pan_right.min(max_x);
        let src_y = max_y - pan_up.min(max_y);
        let dst_x = 0;
        let dst_y = pane_rows.saturating_sub(source_rows);
        Self {
            visible_cols,
            visible_rows,
            max_x,
            max_y,
            src_x,
            src_y,
            dst_x,
            dst_y,
        }
    }

    /// Map a pane-local cell to the exact addressed source cell for mouse reporting.
    /// Blank padding above (`pane_row < dst_y`) and right (`pane_col >= dst_x + visible_cols`)
    /// returns `None`.
    pub fn pane_to_mouse_cell(&self, pane_col: i32, pane_row: i32) -> Option<(u16, u16)> {
        if self.visible_cols == 0 || self.visible_rows == 0 {
            return None;
        }
        let dx0 = i32::from(self.dst_x);
        let dy0 = i32::from(self.dst_y);
        let dx1 = dx0 + i32::from(self.visible_cols);
        let dy1 = dy0 + i32::from(self.visible_rows);
        if pane_col < dx0 || pane_col >= dx1 || pane_row < dy0 || pane_row >= dy1 {
            return None;
        }
        let src_col = self.src_x + (pane_col - dx0) as u16;
        let src_row = self.src_y + (pane_row - dy0) as u16;
        Some((src_col, src_row))
    }

    /// Map a pane-local cell to a source cell for text selection, resolving
    /// right-half continuation cells (`width == 0`) to their owning wide grapheme.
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

    /// Map a source cell (such as the live cursor) into pane-local coordinates,
    /// returning `None` when currently outside the visible viewport window.
    pub fn source_to_pane(&self, src_col: i32, src_row: i32) -> Option<(u16, u16)> {
        if self.visible_cols == 0 || self.visible_rows == 0 {
            return None;
        }
        let sx0 = i32::from(self.src_x);
        let sy0 = i32::from(self.src_y);
        let sx1 = sx0 + i32::from(self.visible_cols);
        let sy1 = sy0 + i32::from(self.visible_rows);
        if src_col < sx0 || src_col >= sx1 || src_row < sy0 || src_row >= sy1 {
            return None;
        }
        let pane_col = self.dst_x + (src_col - sx0) as u16;
        let pane_row = self.dst_y + (src_row - sy0) as u16;
        Some((pane_col, pane_row))
    }
}

/// True when a wide character's left half (`width == 2`) or right continuation
/// (`width == 0`) is clipped by the viewport's left or right boundary.
#[inline]
pub const fn is_cropped_wide_cell(rel_col: u16, visible_cols: u16, cell_width: u8) -> bool {
    if visible_cols == 0 {
        return false;
    }
    (rel_col == 0 && cell_width == 0) || (rel_col + 1 == visible_cols && cell_width == 2)
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ScrollbarThumb {
    pub thumb: u16,
    pub offset: u16,
    pub visible: bool,
}

impl ScrollbarThumb {
    /// §5 transient scrollbar geometry:
    /// `thumb = clamp(round(T * V / S), 1, T)` and
    /// `offset = round((T - thumb) * source_origin / (S - V))` for `T > 0` and `S > V`.
    pub fn compute(
        track_len: u16,
        visible_extent: u16,
        source_extent: u16,
        source_origin: u16,
    ) -> Option<Self> {
        if track_len == 0 || visible_extent == 0 || source_extent <= visible_extent {
            return None;
        }
        let t = f64::from(track_len);
        let v = f64::from(visible_extent);
        let s = f64::from(source_extent);
        let raw_thumb = (t * v / s).round() as i64;
        let thumb = raw_thumb.clamp(1, i64::from(track_len)) as u16;
        let travel = track_len - thumb;
        let max_origin = source_extent - visible_extent;
        let origin = source_origin.min(max_origin);
        let offset = if travel == 0 {
            0
        } else {
            ((f64::from(travel) * f64::from(origin)) / f64::from(max_origin)).round() as u16
        };
        Some(Self {
            thumb,
            offset: offset.min(travel),
            visible: true,
        })
    }

    /// Invert a dragged thumb offset back to `source_origin` (`0..=S-V`).
    pub fn drag_offset_to_origin(
        track_len: u16,
        visible_extent: u16,
        source_extent: u16,
        thumb_offset: i32,
    ) -> Option<u16> {
        let geom = Self::compute(track_len, visible_extent, source_extent, 0)?;
        let travel = i32::from(track_len - geom.thumb);
        let max_origin = source_extent - visible_extent;
        if travel <= 0 {
            return Some(0);
        }
        let clamped = thumb_offset.clamp(0, travel);
        let origin =
            ((f64::from(clamped) * f64::from(max_origin)) / f64::from(travel)).round() as i64;
        Some(origin.clamp(0, i64::from(max_origin)) as u16)
    }
}

/// Minimal pan adjustment that brings `(cursor_col, cursor_row)` into view.
pub fn reveal_cursor_minimal_pan(
    (source_cols, source_rows): (u16, u16),
    (pane_cols, pane_rows): (u16, u16),
    (cursor_col, cursor_row): (u16, u16),
    (pan_right, pan_up): (&mut u16, &mut u16),
) {
    let vp = ViewportMap::compute(source_cols, source_rows, pane_cols, pane_rows, *pan_right, *pan_up);
    if vp.visible_cols == 0 || vp.visible_rows == 0 {
        return;
    }
    let cc = cursor_col.min(source_cols.saturating_sub(1));
    let cr = cursor_row.min(source_rows.saturating_sub(1));

    let new_src_x = if cc < vp.src_x {
        cc
    } else if cc >= vp.src_x + vp.visible_cols {
        cc + 1 - vp.visible_cols
    } else {
        vp.src_x
    };
    *pan_right = new_src_x.min(vp.max_x);

    let new_src_y = if cr < vp.src_y {
        cr
    } else if cr >= vp.src_y + vp.visible_rows {
        cr + 1 - vp.visible_rows
    } else {
        vp.src_y
    };
    let clamped_y = new_src_y.min(vp.max_y);
    *pan_up = vp.max_y - clamped_y;
}

#[no_mangle]
pub extern "C" fn bm_viewport_compute(
    source_cols: u16,
    source_rows: u16,
    pane_cols: u16,
    pane_rows: u16,
    pan_right: u16,
    pan_up: u16,
) -> ViewportMap {
    ViewportMap::compute(source_cols, source_rows, pane_cols, pane_rows, pan_right, pan_up)
}

#[no_mangle]
pub unsafe extern "C" fn bm_viewport_pane_to_mouse(
    vp: ViewportMap,
    pane_col: i32,
    pane_row: i32,
    out_src_col: *mut u16,
    out_src_row: *mut u16,
) -> bool {
    let Some((sc, sr)) = vp.pane_to_mouse_cell(pane_col, pane_row) else {
        return false;
    };
    if !out_src_col.is_null() {
        *out_src_col = sc;
    }
    if !out_src_row.is_null() {
        *out_src_row = sr;
    }
    true
}

#[no_mangle]
pub unsafe extern "C" fn bm_viewport_source_to_pane(
    vp: ViewportMap,
    src_col: i32,
    src_row: i32,
    out_pane_col: *mut u16,
    out_pane_row: *mut u16,
) -> bool {
    let Some((pc, pr)) = vp.source_to_pane(src_col, src_row) else {
        return false;
    };
    if !out_pane_col.is_null() {
        *out_pane_col = pc;
    }
    if !out_pane_row.is_null() {
        *out_pane_row = pr;
    }
    true
}

#[no_mangle]
pub extern "C" fn bm_viewport_is_cropped_wide(
    rel_col: u16,
    visible_cols: u16,
    cell_width: u8,
) -> bool {
    is_cropped_wide_cell(rel_col, visible_cols, cell_width)
}

#[no_mangle]
pub extern "C" fn bm_viewport_scrollbar(
    track_len: u16,
    visible_extent: u16,
    source_extent: u16,
    source_origin: u16,
) -> ScrollbarThumb {
    ScrollbarThumb::compute(track_len, visible_extent, source_extent, source_origin)
        .unwrap_or_default()
}

#[no_mangle]
pub unsafe extern "C" fn bm_viewport_scrollbar_drag(
    track_len: u16,
    visible_extent: u16,
    source_extent: u16,
    thumb_offset: i32,
    out_origin: *mut u16,
) -> bool {
    let Some(origin) =
        ScrollbarThumb::drag_offset_to_origin(track_len, visible_extent, source_extent, thumb_offset)
    else {
        return false;
    };
    if !out_origin.is_null() {
        *out_origin = origin;
    }
    true
}

#[no_mangle]
#[allow(clippy::too_many_arguments)]
pub unsafe extern "C" fn bm_viewport_reveal_cursor(
    source_cols: u16,
    source_rows: u16,
    pane_cols: u16,
    pane_rows: u16,
    cursor_col: u16,
    cursor_row: u16,
    pan_right: *mut u16,
    pan_up: *mut u16,
) {
    if pan_right.is_null() || pan_up.is_null() {
        return;
    }
    let mut pr = *pan_right;
    let mut pu = *pan_up;
    reveal_cursor_minimal_pan(
        (source_cols, source_rows),
        (pane_cols, pane_rows),
        (cursor_col, cursor_row),
        (&mut pr, &mut pu),
    );
    *pan_right = pr;
    *pan_up = pu;
}

#[cfg(test)]
pub(crate) use crate::zoom_motion::{BmZoomMotion, ZoomPolicy, ZoomRect};

#[cfg(test)]
#[path = "viewport_tests.rs"]
mod tests;
