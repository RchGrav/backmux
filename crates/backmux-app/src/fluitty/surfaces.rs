//! Project changed source ranges into the display-local simulation.
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
#[repr(C)]
pub(in crate::fluitty) struct View {
    pub(super) id: u64,
    pub(in crate::fluitty) generation: u64,
    pub(super) row: i32,
    pub(super) col: i32,
    pub(super) rows: i32,
    pub(super) cols: i32,
    pub(super) alternate: bool,
}

impl View {
    pub(super) fn same_layout(self, other: Self) -> bool {
        Self {
            generation: other.generation,
            ..self
        } == other
    }

    fn revision(self, epoch: u64) -> SourceRevision {
        SourceRevision {
            pane_id: self.id,
            alt_screen: self.alternate,
            buffer_epoch: epoch,
            commit_seq: self.generation,
            output_seq: self.generation,
        }
    }
}

// Source publication can change the generation of one pane without
// changing any of its geometry or the other retained view descriptors.
fn update_views(owned: &mut Vec<View>, views: &[View]) -> Option<usize> {
    let mut bytes = 0;
    owned.truncate(views.len());
    for (old, &v) in owned.iter_mut().zip(views) {
        if *old == v {
            continue;
        }
        if old.same_layout(v) {
            old.generation = v.generation;
            bytes += std::mem::size_of::<u64>();
        } else {
            *old = v;
            bytes += std::mem::size_of::<View>();
        }
    }
    let added = &views[owned.len()..];
    owned.try_reserve(added.len()).ok()?;
    owned.extend_from_slice(added);
    Some(bytes + std::mem::size_of_val(added))
}

impl Scene {
    #[cfg(test)]
    pub(super) fn sync(
        &mut self,
        rows: u16,
        cols: u16,
        raw: &[BackmuxCell],
        mask: &[bool],
        marks: GetMarks,
        borders: &[u8],
    ) -> Option<()> {
        self.sync_views(None, &[], rows, cols, raw, mask, marks, borders, None)
            .map(|_| ())
    }

