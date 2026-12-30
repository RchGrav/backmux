//! The UI thread owns one retained graph per console endpoint. Nothing in the
//! graph holds pointers to the host after a submission returns.
use super::*;
use fluitty_host_adapter::{LayerBinding, RetainedCompositor, RetainedLayer};
use std::collections::HashMap;

#[repr(C)]
pub(crate) struct Paint {
    indices: *mut u32,
    tags: *mut u16,
    count: usize,
    capacity: usize,
    values: *mut BackmuxCell,
}

impl Paint {
    // The display owns one entry per cell. Watermarks and feedback use the
    // same validated index they just wrote in the display buffer.
    pub(crate) fn mark(&mut self, index: usize, tag: u16, value: BackmuxCell) {
        if index >= self.capacity {
            return;
        }
        // SAFETY: only the console constructs this journal, with frame capacity.
        unsafe {
            let slot = &mut *self.tags.add(index);
            if *slot == 0 {
                *self.indices.add(self.count) = index as u32;
                self.count += 1;
            }
            *self.values.add(index) = value;
            *slot = tag;
        }
    }
}

#[repr(C)]
struct RowDamage {
    first: u16,
    end: u16,
}

#[repr(C)]
struct Source {
    id: u64,
    generation: u64,
    base: u64,
    row: i32,
    col: i32,
    rows: i32,
    cols: i32,
    height: u16,
    width: u16,
    pan_up: u16,
    pan_right: u16,
    alternate: bool,
    cells: *const BackmuxCell,
    damage: *const RowDamage,
}

impl Source {
    // Validate the entire delta before staging a span. On a geometry mismatch
    // the complete source is authoritative, including rows outside the delta.
    fn ranges(&self) -> Option<&[RowDamage]> {
        if self.damage.is_null() {
            return None;
        }
        // SAFETY: a non-null delta borrows one span per source row for this call.
        let rows = unsafe { std::slice::from_raw_parts(self.damage, usize::from(self.height)) };
        rows.iter()
            .all(|d| (d.first == 0 && d.end == 0) || (d.first < d.end && d.end <= self.width))
            .then_some(rows)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(C)]
struct Edge {
    top: i32,
    left: i32,
    bottom: i32,
    right: i32,
    heavy: bool,
}

#[repr(C)]
pub(super) struct Display {
    sources: *const Source,
    count: usize,
    edges: *const Edge,
    edge_count: usize,
    paint: *const Paint,
    snapshot: bool,
    pub(super) shown: *mut BackmuxCell,
}

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
enum Key {
    Pane(u64),
    Zoom(u64),
    Widget(u16, usize),
    History(u64),
    Snapshot,
}

struct Entry {
    layer: RetainedLayer,
    size: (u16, u16),
    revision: SourceRevision,
    seen: u64,
    // Local widget contents survive a pose change. Live PTYs instead have
    // a screen-owned generation and never need a second raw backing store.
    content: Vec<(BackmuxCell, u8)>,
}

pub(super) struct Desktop {
    pub(super) graph: RetainedCompositor,
    layers: HashMap<Key, Entry>,
    revision: u64,
    cursor: Option<usize>,
    program_grabs: [Option<(u64, i32, i32)>; 3],
    edges: Vec<Edge>,
    strokes: Vec<StrokeId>,
    network: SurfaceId,
    group: JoinGroupId,
    style: Option<StrokeStyle>,
    titles: Vec<Vec<LabelSlot>>,
    scratch: Vec<CellRecord>,
}

pub(super) fn source_cell(
    raw: &BackmuxCell,
    marks: GetMarks,
    flags: u8,
    table: &mut ClusterTable,
) -> Option<CellRecord> {
    let mut c = convert(raw, marks, SemanticFlags(flags), table)?;
    if c.glyph == GlyphRef::Scalar(' ') && flags & SemanticFlags::PROTECTED_CHROME == 0 {
        c.glyph = GlyphRef::Blank;
    }
    Some(c)
}

impl Desktop {
    #[cfg(test)]
    fn new(rows: u16, cols: u16) -> Option<Self> {
        Self::with_scheduler(rows, cols, None)
    }

