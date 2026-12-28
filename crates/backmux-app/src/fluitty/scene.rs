//! Plan controls for one displayed terminal. Only FluiTTY owns material,
//! particles, glyph leases, simulation time and presentation damage.
use super::*;
use fluitty_host_adapter::HostEngineSession;

#[derive(Default, Copy, Clone, PartialEq, Debug)]
struct Weather {
    rate: f64,
    rain: f64,
    speed: f64,
    wind: f64,
    ambient: f64,
}

impl Weather {
    fn target(input: &Input, cols: u16) -> Self {
        let intensity = match input.severity {
            1 => 0.5,
            2 => 1.75,
            3 => 3.0,
            _ => 1.0,
        };
        let w = f64::from(input.wind).clamp(-1., 1.);
        Self {
            rate: if input.snow {
                f64::from(cols) * intensity * f64::from(input.percent.clamp(20, 500)) / 100.
            } else {
                0.
            },
            rain: f64::from(cols) * 3. * f64::from(input.rain.clamp(0., 1.)),
            speed: 2.6
                * match input.severity {
                    1 => 0.90,
                    2 => 1.05,
                    3 => 1.10,
                    _ => 1.,
                },
            wind: w * w.abs() * 4.,
            ambient: if input.celsius.is_finite() {
                f64::from(input.celsius)
            } else {
                -1.5
            },
        }
    }

    fn between(self, end: Self, elapsed: i64) -> Self {
        if elapsed >= 1600 {
            return end;
        }
        let x = elapsed.max(0) as f64 / 1600.;
        let t = x * x * (3. - 2. * x);
        let mix = |a: f64, b: f64| a + (b - a) * t;
        Self {
            rate: mix(self.rate, end.rate),
            rain: mix(self.rain, end.rain),
            speed: mix(self.speed, end.speed),
            wind: mix(self.wind, end.wind),
            ambient: mix(self.ambient, end.ambient),
        }
    }
}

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
}

pub(super) struct Scene {
    pub engine: HostEngineSession,
    source: Grid,
    shadow: Vec<BackmuxCell>,
    changes: Vec<SemanticOp>,
    shape: (u16, u16),
    revision: SourceRevision,
    weather: InstanceId,
    living: Option<InstanceId>,
    start: Weather,
    current: Weather,
    target: Weather,
    onset: i64,
    last: i64,
    due: Option<i64>,
}

impl Scene {
    fn new(mut profile: ViewProfile, rows: u16, cols: u16, now: i64) -> Option<Self> {
        profile.rows = rows;
        profile.cols = cols;
        let mut engine = HostEngineSession::new(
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
        let mut plan = fluitty_effects::weather_memory_plan();
        let emit = plan.nodes.iter_mut().find(|n| n.label == "snow_emit")?;
        emit.params
            .insert("rate_per_sec".into(), ParamValue::Float(0.));
        let weather = engine.install_plan(plan).ok()?;
        let calm = Weather {
            speed: 2.6,
            ambient: -1.5,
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
            weather,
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
        self.changes.try_reserve(usize::from(rows)).ok()?;
        let mut last_row = None;
        for &run in &self.source.runs {
            let i = usize::from(run.row) * usize::from(cols);
            let span = i + usize::from(run.col_start)..i + usize::from(run.col_end);
            for c in &mut self.source.cells[span.clone()] {
                match c.glyph {
                    GlyphRef::Blank | GlyphRef::Scalar(' ') => c.glyph = GlyphRef::Blank,
                    _ => c.semantic = SemanticFlags(SemanticFlags::TEXT_GLYPH),
                }
            }
            // This engine releases supports by row. Attribute-only redraws
            // and protected popups must never dislodge accumulated snow.
            if !resized
                && last_row != Some(run.row)
                && span
                    .into_iter()
                    .any(|j| self.shadow[j].ch != raw[j].ch || self.shadow[j].marks != raw[j].marks)
            {
                self.changes.push(SemanticOp::WriteRun {
                    revision: self.revision,
                    run,
                    payload: None,
                });
                last_row = Some(run.row);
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
        let target = Weather::target(input, self.shape.1);
        if target != self.target {
            self.start = self.current;
            self.target = target;
            self.onset = now;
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
        let next = self.start.between(self.target, now - self.onset);
        for (label, key, a, b) in [
            (
                "snow_emit",
                "snow_rate_per_sec",
                self.current.rate,
                next.rate,
            ),
            (
                "snow_emit",
                "rain_rate_per_sec",
                self.current.rain,
                next.rain,
            ),
            ("snow_emit", "snow_speed", self.current.speed, next.speed),
            ("snow_emit", "wind_x", self.current.wind, next.wind),
            (
                "solar_thaw",
                "ambient_c",
                self.current.ambient,
                next.ambient,
            ),
        ] {
            if a != b {
                self.engine
                    .set_plan_param(self.weather, label, key, ParamValue::Float(b))
                    .ok()?;
            }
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
            if !input.snow && input.rain <= 0. && !input.living && !input.snowman {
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
        scene.sync(
            rows,
            cols,
            unsafe { std::slice::from_raw_parts(raw, len) },
            unsafe { std::slice::from_raw_parts(mask, len) },
            marks,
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
unsafe extern "C" fn bm_scene_pointer(handle: *mut c_void, phase: u8, col: i32, row: i32) -> bool {
    let Some(scene) = (unsafe { handle.cast::<Sink>().as_mut() }).and_then(|s| s.scene.as_mut())
    else {
        return false;
    };
    let engine = &mut scene.engine;
    let phase = match phase {
        0 if engine.snowball_count() > 0 || engine.world().pool().dormant_count() > 0 => {
            PointerPhase::Down
        }
        1 if engine.is_secondary_grabbed() => PointerPhase::Drag,
        2 if engine.is_secondary_grabbed() => PointerPhase::Up,
        _ => return false,
    };
    engine.handle_pointer_event(true, phase, col as f32, row as f32);
    if phase == PointerPhase::Down && !engine.world().snowballs().balls().iter().any(|b| b.held) {
        engine.handle_pointer_event(true, PointerPhase::Up, col as f32, row as f32);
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