    // Both borrowed frames and E4's deferred graph reach this point
    // exactly once, after the foreground source is ready for this cut.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn commit_source(
        &mut self,
        input: &Input,
        views: &[View],
        rows: u16,
        cols: u16,
        raw: &[BackmuxCell],
        mask: &[bool],
        marks: GetMarks,
        borders: &[u8],
        graph: Option<&fluitty_host_adapter::RetainedCompositor>,
    ) -> Option<()> {
        let bottom = rows.saturating_sub(u16::from(input.bar)).max(1);
        let previous_revision = self.revision;
        let previous_bounds = self.engine.world().ground_bounds();
        self.engine.set_ground_bounds(Some(PlayableBounds {
            row_start: u16::from(input.names && bottom > 1),
            row_end: bottom,
            col_start: 0,
            col_end: cols,
        }));
        let edits = self.sync_views(
            Some(input),
            views,
            rows,
            cols,
            raw,
            mask,
            marks,
            borders,
            graph,
        )?;
        if self.sidecar.is_attached() {
            if previous_revision.buffer_epoch != self.revision.buffer_epoch
                || previous_bounds != self.engine.world().ground_bounds()
            {
                // Geometry changes also invalidate leases and resize the canvas.
                let _ = self.record_behavior_checkpoint(true);
            } else if previous_revision != self.revision {
                self.record_source_edits(&edits, self.input_elapsed_ms(input.now))?;
            }
        }
        self.advance(input)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn sync_views(
        &mut self,
        input: Option<&Input>,
        views: &[View],
        rows: u16,
        cols: u16,
        raw: &[BackmuxCell],
        mask: &[bool],
        marks: GetMarks,
        borders: &[u8],
        graph: Option<&fluitty_host_adapter::RetainedCompositor>,
    ) -> Option<Vec<usize>> {
        let mut edits = Vec::new();
        let resized = self.shape != (rows, cols);
        let layout = resized
            || self.views.len() != views.len()
            || self
                .views
                .iter()
                .zip(views)
                .any(|(old, new)| !old.same_layout(*new));
        // Capture against the previous seeds. Reuse the same layout check
        // that decides whether to start a new source epoch below.
        if let Some(input) = input {
            self.prepare_scroll(input, views, layout)?;
        }
        let rebuild = resized || self.source.clusters.len() > raw.len();
        if layout {
            self.layout_seq += 1;
            self.shape = (rows, cols);
            self.revision.buffer_epoch += 1;
        }
        if rebuild {
            self.source.clusters.clear();
            self.source.cells.clear();
            self.source.cells.try_reserve(raw.len()).ok()?;
            self.source.cells.resize(raw.len(), CellRecord::default());
        }
        self.changes.clear();
        let mut dirty = layout || rebuild;
        let stride = usize::from(cols);
        // Transient playback/travel frames have no live screen generation.
        // Refresh those explicitly. Unchanged live surfaces require no glyph
        // lookup, cluster interning, copying or comparison against raw cells.
        let stable = !dirty && !views.is_empty() && self.views == views;
        let full = dirty || views.is_empty() || (self.dirty.is_empty() && !stable);
        let count = if full { raw.len() } else { self.dirty.len() };
        let layers = graph
            .filter(|_| count > 0)
            .map(|g| g.staged_physical_layers().collect::<Vec<_>>());
        let mut changed = 0;
        for k in 0..count {
            let j = if full { k } else { self.dirty[k] };
            let protected = mask[j];
            let y = j / stride;
            let x = j % stride;
            let divider = protected && y > 0 && borders.get(j).is_some_and(|b| *b != 0);
            let prev = self.source.cells[j];
            let old_ui = prev.semantic.contains(SemanticFlags::PROTECTED_CHROME);
            let old_divider = prev.semantic.contains(SemanticFlags::DIVIDER);
            let ownership = old_ui != (protected && !divider) || old_divider != divider;
            if stable && !ownership {
                continue;
            }
            let owner = if layout || rebuild || ownership {
                None
            } else {
                views.iter().enumerate().rev().find(|(_, v)| {
                    let (row, col) = (y as i32, x as i32);
                    row >= v.row
                        && row < v.row.saturating_add(v.rows)
                        && col >= v.col
                        && col < v.col.saturating_add(v.cols)
                })
            };
            if !layout
                && !rebuild
                && !ownership
                && !views.is_empty()
                && owner.is_none_or(|(i, v)| self.views[i].generation == v.generation)
            {
                continue;
            }
            let mut cell = if protected && !divider {
                CellRecord {
                    semantic: SemanticFlags(SemanticFlags::PROTECTED_CHROME),
                    ..Default::default()
                }
            } else if let Some(layers) = layers.as_ref().filter(|_| !divider) {
                let point = CellPoint::new(y as i32, x as i32);
                let mut value = CellRecord::default();
                for layer in layers.iter().rev() {
                    if layer.coverage(point) == 0 {
                        continue;
                    }
                    if let Some((_, _, source)) = layer.source_cell(point) {
                        value = *source;
                        if let GlyphRef::Cluster(h) = value.glyph {
                            let cluster = layer.clusters()?.get(h)?;
                            value.glyph = self.source.clusters.intern(cluster.base, &cluster.marks);
                        }
                    }
                    // A view's empty padding still hides a lower pane.
                    break;
                }
                value
            } else {
                convert(
                    &raw[j],
                    marks,
                    SemanticFlags(if divider { SemanticFlags::DIVIDER } else { 0 }),
                    &mut self.source.clusters,
                )?
            };
            if cell.glyph == GlyphRef::Scalar(' ') {
                cell.glyph = GlyphRef::Blank;
            }
            if !rebuild && cell == prev {
                continue;
            }
            dirty = true;
            self.source.cells[j] = cell;
            if self.sidecar.is_attached() && !layout {
                edits.push(j);
            }
            if !full {
                // Compact the consumed damage prefix, including ownership
                // and color edits that do not produce a semantic WriteRun.
                self.dirty[changed] = j;
                changed += 1;
            }
            if layout || ownership || cell.glyph == prev.glyph {
                continue;
            }
            let revision = owner.map_or(self.revision, |(_, v)| v.revision(self.layout_seq));
            let (row, col) = (y as u16, x as u16);
            if let Some(SemanticOp::WriteRun {
                revision: r, run, ..
            }) = self.changes.last_mut()
            {
                if *r == revision && run.row == row && run.col_end == col {
                    run.col_end += 1;
                    continue;
                }
            }
            self.changes.try_reserve(1).ok()?;
            self.changes.push(SemanticOp::WriteRun {
                revision,
                run: DamageRun {
                    row,
                    col_start: col,
                    col_end: col + 1,
                },
                payload: None,
            });
        }
        if !stable {
            update_views(&mut self.views, views)?;
        }
        if !dirty {
            return Some(edits);
        }
        if !self.changes.is_empty() {
            self.engine.feed_semantic_ops(&self.changes);
        }
        // ID zero represents the terminal display, reserved by the host.
        self.revision.commit_seq += 1;
        self.engine
            .sync_snapshot_edits_with_font(
                &TerminalSnapshotView {
                    source: self.revision,
                    scroll: ScrollLineage::default(),
                    rows,
                    cols,
                    cursor_row: 0,
                    cursor_col: 0,
                    cursor_visible: false,
                    cells: &self.source.cells,
                    clusters: &self.source.clusters,
                    layout: &LayoutRevision {
                        rows,
                        cols,
                        layout_seq: self.layout_seq,
                        ..Default::default()
                    },
                },
                (!full).then_some(&self.dirty[..changed]),
                |ch| backmux::font::unifont_glyph(ch as u32),
            )
            .ok()?;
        Some(edits)
    }
}

