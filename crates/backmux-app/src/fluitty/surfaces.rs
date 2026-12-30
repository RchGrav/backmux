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
        self.sync_views(&[], rows, cols, raw, mask, marks, borders, None)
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
        let edits = self.sync_views(views, rows, cols, raw, mask, marks, borders, graph)?;
        if self.sidecar.is_attached() {
            if previous_revision.buffer_epoch != self.revision.buffer_epoch
                || previous_bounds != self.engine.world().ground_bounds()
            {
                // Geometry changes also invalidate leases and resize the canvas.
                let _ = self.record_behavior_checkpoint(true);
            } else if previous_revision != self.revision {
                let elapsed = if self.due.is_some_and(|d| input.now >= d) {
                    (input.now - self.last).clamp(0, 250) as u64
                } else {
                    0
                };
                self.record_source_edits(&edits, elapsed)?;
            }
        }
        self.advance(input)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn sync_views(
        &mut self,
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
            || self.views.iter().zip(views).any(|(old, new)| {
                View {
                    generation: new.generation,
                    ..*old
                } != *new
            });
        let rebuild = resized || self.source.clusters.len() > raw.len();
        if layout {
            self.layout_seq += 1;
            if let Some(id) = self.living.take() {
                self.engine.cancel_plan(id).ok()?;
            }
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
            .map(|g| g.physical_layers().collect::<Vec<_>>());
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
            self.views.clear();
            self.views.try_reserve(views.len()).ok()?;
            self.views.extend_from_slice(views);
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

#[derive(Default)]
pub(super) struct Pending {
    input: Option<Input>,
    views: Vec<View>,
    mask: Vec<bool>,
    borders: Vec<u8>,
}
impl Pending {
    pub(super) fn queue(&mut self, input: &Input, views: &[View], mask: &[bool], borders: &[u8]) {
        self.views.clear();
        self.views.extend_from_slice(views);
        self.mask.clear();
        self.mask.extend_from_slice(mask);
        self.borders.clear();
        self.borders.extend_from_slice(borders);
        self.input = Some(Input {
            views: std::ptr::null(),
            view_count: 0,
            display: std::ptr::null(),
            borders: std::ptr::null(),
            ..*input
        });
    }
}

impl Scene {
    pub(in crate::fluitty) fn sync_committed(
        &mut self,
        grid: &Grid,
        rows: u16,
        cols: u16,
        raw: &[BackmuxCell],
        marks: GetMarks,
    ) -> Option<()> {
        let Some(input) = self.pending.input.take() else {
            return Some(());
        };
        let graph = &grid.desktop.as_ref()?.graph;
        let pending = std::mem::take(&mut self.pending);
        if raw.len() != pending.mask.len() {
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