    fn with_scheduler(
        rows: u16,
        cols: u16,
        scheduler: Option<Arc<FluittyScheduler>>,
    ) -> Option<Self> {
        let mut graph = match scheduler {
            Some(sched) => RetainedCompositor::with_scheduler(rows, cols, sched),
            None => RetainedCompositor::new(rows, cols),
        };
        let group = graph.alloc_join_group();
        let network = graph.alloc_surface();
        // Split gutters and name rows are outside the PTY rectangles.
        // Keep their shared stroke surface below opaque views so transparent
        // frame interiors do not disable contiguous row evaluation.
        graph
            .surface(network, None, CellRect::new(0, 0, rows, cols), -1)
            .ok()?;
        Some(Self {
            graph,
            layers: HashMap::new(),
            revision: 0,
            cursor: None,
            program_grabs: [None; 3],
            edges: vec![],
            strokes: vec![],
            network,
            group,
            style: None,
            titles: vec![],
            scratch: vec![],
        })
    }

    fn retire(&mut self, key: Key) -> Option<()> {
        // A moving zoom and its background share a single PTY session.
        // Unbind both before retiring the session, independent of map order.
        if let Key::Pane(id) = key {
            self.retire(Key::Zoom(id))?;
        }
        if let Some(old) = self.layers.remove(&key) {
            let session = old.layer.session();
            old.layer.detach(&mut self.graph).ok()?;
            if !matches!(key, Key::Zoom(_)) {
                self.graph.remove_session(session).ok()?;
            }
        }
        Some(())
    }

    fn pane(&mut self, src: &Source, stack: i32, marks: GetMarks) -> Option<()> {
        let key = Key::Pane(src.id);
        let size = (src.height, src.width);
        let rect = CellRect::new(
            src.row,
            src.col,
            src.rows.try_into().ok()?,
            src.cols.try_into().ok()?,
        );
        let vp = ViewViewport {
            width_cols: rect.cols,
            height_rows: rect.rows,
            pan_up: src.pan_up,
            pan_right: src.pan_right,
        };
        if src.cells.is_null() || size.0 == 0 || size.1 == 0 || size.0 > 1000 || size.1 > 1000 {
            return None;
        }
        // SAFETY: bm_display borrows the screen cache, including delta, for one call.
        let raw = unsafe {
            std::slice::from_raw_parts(src.cells, usize::from(size.0) * usize::from(size.1))
        };
        // A zoom is a second viewport on the very same session. The
        // background stays live under the moving projection.
        if let Some(parent) = self.layers.get(&key).filter(|e| e.seen == self.revision) {
            let key = Key::Zoom(src.id);
            let session = parent.layer.session();
            let revision = parent.revision;
            if let Some(view) = self.layers.get_mut(&key) {
                view.layer
                    .place(&mut self.graph, rect, 150, Some(vp))
                    .ok()?;
                view.seen = self.revision;
            } else {
                let layer = RetainedLayer::attach(
                    &mut self.graph,
                    session,
                    LayerBinding::View(vp),
                    rect,
                    150,
                )
                .ok()?;
                self.layers.insert(
                    key,
                    Entry {
                        layer,
                        size,
                        revision,
                        seen: self.revision,
                        content: vec![],
                    },
                );
            }
            return Some(());
        }
        let old = self.layers.get(&key);
        let rebind = old.is_none_or(|e| e.size != size || e.revision.alt_screen != src.alternate);
        let revision = SourceRevision {
            pane_id: src.id,
            buffer_epoch: if rebind {
                self.revision
            } else {
                old?.revision.buffer_epoch
            },
            alt_screen: src.alternate,
            commit_seq: src.generation,
            output_seq: src.generation,
        };
        let changed = old.is_none_or(|e| e.revision != revision);
        let spans = old
            .filter(|e| changed && !rebind && e.revision.commit_seq == src.base)
            .and_then(|_| src.ranges());
        if rebind || (changed && spans.is_none()) {
            let mut table = ClusterTable::new();
            let cells = raw
                .iter()
                .map(|c| source_cell(c, marks, 0, &mut table))
                .collect::<Option<Vec<_>>>()?;
            let session = old
                .map(|e| e.layer.session())
                .unwrap_or_else(|| self.graph.alloc_session());
            self.graph
                .publish_session_full(session, size.0, size.1, revision, cells, table);
            if old.is_none() {
                let layer = RetainedLayer::attach(
                    &mut self.graph,
                    session,
                    LayerBinding::View(vp),
                    rect,
                    stack,
                )
                .ok()?;
                self.layers.insert(
                    key,
                    Entry {
                        layer,
                        size,
                        revision,
                        seen: self.revision,
                        content: vec![],
                    },
                );
                return Some(());
            }
        } else if let Some(ranges) = spans {
            let mut table = ClusterTable::new();
            for (r, d) in ranges.iter().enumerate() {
                if d.end == 0 {
                    continue;
                }
                let start = r * usize::from(size.1);
                self.scratch.clear();
                for c in &raw[start + usize::from(d.first)..start + usize::from(d.end)] {
                    self.scratch.push(source_cell(c, marks, 0, &mut table)?);
                }
                self.graph
                    .publish_session_span(
                        old?.layer.session(),
                        revision,
                        r as u16,
                        d.first,
                        &self.scratch,
                        Some(&table),
                    )
                    .ok()?;
            }
        }
        let e = self.layers.get_mut(&key)?;
        e.layer.place(&mut self.graph, rect, stack, Some(vp)).ok()?;
        e.seen = self.revision;
        e.size = size;
        e.revision = revision;
        Some(())
    }

