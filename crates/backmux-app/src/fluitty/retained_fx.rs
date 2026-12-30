//! Stage the current PTY bindings before stepping the world. The graph's
//! committed poses still describe the previous frame until the single commit.
use super::*;

impl Source {
    fn viewport(&self) -> Option<ViewViewport> {
        Some(ViewViewport {
            height_rows: self.rows.try_into().ok()?,
            width_cols: self.cols.try_into().ok()?,
            pan_up: self.pan_up,
            pan_right: self.pan_right,
        })
    }
}

impl Sink {
    pub(in crate::fluitty) fn present_effects(
        &mut self,
        mut input: Frame<'_>,
        reset: bool,
        want: &TerminalModeWant,
        write: WriteAll,
        context: *mut c_void,
    ) -> Option<(u64, usize)> {
        let scene = self.scene.as_mut()?;
        if self.grid.stage_display(input, reset).is_none() {
            input.display.take()?;
            self.grid.stage_display(input, true)?;
        }
        let d = self.grid.desktop.as_mut()?;
        scene.sync_staged(input, &d.graph)?;
        let engine = &mut scene.engine;
        // Preserve the same endpoint, including in-flight writes, across
        // attach, hide, reset and resize. Swap it back even on write failure.
        std::mem::swap(engine.output_mut(), &mut self.presenter);
        let result = engine
            .commit_and_present_retained(&mut d.graph, self.revision, want)
            .ok()
            .and_then(|slice| send(slice.bytes, slice.batch_id, write, context));
        std::mem::swap(engine.output_mut(), &mut self.presenter);
        result
    }
}

impl Display {
    pub(in crate::fluitty) fn source_damage(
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
                let viewport = src.viewport()?;
                for (y, d) in ranges.iter().enumerate() {
                    if d.end == 0 {
                        continue;
                    }
                    let span = viewport.source_rect_to_pane(
                        src.height,
                        src.width,
                        CellRect::new(y as i32, d.first.into(), 1, d.end - d.first),
                    );
                    let row = src.row.saturating_add(span.row);
                    if span.is_empty() || row < 0 || row >= i32::from(rows) {
                        continue;
                    }
                    let base = row as usize * stride;
                    let x = src.col.saturating_add(span.col);
                    let start = x.max(0) as usize;
                    let end = x.saturating_add(i32::from(span.cols)).max(0) as usize;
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
mod tests {
    use super::*;

    unsafe extern "C" fn marks(_: u32) -> *const u32 {
        std::ptr::null()
    }

    #[test]
    fn panned_source_and_cursor_follow_current_staging_before_the_only_commit() {
        let blank = BackmuxCell {
            width: 1,
            flags: 3,
            ..Default::default()
        };
        let mut tty = [blank; 4 * 6];
        // Lower-left pinning with one row of pan means source (1, 2)
        // is the first visible cell. Late ink in the C image is unrelated.
        tty[8].ch = 'X' as u32;
        let mut raw = [blank; 6];
        raw[0].ch = 'W' as u32;
        let mut damage = [const { RowDamage { first: 0, end: 0 } }; 4];
        damage[1] = RowDamage { first: 2, end: 3 };
        let source = Source {
            id: 17,
            generation: 1,
            base: 0,
            row: 0,
            col: 0,
            rows: 2,
            cols: 3,
            height: 4,
            width: 6,
            pan_up: 1,
            pan_right: 2,
            alternate: false,
            cells: tty.as_ptr(),
            damage: damage.as_ptr(),
        };
        let mut tags = [0; 6];
        let mut indices = [0; 6];
        let paint = Paint {
            indices: indices.as_mut_ptr(),
            tags: tags.as_mut_ptr(),
            count: 0,
            capacity: 6,
            values: raw.as_mut_ptr(),
        };
        let display = Display {
            sources: &source,
            count: 1,
            edges: [].as_ptr(),
            edge_count: 0,
            paint: &paint,
            snapshot: false,
            shown: std::ptr::null_mut(),
        };
        let mut dirty = Vec::new();
        let mut next = scene::View::default();
        next.generation = 1;
        display
            .source_damage(2, 3, &[scene::View::default()], &[next], None, &mut dirty)
            .unwrap();
        assert_eq!(dirty, [0]);
        let frame = Frame {
            rows: 2,
            cols: 3,
            raw: &raw,
            mask: &[false; 6],
            roles: &[0; 6],
            marks,
            display: Some(&display),
        };
        let mut d = Desktop::new(2, 3).unwrap();
        let profile = ViewProfile {
            endpoint_id: 1,
            epoch: 1,
            rows: 2,
            cols: 3,
            ..Default::default()
        };
        let mut engine =
            fluitty_host_adapter::HostEngineSession::new(1, profile, WorldConfig::default())
                .unwrap();
        for col in [0, 1, 2, 2] {
            d.revision += 1;
            d.stage(&frame).unwrap();
            let point = CellPoint::new(0, 0);
            let glyph = d
                .graph
                .staged_physical_layers()
                .find_map(|l| l.source_cell(point).map(|(_, _, c)| c.glyph));
            assert_eq!(glyph, Some(GlyphRef::Scalar('X')));
            let want = TerminalModeWant {
                cursor_visible: true,
                cursor_col: col,
                ..Default::default()
            };
            let slice = engine
                .commit_and_present_retained(&mut d.graph, d.revision, &want)
                .unwrap();
            let (id, len) = (slice.batch_id, slice.bytes.len());
            if len > 0 {
                accepted(engine.output_mut(), id, len);
            }
            assert_eq!(d.graph.cell_at(0, 0).unwrap().glyph, GlyphRef::Scalar('X'));
            if d.revision == 1 {
                // Cover the empty cells after the first commit. The cursor must
                // erase the tint at its new location and restore the prior one.
                d.graph.set_atmospheric_tints(&[1, 2].map(|col| CellBgTint {
                    optics: None,
                    row: 0,
                    col,
                    rgb: [40, 120, 200],
                    alpha: 255,
                }));
                continue;
            }
            for x in [1, 2] {
                assert_eq!(
                    d.graph.cell_at(0, x).unwrap().bg.provenance == ColorProvenance::Default,
                    x == col
                );
            }
            if d.revision == 4 {
                assert!(engine.last_retained_damage().is_empty());
            } else {
                assert!(!engine.last_retained_damage().is_empty());
            }
        }
    }
}
