//! Plan controls for one displayed terminal. Only FluiTTY owns material,
//! particles, glyph leases, simulation time and presentation damage.
use super::*;
#[path = "environment.rs"]
mod environment;
use fluitty_host_adapter::HostEngineSession;

#[repr(C)]
pub(super) struct Input {
    now: i64,
    wind: f32,
    celsius: f32,
    rain: f32,
    percent: u16,
    severity: u8,
    snow: bool,
    living: bool,
    clear: bool,
    snowman: bool,
    bar: bool,
    names: bool,
    local: bool,
    thunder: bool,
    air: u8,
    sky: [f32; 6],
    borders: *const u8,
}

pub(super) struct Scene {
    pub engine: HostEngineSession,
    source: Grid,
    shadow: Vec<BackmuxCell>,
    changes: Vec<SemanticOp>,
    shape: (u16, u16),
    revision: SourceRevision,
    environment: bool,
    living: Option<InstanceId>,
    start: EnvironmentReport,
    current: EnvironmentReport,
    target: EnvironmentReport,
    onset: i64,
    last: i64,
    due: Option<i64>,
}

impl Scene {
    fn new(mut profile: ViewProfile, rows: u16, cols: u16, now: i64) -> Option<Self> {
        profile.rows = rows;
        profile.cols = cols;
        let engine = HostEngineSession::new(
            1,
            profile,
            WorldConfig {
                policy: PerformancePolicy::Uncapped,
                max_particles: 131072,
                worker_threads: 2,
                ..Default::default()
            },
        )
        .ok()?;
        let calm = EnvironmentReport {
            ambient_c: -1.5,
            precip_rate_scale: 0.,
            ..Default::default()
        };
        Some(Self {
            engine,
            source: Grid::default(),
            shadow: Vec::new(),
            changes: Vec::new(),
            shape: (0, 0),
            revision: SourceRevision {
                pane_id: 1,
                ..Default::default()
            },
            environment: false,
            living: None,
            start: calm,
            current: calm,
            target: calm,
            onset: now,
            last: now,
            due: None,
        })
    }