    fn splits(
        &mut self,
        edges: &[Edge],
        style: Option<StrokeStyle>,
        titles: Vec<Vec<LabelSlot>>,
    ) -> Option<()> {
        if self.edges == edges && self.style == style && self.titles == titles {
            return Some(());
        }
        let keep = if style.is_some() {
            edges.len().min(titles.len())
        } else {
            0
        };
        while self.strokes.len() > keep {
            if let Some(stroke) = self.strokes.pop() {
                self.graph.remove(DrawOwner::Stroke(stroke)).ok()?;
            }
        }
        self.edges = edges.to_vec();
        self.style = style;
        self.titles = titles;
        if let Some(style) = style {
            for (idx, (edge, labels)) in edges.iter().zip(&self.titles).enumerate() {
                let Edge {
                    top,
                    left,
                    bottom,
                    right,
                    heavy,
                } = *edge;
                let id = if let Some(&existing) = self.strokes.get(idx) {
                    existing
                } else {
                    let fresh = self.graph.alloc_stroke();
                    self.strokes.push(fresh);
                    fresh
                };
                let bounds = CellRect::new(
                    top,
                    left,
                    (bottom - top + 1).try_into().ok()?,
                    (right - left + 1).try_into().ok()?,
                );
                let weight = if heavy {
                    StrokeWeight::Heavy
                } else {
                    StrokeWeight::Light
                };
                self.graph
                    .frame(
                        id,
                        self.network,
                        self.group,
                        bounds,
                        FrameEdgeStyles::uniform(weight, style),
                        labels.clone(),
                    )
                    .ok()?;
            }
        }
        Some(())
    }
}

#[path = "widgets.rs"]
mod widgets;

#[derive(Clone, Copy)]
pub(super) struct Frame<'a> {
    pub raw: &'a [BackmuxCell],
    pub mask: &'a [bool],
    pub roles: &'a [u8],
    pub rows: u16,
    pub cols: u16,
    pub marks: GetMarks,
    pub display: Option<&'a Display>,
}

