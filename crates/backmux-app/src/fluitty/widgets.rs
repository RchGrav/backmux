//! Convert only host-painted ranges into local retained regions. An unchanged
//! rectangle can move without publishing its cells again.
use super::*;

impl Frame<'_> {
    fn title(&self, y: u16, x: u16, end: u16, edge: &Edge) -> Option<LabelSlot> {
        let row = usize::from(y) * usize::from(self.cols);
        let span = self.raw.get(row + usize::from(x)..row + usize::from(end))?;
        let mut clusters = ClusterTable::new();
        let first = convert(
            span.first()?,
            self.marks,
            SemanticFlags::default(),
            &mut clusters,
        )?;
        let mut text = String::new();
        for c in span {
            let cell = convert(c, self.marks, SemanticFlags::default(), &mut clusters)?;
            if (cell.fg, cell.bg, cell.attrs, cell.link_id)
                != (first.fg, first.bg, first.attrs, first.link_id)
            {
                return None;
            }
            match cell.glyph {
                GlyphRef::Scalar(ch) => text.push(ch),
                GlyphRef::Cluster(h) => {
                    let cluster = clusters.get(h)?;
                    text.push(cluster.base);
                    text.extend(&cluster.marks);
                }
                GlyphRef::Blank if c.width == 0 => {}
                GlyphRef::Blank => text.push(' '),
            }
        }
        if measure_single_line(&text, None).total_cols != end - x {
            return None;
        }
        Some(LabelSlot {
            edge: FrameEdge::Top,
            offset: (i32::from(x) - edge.left).try_into().ok()?,
            max_cols: end - x,
            text,
            style: TextRunStyle {
                fg: first.fg,
                bg: Some(first.bg),
                attrs: first.attrs,
                link_id: first.link_id,
                opaque: true,
            },
            action: Some(HitActionId(16)),
            action_priority: 1,
        })
    }
    fn flags(&self, i: usize) -> u8 {
        self.roles.get(i).copied().unwrap_or_default()
            | if self.mask[i] {
                SemanticFlags::PROTECTED_CHROME
            } else {
                0
            }
    }
}

impl Desktop {
    pub(super) fn stage(&mut self, f: &Frame<'_>) -> Option<()> {
        let mut style = None;
        let mut titles = Vec::new();
        let mut edges = &[][..];
        if let Some(display) = f.display.filter(|d| !d.snapshot) {
            if display.count > 72
                || display.edge_count > 72
                || display.sources.is_null()
                || display.edges.is_null()
            {
                return None;
            }
            // SAFETY: both arrays belong to the console and are bounded by 72.
            let sources = unsafe { std::slice::from_raw_parts(display.sources, display.count) };
            edges = unsafe { std::slice::from_raw_parts(display.edges, display.edge_count) };
            for (i, source) in sources.iter().enumerate() {
                // A collapsed viewport owns no cells. Retire any previous
                // binding at the end of staging, as for an absent source.
                if source.rows <= 0 || source.cols <= 0 {
                    continue;
                }
                if source.cells.is_null() {
                    self.widget(
                        f,
                        Key::History(source.id),
                        CellRect::new(
                            source.row,
                            source.col,
                            source.rows.try_into().ok()?,
                            source.cols.try_into().ok()?,
                        ),
                    )?;
                } else {
                    self.pane(source, i as i32, f.marks)?;
                }
            }
            // SAFETY: paint arrays have display area capacity. Only indices
            // written this frame are read, including watermark and pointer ink.
            let paint = unsafe { display.paint.as_ref() }?;
            if paint.capacity != f.raw.len()
                || paint.count > f.raw.len()
                || paint.values.is_null()
                || paint.tags.is_null()
                || paint.indices.is_null()
            {
                return None;
            }
            // Only draw commands populate this sparse plane. PTY cells and
            // immutable history images are bound separately, never sampled
            // from the flattened capture buffer for live widget updates.
            let commands = Frame {
                raw: unsafe { std::slice::from_raw_parts(paint.values, paint.capacity) },
                ..*f
            };
            let f = &commands;
            let tags = unsafe { std::slice::from_raw_parts(paint.tags, f.raw.len()) };
            let indices = unsafe { std::slice::from_raw_parts(paint.indices, paint.count) };
            // Editing a name with Info hidden, or a one-row pane, can
            // temporarily put a name bar inside the first PTY row.
            let top_overlap = sources.iter().any(|s| s.row == 0);
            let mut points = Vec::with_capacity(indices.len());
            for &pos in indices {
                let i = pos as usize;
                let tag = *tags.get(i)?;
                // The C viewport clears chrome for PTY content and slack.
                if !f.mask[i] && tag < 100 {
                    continue;
                }
                let over_text = top_overlap
                    && i < usize::from(f.cols)
                    && sources.iter().any(|s| {
                        s.row == 0 && s.col <= i as i32 && (i as i32) < s.col.saturating_add(s.cols)
                    });
                if tag == 2 && !edges.is_empty() && !over_text {
                    if style.is_none() {
                        let cell = convert(
                            &f.raw[i],
                            f.marks,
                            SemanticFlags::default(),
                            &mut ClusterTable::new(),
                        )?;
                        style = Some(StrokeStyle {
                            fg: cell.fg,
                            bg: Some(cell.bg),
                            attrs: cell.attrs,
                            priority: 0,
                        });
                    }
                    continue;
                }
                points.push((
                    if tag == 16 && over_text { 1 } else { tag },
                    (i / usize::from(f.cols)) as u16,
                    (i % usize::from(f.cols)) as u16,
                ));
            }
            titles.resize_with(edges.len(), Vec::new);
            points.sort_unstable();
            // Coalesce each owner's adjacent equal-width rows. A covered
            // section is a separate region, never a transparent space.
            let mut regions: Vec<(u16, CellRect)> = vec![];
            let mut prev = HashMap::new();
            let mut iter = points.into_iter().peekable();
            while let Some((tag, y, x)) = iter.next() {
                let mut end = x + 1;
                while iter.peek() == Some(&(tag, y, end)) {
                    end += 1;
                    iter.next();
                }
                // A name occupies the inside of the existing ┤...├ control.
                // Edited or clipped labels retain their exact styled cell runs.
                if tag == 16 && style.is_some() {
                    if let Some((index, edge)) = edges.iter().enumerate().find(|(_, e)| {
                        e.top == i32::from(y) && e.left < i32::from(x) && e.right >= i32::from(end)
                    }) {
                        if let Some(slot) = f.title(y, x, end, edge) {
                            titles[index].push(slot);
                            continue;
                        }
                    }
                }
                let key = (tag, x, end);
                if let Some(&idx) = prev.get(&key) {
                    let rect: &mut (u16, CellRect) = regions.get_mut(idx)?;
                    if rect.1.row + i32::from(rect.1.rows) == i32::from(y) {
                        rect.1.rows += 1;
                        continue;
                    }
                }
                prev.insert(key, regions.len());
                regions.push((tag, CellRect::new(y.into(), x.into(), 1, end - x)));
            }
            let mut last = None;
            let mut n = 0;
            for (tag, rect) in regions {
                if last != Some(tag) {
                    n = 0;
                    last = Some(tag);
                }
                self.widget(f, Key::Widget(tag, n), rect)?;
                n += 1;
            }
        } else {
            // Historical playback and pre-composed travel tiles have no
            // live source handle. Bind their explicit immutable image.
            self.widget(f, Key::Snapshot, CellRect::new(0, 0, f.rows, f.cols))?;
        }
        self.splits(edges, style, titles)?;
        let stale: Vec<_> = self
            .layers
            .iter()
            .filter_map(|(k, v)| (v.seen != self.revision).then_some(*k))
            .collect();
        for key in stale {
            self.retire(key)?;
        }
        Some(())
    }

