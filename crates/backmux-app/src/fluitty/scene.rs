//! Weather controls for one displayed terminal. Only FluiTTY owns material,
//! particles, glyph leases, simulation time and presentation damage.
use super::*;
#[path = "behavior_archive.rs"]
mod archive;
#[path = "behavior_source.rs"]
mod behavior_source;
#[path = "environment.rs"]
mod environment;
#[path = "behavior_replay.rs"]
mod replay;
#[path = "scene_behavior.rs"]
mod scene_behavior;
#[cfg(feature = "web")]
pub(crate) use archive::render_archive;
#[cfg(all(test, feature = "web"))]
pub(crate) use replay::behavior_frame;
#[path = "smooth.rs"]
mod smooth;
#[path = "surfaces.rs"]
mod surfaces;
use backmux_weather::{EffectControls, EnvImpulse, EnvironmentReport, SnowSeverity};
use fluitty_host_adapter::HostEngineSession;
pub(super) use surfaces::View;

#[derive(Clone, Copy)]
#[repr(C)]
pub(super) struct Input {
    now: i64,
    wind: f32,
    celsius: f32,
    rain: f32,
    percent: u16,
    severity: u8,
    snow: bool,
    smooth_scroll: bool,
    clear: bool,
    snowman: bool,
    hidden: bool,
    bar: bool,
    names: bool,
    local: bool,
    thunder: bool,
    air: u8,
    sky: [f32; 6],
    views: *const View,
    view_count: usize,
    display: *const retained::Display,
    borders: *const u8,
    protection: *const surfaces::ProtectionDelta,
    water_flow: u8,
    drainage: u8,
    inhabitants: bool,
    drain_open: bool,
    scroll: smooth::Motion,
}

pub(super) struct Scene {
    pub engine: HostEngineSession,
    source: Grid,
    pending: surfaces::Pending,
    views: Vec<View>,
    ink: Vec<usize>,
    dirty: Vec<usize>,
    layout_seq: u64,
    changes: Vec<SemanticOp>,
    shape: (u16, u16),
    revision: SourceRevision,
    scrolling: Option<smooth::Active>,
    environment: bool,
    drain_until: Option<u64>,
    start: EnvironmentReport,
    current: EnvironmentReport,
    target: EnvironmentReport,
    onset: i64,
    last: i64,
    due: Option<i64>,
    uncapped: bool,
    pub(super) hidden: bool,
    pub(super) sidecar: behavior_sidecar::SidecarRecorder,
    checkpoint_ns: u64,
    follower: Option<Box<Sink>>,
    receiver: Option<Box<replay::Receiver>>,
}

/// Update coupled material inputs in one command. The population switch
/// has independent state and only needs an update on a change.
pub(super) fn apply_report(
    engine: &mut HostEngineSession,
    report: &EnvironmentReport,
) -> Result<(), String> {
    use fluitty_scene_api::package::ControlValue;
    engine.apply_environment_report(report);
    let enabled = ControlValue::Bool(report.inhabitants);
    if engine
        .world()
        .control("inhabitants")
        .is_some_and(|v| v != enabled)
    {
        engine.set_control("inhabitants", enabled)?;
    }
    Ok(())
}

impl Scene {
    #[cfg(test)]
    fn new(profile: ViewProfile, rows: u16, cols: u16, now: i64) -> Option<Self> {
        Self::with_scheduler(
            profile,
            rows,
            cols,
            now,
            Arc::new(FluittyScheduler::with_workers(2)),
        )
    }

    fn with_scheduler(
        mut profile: ViewProfile,
        rows: u16,
        cols: u16,
        now: i64,
        scheduler: Arc<FluittyScheduler>,
    ) -> Option<Self> {
        profile.rows = rows;
        profile.cols = cols;
        let uncapped = std::env::var_os("BACKMUX_UNCAPPED").is_some_and(|v| v == "1");
        let engine = HostEngineSession::with_scheduler(
            1,
            profile,
            WorldConfig {
                policy: if uncapped {
                    PerformancePolicy::Uncapped
                } else {
                    PerformancePolicy::Auto
                },
                max_particles: 131072,
                worker_threads: scheduler.configured_workers(),
                ..Default::default()
            },
            Arc::clone(&scheduler),
        )
        .ok()?;
        let calm = EnvironmentReport {
            ambient_c: -1.5,
            precip_rate_scale: 0.,
            ..Default::default()
        };
        Some(Self {
            engine,
            source: Grid {
                scheduler: Some(scheduler),
                ..Grid::default()
            },
            pending: Default::default(),
            views: Vec::new(),
            ink: Vec::new(),
            dirty: Vec::new(),
            layout_seq: 0,
            changes: Vec::new(),
            shape: (0, 0),
            revision: SourceRevision {
                pane_id: 0,
                ..Default::default()
            },
            scrolling: None,
            environment: false,
            drain_until: None,
            start: calm,
            current: calm,
            target: calm,
            onset: now,
            last: now,
            due: None,
            uncapped,
            hidden: false,
            sidecar: behavior_sidecar::SidecarRecorder::new(
                behavior_sidecar::BehaviorAttachment::Detached,
                None,
                1,
                1,
                1,
            ),
            checkpoint_ns: 0,
            follower: None,
            receiver: None,
        })
    }