impl Grid {
    pub(super) fn project_display(
        &mut self,
        frame: Frame<'_>,
        reset: bool,
        cursor: Option<usize>,
    ) -> Option<()> {
        let Frame {
            rows, cols, raw, ..
        } = frame;
        let stride = usize::from(cols);
        // A new epoch invalidates every cluster and pending surface binding.
        let cold = reset
            || self.clusters.len() > raw.len()
            || self
                .desktop
                .as_ref()
                .is_none_or(|d| d.graph.clusters().len() > raw.len());
        if cold {
            self.desktop = Some(Desktop::with_scheduler(rows, cols, self.scheduler.clone())?);
            self.cells.resize(raw.len(), CellRecord::default());
            self.chrome.resize(raw.len(), CellRecord::default());
            self.clusters.clear();
        }
        let d = self.desktop.as_mut()?;
        d.revision = d.revision.checked_add(1)?;
        d.stage(&frame)?;
        let report = d.graph.commit(d.revision);
        let base = d.graph.committed_frame();
        let mut runs = report.damage_runs;
        if cold {
            runs = (0..rows)
                .map(|row| DamageRun {
                    row,
                    col_start: 0,
                    col_end: cols,
                })
                .collect();
        } else if d.cursor != cursor {
            for i in [d.cursor, cursor].into_iter().flatten() {
                let col = (i % stride) as u16;
                runs.push(DamageRun {
                    row: (i / stride) as u16,
                    col_start: col,
                    col_end: col + 1,
                });
            }
            runs.sort_unstable_by_key(|r| (r.row, r.col_start));
        }
        d.cursor = cursor;
        self.runs.clear();
        let mut next = 0;
        for r in runs {
            let start = usize::from(r.row) * stride;
            let end = start + usize::from(r.col_end);
            for i in next.max(start + usize::from(r.col_start))..end {
                let mut cell = *base.cells.get(i)?;
                if let GlyphRef::Cluster(id) = cell.glyph {
                    let cluster = base.clusters.get(id)?;
                    cell.glyph = self.clusters.intern(cluster.base, &cluster.marks);
                }
                if cursor == Some(i) {
                    cell.semantic.0 |= SemanticFlags::CURSOR;
                }
                let (text, chrome) = if cell.semantic.contains(SemanticFlags::PROTECTED_CHROME) {
                    (CellRecord::default(), cell)
                } else {
                    (cell, CellRecord::default())
                };
                if !cold && self.cells[i] == text && self.chrome[i] == chrome {
                    continue;
                }
                self.cells[i] = text;
                self.chrome[i] = chrome;
                let x = (i - start) as u16;
                if let Some(last) = self.runs.last_mut() {
                    if last.row == r.row && last.col_end == x {
                        last.col_end += 1;
                        continue;
                    }
                }
                self.runs.push(DamageRun {
                    row: r.row,
                    col_start: x,
                    col_end: x + 1,
                });
            }
            next = next.max(end);
        }
        Some(())
    }
}

#[path = "picking.rs"]
mod picking;
#[cfg(feature = "fx")]
impl Display {
    pub(super) fn source_damage(
        &self,
        rows: u16,
        cols: u16,
        old: &[scene::View],
        views: &[scene::View],
        ink: Option<&mut Vec<usize>>,
        dirty: &mut Vec<usize>,
    ) -> Option<()> {
        if self.snapshot || views.is_empty() {
            dirty.clear();
            return Some(());
        }
        if self.sources.is_null() || self.count != views.len() {
            return None;
        }
        // SAFETY: host keeps both buffers valid until scene preparation returns.
        let sources = unsafe { std::slice::from_raw_parts(self.sources, self.count) };
        let paint = unsafe { self.paint.as_ref() }?;
        let stride = usize::from(cols);
        let len = stride * usize::from(rows);
        if paint.indices.is_null() || paint.count > len {
            return None;
        }
        // Hosts without explicit protection generations publish ownership
        // through the sparse paint journal. Include removed ink as well.
        if let Some(ink) = ink {
            if dirty.is_empty() {
                std::mem::swap(ink, dirty);
            } else {
                dirty.append(ink);
            }
            for &index in unsafe { std::slice::from_raw_parts(paint.indices, paint.count) } {
                if index as usize >= len {
                    return None;
                }
                ink.push(index as usize);
            }
            dirty.extend_from_slice(ink);
        }
        for ((src, prev), next) in sources.iter().zip(old).zip(views) {
            if prev.generation == next.generation {
                continue;
            }
            let right = src.col.saturating_add(src.cols).clamp(0, i32::from(cols)) as usize;
            let left = src.col.clamp(0, i32::from(cols)) as usize;
            if left >= right {
                continue;
            }
            let spans = (prev.generation == src.base && next.generation == src.generation)
                .then(|| src.ranges())
                .flatten();
            if let Some(ranges) = spans {
                for (y, d) in ranges.iter().enumerate() {
                    let row = src.row.saturating_add(y as i32);
                    if d.end == 0 || row < 0 || row >= i32::from(rows) {
                        continue;
                    }
                    let base = row as usize * stride;
                    let start = src.col.saturating_add(i32::from(d.first)).max(0) as usize;
                    let end = src.col.saturating_add(i32::from(d.end)).max(0) as usize;
                    dirty.extend(base + start.max(left)..base + end.min(right));
                }
            } else {
                for y in src.row.max(0)..src.row.saturating_add(src.rows).min(i32::from(rows)) {
                    let base = y as usize * stride;
                    dirty.extend(base + left..base + right);
                }
            }
        }
        Some(())
    }
}

#[cfg(test)]
#[path = "retained_tests.rs"]
mod tests;