    fn widget(&mut self, f: &Frame<'_>, key: Key, rect: CellRect) -> Option<()> {
        // History widgets read the already-composited host grid directly.
        let rect = rect.intersect(CellRect::new(0, 0, f.rows, f.cols));
        if rect.is_empty() {
            return Some(());
        }
        let size = (rect.rows, rect.cols);
        let stack = match key {
            Key::Widget(tag, _) => 200 + i32::from(tag),
            _ => 0,
        };
        let rev = SourceRevision {
            commit_seq: self.revision,
            ..Default::default()
        };
        let width = usize::from(rect.cols);
        let row_start =
            |r: usize| (rect.row as usize + r) * usize::from(f.cols) + rect.col as usize;
        let at = |i: usize| (f.raw[i], f.flags(i));
        let mut table = ClusterTable::new();
        if let Some(e) = self.layers.get_mut(&key).filter(|e| e.size == size) {
            e.seen = self.revision;
            e.layer.place(&mut self.graph, rect, stack, None).ok()?;
            for (r, row) in e.content.chunks_exact_mut(width).enumerate() {
                let base = row_start(r);
                // FluiTTY copies the backing row on each publication. Use
                // one bounding span even when edits in a row are disjoint.
                let changed = |&x: &usize| row[x] != at(base + x);
                let Some(start) = (0..width).find(changed) else {
                    continue;
                };
                let last = (start + 1..width).rfind(changed).unwrap_or(start);
                self.scratch.clear();
                for x in start..=last {
                    let (raw, flags) = at(base + x);
                    self.scratch
                        .push(source_cell(&raw, f.marks, flags, &mut table)?);
                }
                self.graph
                    .publish_session_span(
                        e.layer.session(),
                        rev,
                        r as u16,
                        start as u16,
                        &self.scratch,
                        Some(&table),
                    )
                    .ok()?;
                for (old, i) in row[start..=last].iter_mut().zip(base + start..) {
                    *old = at(i);
                }
                e.revision = rev;
            }
            return Some(());
        }
        // Reuse the private session when a region changes shape.
        let session = if let Some(old) = self.layers.remove(&key) {
            let session = old.layer.session();
            old.layer.detach(&mut self.graph).ok()?;
            session
        } else {
            self.graph.alloc_session()
        };
        let mut content = Vec::with_capacity(usize::from(rect.rows) * width);
        for r in 0..usize::from(rect.rows) {
            let base = row_start(r);
            content.extend((base..base + width).map(at));
        }
        let cells = content
            .iter()
            .map(|(raw, flags)| source_cell(raw, f.marks, *flags, &mut table))
            .collect::<Option<Vec<_>>>()?;
        self.graph
            .publish_session_full(session, size.0, size.1, rev, cells, table);
        // A frozen region ignores subsequent span publications. A pinned
        // view of the private image session also enables FluiTTY's contiguous
        // row evaluator without binding the image to a live PTY.
        let binding = match key {
            Key::Snapshot | Key::History(_) => {
                LayerBinding::View(ViewViewport::pinned(rect.cols, rect.rows))
            }
            _ => LayerBinding::Region(RegionCaptureMode::Live),
        };
        let layer = RetainedLayer::attach(&mut self.graph, session, binding, rect, stack).ok()?;
        if matches!(key, Key::Widget(..)) {
            self.graph
                .set_layer_policy(layer.surface(), true, false)
                .ok()?;
        }
        self.layers.insert(
            key,
            Entry {
                layer,
                size,
                revision: rev,
                seen: self.revision,
                content,
            },
        );
        Some(())
    }
}

#[cfg(test)]
#[path = "widget_tests.rs"]
mod tests;