    // A scroll command and its replacement seeds belong to the same
    // acquisition frame. Older cuts must see neither half of the update.
    fn input_elapsed_ms(&self, now: i64) -> u64 {
        if self.due.is_some_and(|d| now >= d) {
            now.saturating_sub(self.last).clamp(0, 250) as u64
        } else {
            0
        }
    }

    fn advance(&mut self, input: &Input) -> Option<()> {
        let mut structural_change = false;
        let now = input.now;
        let mut target = input.report();
        // The pinned engine has a level-triggered outlet. Give a single
        // request one simulation second of flow without changing the mode.
        let sim_ns = self.engine.world().sim_time_ns();
        if input.drainage == environment::OPEN {
            self.drain_until = None;
        } else if input.drain_open {
            self.drain_until = Some(sim_ns.saturating_add(1_000_000_000));
        } else if self.drain_until.is_some_and(|until| sim_ns >= until) {
            self.drain_until = None;
        }
        target.drain_open |= self.drain_until.is_some();
        // Switches take effect at the next boundary without restarting a fade.
        let switches = |r: &mut EnvironmentReport| {
            r.water_flow = target.water_flow;
            r.drainage = target.drainage;
            r.inhabitants = target.inhabitants;
            r.drain_open = target.drain_open;
        };
        switches(&mut self.target);
        if target != self.target {
            self.start = self.current;
            self.target = target;
            self.onset = now;
        }
        if !self.environment && (input.local || input.snow || input.rain > 0. || input.snowman) {
            switches(&mut self.current);
            self.engine
                .install_package(&backmux_weather::package(&self.current))
                .ok()?;
            self.environment = true;
            structural_change = true;
        }
        if input.snowman && self.engine.snowman_count() == 0 {
            self.engine.spawn_snowman(0.7);
            structural_change = true;
        }
        if self.hidden != input.hidden {
            self.hidden = input.hidden;
            self.engine.set_effects_visible(!input.hidden);
        }
        if structural_change && self.sidecar.is_attached() {
            let _ = self.record_behavior_checkpoint(false);
        }
        if self.due.is_some_and(|d| now < d) {
            return Some(());
        }
        if self.due.is_none() {
            self.last = now;
        }
        // T1 (#188): advance strictly by true elapsed monotonic time across all
        // presentation rates (30/60/144/uncapped) — never inject synthetic 16 ms
        // steps on uncapped frames. Limit suspended-client debt to 250 ms.
        let elapsed = (now - self.last).clamp(0, 250);
        let mut next = environment::between(self.start, self.target, now - self.onset);
        switches(&mut next);
        if self.environment && self.current != next {
            apply_report(&mut self.engine, &next).ok()?;
            self.record_env_update(&next, input.severity, input.rain, elapsed as u64);
        }
        self.current = next;
        if elapsed > 0 {
            self.engine.step_retained_ns(elapsed as u64 * 1_000_000);
            self.last = now;
            self.record_behavior_progress();
        } else if now > self.last {
            self.last = now;
        }
        let wake = self
            .engine
            .next_deadline_ns()
            .map(|n| n.div_ceil(1_000_000) as i64)
            .or_else(|| (self.current != self.target || self.drain_until.is_some()).then_some(16));
        // Stay on the clock's phase across ordinary late frames. Never
        // request a train of catch-up repaints after a suspended terminal.
        self.due = wake.map(|ms| {
            if self.uncapped {
                return now.saturating_add(1);
            }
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
            if !input.local
                && !input.snow
                && input.rain <= 0.
                && !input.snowman
                && !input.smooth_scroll
            {
                return Some(());
            }
            let shared_sched = s
                .grid
                .scheduler
                .get_or_insert_with(shared_host_scheduler)
                .clone();
            s.scene = Some(Scene::with_scheduler(
                s.presenter.profile().clone(),
                rows,
                cols,
                input.now,
                shared_sched,
            )?);
        }
        let len = usize::from(rows) * usize::from(cols);
        let scene = s.scene.as_mut()?;
        let bottom = rows.saturating_sub(u16::from(input.bar)).max(1);
        let borders = if input.borders.is_null() {
            &[][..]
        } else {
            // SAFETY: C supplies a borrowed cols × playable rows line grid.
            unsafe {
                std::slice::from_raw_parts(input.borders, usize::from(cols) * usize::from(bottom))
            }
        };
        let views = if input.view_count == 0 {
            &[][..]
        } else {
            if input.views.is_null() || input.view_count > 72 {
                return None;
            }
            // SAFETY: owned by the compositor for this synchronous call.
            unsafe { std::slice::from_raw_parts(input.views, input.view_count) }
        };
        // If another prepare supersedes a queued frame before presentation,
        // keep its small ownership delta until the graph actually commits.
        if !scene.pending.queued_for((rows, cols)) {
            scene.dirty.clear();
        }
        // SAFETY: live source and paint arrays are borrowed from mux_scene_prepare.
        if let Some(display) = unsafe { input.display.as_ref() } {
            display.source_damage(
                rows,
                cols,
                &scene.views,
                views,
                input.protection.is_null().then_some(&mut scene.ink),
                &mut scene.dirty,
            )?;
        }
        // Hold only owned metadata until the current source views are
        // staged. Chrome drawn after this point cannot become a ledge.
        if !views.is_empty() && !input.display.is_null() {
            // SAFETY: the optional delta and indices expire with this call.
            return unsafe {
                scene.pending.queue(
                    input,
                    views,
                    (rows, cols),
                    std::slice::from_raw_parts(mask, len),
                    borders,
                    &mut scene.dirty,
                )
            };
        }
        scene.pending.invalidate();
        scene.commit_source(
            input,
            views,
            rows,
            cols,
            unsafe { std::slice::from_raw_parts(raw, len) },
            unsafe { std::slice::from_raw_parts(mask, len) },
            marks,
            borders,
            None,
        )
    };
    if prepare().is_some() {
        return true;
    }
    s.scene = None;
    // Recheck all cells formerly covered by effects without clearing the terminal.
    s.grid.desktop = None;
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
    if scene.hidden {
        return false;
    }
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
    // RC2 captures the button immediately, then integrates the queued
    // gesture on a tick. A miss must never enqueue a Down or synthetic Up.
    if phase == PointerPhase::Down
        && scene.environment
        && !engine.can_grab_at(col as f32, row as f32)
    {
        return false;
    }
    // The engine clock parks between gestures. Anchor a new burst at
    // the committed tick and retain its sub-frame spacing. Applying raw
    // uptime here can leave an Up queued for the entire idle interval.
    if scene.due.is_none() {
        scene.last = now;
        scene.due = Some(now);
    }
    let stamp = engine.world().primary_clock().sim_time_ns() / 1_000_000
        + now.saturating_sub(scene.last).clamp(0, 250) as u64;
    let is_secondary = phase != PointerPhase::Move;
    engine.handle_pointer_event_timed(is_secondary, phase, col as f32, row as f32, stamp);
    scene.record_pointer_input(stamp, phase, is_secondary, col, row);
    if phase == PointerPhase::Move {
        return false;
    }
    if phase == PointerPhase::Down && !scene.environment && scene.engine.held_body().is_none() {
        scene.engine.handle_pointer_event_timed(
            true,
            PointerPhase::Up,
            col as f32,
            row as f32,
            stamp,
        );
        scene.record_pointer_input(stamp, PointerPhase::Up, true, col, row);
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
    if scene.hidden {
        return;
    }
    // A retained endpoint already resolved these cells, including all
    // foreground chrome. Never rasterize its world a second time for capture.
    if let Some(d) = s
        .grid
        .desktop
        .as_ref()
        .filter(|d| d.graph.subpixel_canvas().is_some())
    {
        for ((dst, c), base) in out
            .iter_mut()
            .zip(d.graph.committed_frame().cells)
            .zip(&scene.source.cells)
        {
            if !c.semantic.contains(SemanticFlags::PROTECTED_CHROME) && c != base {
                write_effect_cell(dst, *c, base);
            }
        }
        return;
    }
    // Independently restored followers have a standalone canvas.
    let (rows, cols) = scene.shape;
    let cells = scene
        .engine
        .compose_cells(Some(0), rows, cols, &s.grid.cells, &[], None);
    for (((dst, c), base), ui) in out
        .iter_mut()
        .zip(cells)
        .zip(&s.grid.cells)
        .zip(&s.grid.chrome)
    {
        if ui.semantic.contains(SemanticFlags::PROTECTED_CHROME) || c == *base {
            continue;
        }
        write_effect_cell(dst, c, base);
    }
}

fn write_effect_cell(dst: &mut BackmuxCell, c: CellRecord, base: &CellRecord) {
    if c.glyph != base.glyph {
        dst.ch = match c.glyph {
            GlyphRef::Scalar(ch) => ch as u32,
            GlyphRef::Blank => 0,
            GlyphRef::Cluster(_) => return,
        };
        dst.marks = 0;
    }
    dst.width = c.width;
    dst.attrs = c.attrs.0;
    dst.fg = c.fg.rgb;
    dst.bg = c.bg.rgb;
    dst.flags &= !15;
    for (color, idx, def, indexed) in [(c.fg, &mut dst.fg_idx, 1, 4), (c.bg, &mut dst.bg_idx, 2, 8)]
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

#[cfg(test)]
#[path = "scene_tests.rs"]
mod tests;
#[cfg(test)]
#[path = "scene_timing_tests.rs"]
mod timing_tests;