#[repr(C)]
pub(super) struct ProtectionDelta {
    base: u64,
    generation: u64,
    indices: *const u32,
    count: usize,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Copies {
    mask_bytes: usize,
    role_bytes: usize,
    view_bytes: usize,
    protection_visits: usize,
}

#[no_mangle]
unsafe extern "C" fn bm_scene_copy_stats(handle: *const c_void, out: *mut Copies) -> bool {
    // SAFETY: exclusive console thread, live sink and caller-owned destination.
    let Some(scene) = (unsafe { handle.cast::<Sink>().as_ref() }).and_then(|s| s.scene.as_ref())
    else {
        return false;
    };
    if out.is_null() {
        return false;
    }
    unsafe { out.write(scene.pending.copies) };
    true
}

#[derive(Default)]
pub(super) struct Pending {
    input: Option<Input>,
    views: Vec<View>,
    mask: Vec<bool>,
    borders: Vec<u8>,
    shape: (u16, u16),
    generation: Option<u64>,
    copies: Copies,
}

impl Pending {
    pub(super) fn queued_for(&self, shape: (u16, u16)) -> bool {
        self.input.is_some() && self.shape == shape
    }

    pub(super) fn invalidate(&mut self) {
        self.shape = (0, 0);
        self.input = None;
    }

    fn update(&mut self, j: usize, mask: &[bool], borders: &[u8]) -> bool {
        self.copies.protection_visits += 1;
        let mut changed = false;
        if self.mask[j] != mask[j] {
            self.mask[j] = mask[j];
            self.copies.mask_bytes += 1;
            changed = true;
        }
        if j < borders.len() && self.borders[j] != borders[j] {
            self.borders[j] = borders[j];
            self.copies.role_bytes += 1;
            changed = true;
        }
        changed
    }

    pub(super) unsafe fn queue(
        &mut self,
        input: &Input,
        views: &[View],
        shape: (u16, u16),
        mask: &[bool],
        borders: &[u8],
        dirty: &mut Vec<usize>,
    ) -> Option<()> {
        self.copies = Copies::default();
        // SAFETY: the host borrows both the descriptor and its index list
        // for prepare only. The pending input below retains neither.
        let delta = unsafe { input.protection.as_ref() };
        let len = mask.len();
        let cold = self.shape != shape
            || self.borders.len() != borders.len()
            || self.generation != delta.map(|d| d.base);
        if let Some(d) = delta {
            if d.generation == 0
                || d.count > len
                || (d.count > 0 && (d.indices.is_null() || d.generation == d.base))
            {
                return None;
            }
        }
        if cold {
            self.mask.clear();
            self.mask.extend_from_slice(mask);
            self.borders.clear();
            self.borders.extend_from_slice(borders);
            self.copies.mask_bytes = len;
            self.copies.role_bytes = borders.len();
            self.copies.protection_visits = len;
        } else if let Some(d) = delta {
            if d.count > 0 {
                // SAFETY: d.count entries were validated above. Check each
                // cell offset before indexing either protection plane.
                for &index in unsafe { std::slice::from_raw_parts(d.indices, d.count) } {
                    let j = index as usize;
                    if j >= len {
                        return None;
                    }
                    if self.update(j, mask, borders) {
                        dirty.push(j);
                    }
                }
            }
        } else {
            for &j in dirty.iter() {
                if j < len {
                    self.update(j, mask, borders);
                }
            }
        }
        // Resynchronizing a skipped publication must also reconsider old
        // ownership, even if all program generations stayed unchanged.
        if self.shape == shape && cold {
            dirty.clear();
            dirty.extend(0..len);
        } else {
            dirty.sort_unstable();
            dirty.dedup();
        }
        self.shape = shape;
        self.generation = delta.map(|d| d.generation);
        self.copies.view_bytes = update_views(&mut self.views, views)?;
        // A second prepare can supersede the first before presentation.
        let drain_open = input.drain_open
            || self
                .input
                .is_some_and(|prev| prev.drain_open && prev.drainage != environment::OPEN);
        self.input = Some(Input {
            drain_open,
            views: std::ptr::null(),
            view_count: 0,
            display: std::ptr::null(),
            borders: std::ptr::null(),
            protection: std::ptr::null(),
            ..*input
        });
        Some(())
    }
}

impl Scene {
    pub(in crate::fluitty) fn sync_staged(
        &mut self,
        frame: retained::Frame<'_>,
        graph: &fluitty_host_adapter::RetainedCompositor,
    ) -> Option<()> {
        let Some(input) = self.pending.input.take() else {
            return Some(());
        };
        let retained::Frame {
            rows,
            cols,
            raw,
            marks,
            ..
        } = frame;
        let pending = std::mem::take(&mut self.pending);
        if pending.shape != (rows, cols) || raw.len() != pending.mask.len() {
            return None;
        }
        let result = self.commit_source(
            &input,
            &pending.views,
            rows,
            cols,
            raw,
            &pending.mask,
            marks,
            &pending.borders,
            Some(graph),
        );
        self.pending = pending;
        result
    }
}