    fn sync(
        &mut self,
        rows: u16,
        cols: u16,
        raw: &[BackmuxCell],
        mask: &[bool],
        marks: GetMarks,
        borders: &[u8],
    ) -> Option<()> {
        let resized = self.shape != (rows, cols);
        if !resized
            && self.shadow == raw
            && self
                .source
                .chrome
                .iter()
                .zip(mask)
                .all(|(c, m)| c.semantic.contains(SemanticFlags::PROTECTED_CHROME) == *m)
        {
            return Some(());
        }
        let previous = if resized {
            None
        } else {
            Some(self.shadow.as_slice())
        };
        self.source.update(raw, previous, cols, marks, mask)?;
        self.revision.commit_seq += 1;
        if resized {
            self.revision.buffer_epoch += 1;
            self.shape = (rows, cols);
            if let Some(id) = self.living.take() {
                self.engine.cancel_plan(id).ok()?;
            }
        }
        // feed_semantic_ops refreshes the whole canvas once per call.
        // Keep row order, but submit at most one batch per source commit.
        self.changes.clear();
        self.changes.try_reserve(self.source.runs.len()).ok()?;
        for &run in &self.source.runs {
            let i = usize::from(run.row) * usize::from(cols);
            let span = i + usize::from(run.col_start)..i + usize::from(run.col_end);
            for j in span.clone() {
                let c = &mut self.source.cells[j];
                // Only host-tagged divider cells may influence flow.
                // Their visible glyph remains in protected chrome.
                if mask[j] && borders.get(j).is_some_and(|b| *b != 0) && run.row > 0 {
                    *c = self.source.chrome[j];
                    c.semantic = SemanticFlags(SemanticFlags::DIVIDER);
                    continue;
                }
                match c.glyph {
                    GlyphRef::Blank | GlyphRef::Scalar(' ') => c.glyph = GlyphRef::Blank,
                    _ => c.semantic = SemanticFlags(SemanticFlags::TEXT_GLYPH),
                }
            }
            // The engine releases only the half-open columns in a run.
            // Never widen a hole through an intact or color-only support.
            if resized {
                continue;
            }
            let mut changed = span
                .filter(|&j| self.shadow[j].ch != raw[j].ch || self.shadow[j].marks != raw[j].marks)
                .peekable();
            while let Some(start) = changed.next() {
                let mut end = start + 1;
                while changed.next_if_eq(&end).is_some() {
                    end += 1;
                }
                self.changes.try_reserve(1).ok()?;
                self.changes.push(SemanticOp::WriteRun {
                    revision: self.revision,
                    run: DamageRun {
                        row: run.row,
                        col_start: (start - i) as u16,
                        col_end: (end - i) as u16,
                    },
                    payload: None,
                });
            }
        }
        if !self.changes.is_empty() {
            self.engine.feed_semantic_ops(&self.changes);
        }
        self.shadow.clear();
        self.shadow.extend_from_slice(raw);
        self.engine
            .sync_snapshot_with_font(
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
                        layout_seq: self.revision.buffer_epoch,
                        ..Default::default()
                    },
                },
                |ch| backmux::font::unifont_glyph(ch as u32),
            )
            .ok()
    }

    fn advance(&mut self, input: &Input) -> Option<()> {
        let now = input.now;
        let target = input.report();
        if target != self.target {
            self.start = self.current;
            self.target = target;
            self.onset = now;
        }
        if !self.environment && (input.local || input.snow || input.rain > 0. || input.snowman) {
            self.engine.apply_environment_report(&self.current);
            self.environment = true;
        }
        if input.snowman && self.engine.snowman_count() == 0 {
            self.engine.spawn_snowman(0.7);
        }
        if input.living {
            if let Some(id) = self.living.take() {
                self.engine.cancel_plan(id).ok()?;
            }
            self.living = Some(
                self.engine
                    .install_plan(fluitty_effects::living_type_plan())
                    .ok()?,
            );
        }
        // An engine lease is a bounding rectangle of seeded base glyphs.
        // Hand back immediately if either edge cuts a wide pair, including
        // after a concurrent PTY edit.
        if let Some(id) = self.living {
            let unsafe_edge = self.engine.all_active_leases().iter().any(|lease| {
                let stride = usize::from(self.shape.1);
                (lease.row_start..lease.row_end).any(|y| {
                    let row = usize::from(y) * stride;
                    self.shadow[row + usize::from(lease.col_start)].width == 0
                        || self.shadow[row + usize::from(lease.col_end) - 1].width == 2
                })
            });
            if unsafe_edge {
                self.engine.cancel_plan(id).ok()?;
                self.living = None;
            }
        }
        if self.due.is_some_and(|d| now < d) {
            return Some(());
        }
        if self.due.is_none() {
            self.last = now;
        }
        let next = environment::between(self.start, self.target, now - self.onset);
        if self.environment && self.current != next {
            self.engine.apply_environment_report(&next);
        }
        self.current = next;
        // Limit suspended-client debt. Ordinary late frames retain elapsed time.
        let elapsed = (now - self.last).clamp(0, 250);
        if elapsed > 0 {
            self.engine.step_ns(elapsed as u64 * 1_000_000);
        }
        self.last = now;
        let wake = self
            .engine
            .next_deadline_ns()
            .map(|n| n.div_ceil(1_000_000) as i64)
            .or_else(|| (self.current != self.target).then_some(16));
        // Stay on the clock's phase across ordinary late frames. Never
        // request a train of catch-up repaints after a suspended terminal.
        self.due = wake.map(|ms| {
            let period = ms.max(1);
            let prior = self.due.unwrap_or(now);
            now + period - (now - prior).rem_euclid(period)
        });
        Some(())
    }
}

#[no_mangle]
unsafe extern "C" fn bm_scene_due(handle: *const c_void, now: i64) -> i64 {
    let sink = unsafe { handle.cast::<Sink>().as_ref() };
    sink.and_then(|s| s.scene.as_ref()?.due)
        .map_or(-1, |d| (d - now).max(0))
}

// Called on the console thread before overlays, watermarks and feedback.
// All slices are borrowed for this call only, including on recovery.
#[no_mangle]
unsafe extern "C" fn bm_scene_prepare(
    handle: *mut c_void,
    input: &Input,
    rows: u16,
    cols: u16,
    raw: *const BackmuxCell,
    mask: *const bool,
    marks: GetMarks,
) -> bool {
    let Some(s) = (unsafe { handle.cast::<Sink>().as_mut() }) else {
        return false;
    };
    let mut prepare = || -> Option<()> {
        if input.clear {
            return None;
        }
        if s.scene.is_none() {
            if !input.local && !input.snow && input.rain <= 0. && !input.living && !input.snowman {
                return Some(());
            }
            s.scene = Some(Scene::new(
                s.presenter.profile().clone(),
                rows,
                cols,
                input.now,
            )?);
        }
        let len = usize::from(rows) * usize::from(cols);
        let scene = s.scene.as_mut()?;
        let bottom = rows.saturating_sub(u16::from(input.bar)).max(1);
        scene.engine.set_ground_bounds(Some(PlayableBounds {
            row_start: u16::from(input.names && bottom > 1),
            row_end: bottom,
            col_start: 0,
            col_end: cols,
        }));
        let borders = if input.borders.is_null() {
            &[][..]
        } else {
            // SAFETY: C supplies a borrowed cols × playable rows line grid.
            unsafe {
                std::slice::from_raw_parts(input.borders, usize::from(cols) * usize::from(bottom))
            }
        };
        scene.sync(
            rows,
            cols,
            unsafe { std::slice::from_raw_parts(raw, len) },
            unsafe { std::slice::from_raw_parts(mask, len) },
            marks,
            borders,
        )?;
        scene.advance(input)
    };
    if prepare().is_some() {
        return true;
    }
    s.scene = None;
    s.presenter
        .invalidate_endpoint(s.presenter.profile().epoch.saturating_add(1));
    s.revision = 0;
    input.clear
}

// Synchronous, ordered SGR events from the console thread. A down
// over empty terrain must leave the program's secondary button alone.
#[no_mangle]
unsafe extern "C" fn bm_scene_pointer(
    handle: *mut c_void,
    phase: u8,
    col: i32,
    row: i32,
    now: i64,
) -> bool {
    let Some(scene) = (unsafe { handle.cast::<Sink>().as_mut() }).and_then(|s| s.scene.as_mut())
    else {
        return false;
    };
    let engine = &mut scene.engine;
    let phase = match phase {
        3 => PointerPhase::Move,
        0 if scene.environment
            || engine.snowball_count() > 0
            || engine.world().pool().dormant_count() > 0 =>
        {
            PointerPhase::Down
        }
        1 if engine.is_secondary_grabbed() => PointerPhase::Drag,
        2 if engine.is_secondary_grabbed() => PointerPhase::Up,
        _ => return false,
    };
    let stamp = now.max(0) as u64;
    engine.handle_pointer_event_timed(
        phase != PointerPhase::Move,
        phase,
        col as f32,
        row as f32,
        stamp,
    );
    if phase == PointerPhase::Move {
        return false;
    }
    if phase == PointerPhase::Down
        && engine.world().snow_ref().hand.balls.held.is_none()
        && !engine.world().snowballs().balls().iter().any(|b| b.held)
    {
        engine.handle_pointer_event_timed(true, PointerPhase::Up, col as f32, row as f32, stamp);
        return false;
    }
    true
}

// Only the opt-in visual recording gets this copy. Keep the host shadow
// and the program's own transport untouched.
pub(super) fn capture(s: &Sink, out: &mut [BackmuxCell]) {
    let Some(scene) = s.scene.as_ref() else {
        return;
    };
    let (rows, cols) = scene.shape;
    let cells = scene
        .engine
        .compose_cells(Some(1), rows, cols, &s.grid.cells, &[], None);
    for (((dst, c), base), ui) in out
        .iter_mut()
        .zip(cells)
        .zip(&s.grid.cells)
        .zip(&s.grid.chrome)
    {
        if ui.semantic.contains(SemanticFlags::PROTECTED_CHROME) || c == *base {
            continue;
        }
        if c.glyph != base.glyph {
            dst.ch = match c.glyph {
                GlyphRef::Scalar(ch) => ch as u32,
                GlyphRef::Blank => 0,
                GlyphRef::Cluster(_) => continue,
            };
            dst.marks = 0;
        }
        dst.width = c.width;
        dst.attrs = c.attrs.0;
        dst.fg = c.fg.rgb;
        dst.bg = c.bg.rgb;
        dst.flags &= !15;
        for (color, idx, def, indexed) in
            [(c.fg, &mut dst.fg_idx, 1, 4), (c.bg, &mut dst.bg_idx, 2, 8)]
        {
            match color.provenance {
                ColorProvenance::Default => dst.flags |= def,
                ColorProvenance::Indexed(i) => {
                    *idx = i;
                    dst.flags |= indexed;
                }
                ColorProvenance::TrueColor => {}
            }
        }
    }
}

#[cfg(test)]
#[path = "scene_tests.rs"]
mod tests;
