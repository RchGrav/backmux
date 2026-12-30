use crate::{
    snow_ref::{supports::WorkspaceFlow, wakes::WakeGrid},
    weather_sim::{normalize_weather_param_key, normalize_weather_plan, MATERIAL_RAIN},
    EnvironmentSim, SnowBallSystem,
};
use fluitty_core::{
    pointer_queue::PointerSweepQueue, EngineWorld as Core, SlotSummary, SourceGlyphSeed,
    SubpixelSample,
};
use fluitty_scene_api::*;
use std::collections::BTreeSet;
use std::ops::{Deref, DerefMut};

pub struct EngineWorld {
    pub(crate) core: Core,
    pub(crate) env: EnvironmentSim,
    pub(crate) snowballs: SnowBallSystem,
    pub(crate) pointer_clock_ms: u64,
    pub(crate) pointer_queue: PointerSweepQueue,
    pub(crate) wakes: WakeGrid,
    pub(crate) updraft: WorkspaceFlow,
    /// Instances that explicitly opted into single-stock environmental ownership
    /// (`environment_version == 1` or `environment_stock == true`), suppressed in `core`
    /// only when `self.env.enabled` is active so unrelated generic plans are never suppressed.
    env_owned_instances: BTreeSet<InstanceId>,
}
impl Deref for EngineWorld {
    type Target = Core;
    fn deref(&self) -> &Core {
        &self.core
    }
}
impl DerefMut for EngineWorld {
    fn deref_mut(&mut self) -> &mut Core {
        &mut self.core
    }
}
impl EngineWorld {
    pub fn new(config: WorldConfig) -> Self {
        let seed = config.world_seed;
        let core = Core::new(config);
        Self {
            env: EnvironmentSim::new(80, 24, core.ground_bounds(), seed),
            core,
            snowballs: SnowBallSystem::new(),
            pointer_clock_ms: 0,
            pointer_queue: PointerSweepQueue::new(),
            wakes: WakeGrid::new(),
            updraft: WorkspaceFlow::default(),
            env_owned_instances: BTreeSet::new(),
        }
    }
    pub fn set_viewport(&mut self, cols: u16, rows: u16) {
        self.core.set_viewport(cols, rows);
        let (cols, rows) = self.viewport();
        self.env.resize_or_rebound(cols, rows, self.ground_bounds());
    }
    pub fn sync_source_glyphs(&mut self, cols: u16, rows: u16, glyphs: &[SourceGlyphSeed]) {
        self.set_viewport(cols, rows);
        self.core.sync_source_glyphs(cols, rows, glyphs);
        let (cols, rows) = self.viewport();
        self.updraft
            .sync_geometry(cols.into(), rows.into(), self.core.occupancy());
        self.env.sync_occupancy(self.core.occupancy());
    }
    pub fn collect_subpixel_samples(&self, out: &mut Vec<SubpixelSample>) {
        self.core.sample_with_trail(Some(MATERIAL_RAIN), out);
        let cols = self.viewport().0;
        let bounds = self.ground_bounds();
        self.snowballs.collect_samples(
            cols,
            bounds.ground_rows(),
            i32::from(bounds.row_start) * 4,
            out,
        );
        self.env.collect_samples(out);
    }
    pub fn snowballs(&self) -> &SnowBallSystem {
        &self.snowballs
    }

    pub fn snowball_count(&self) -> usize {
        if self.env.enabled {
            self.env.snow.live_ball_count()
        } else {
            self.snowballs.snowball_count()
        }
    }

    pub fn snowman_count(&self) -> usize {
        if self.env.enabled {
            self.env.snow.snowman_count()
        } else {
            self.snowballs.snowman_count()
        }
    }

    fn max_thermal_ambient_c(&self) -> f64 {
        let mut max_c = f64::NEG_INFINITY;
        for inst in self.core.instances().values() {
            for (&nid, node) in &inst.compiled.nodes {
                if node.op == OpKind::ThermalTransfer {
                    if let Some(ParamValue::Float(f)) = node.params.get("ambient_c") {
                        if f.is_finite() {
                            max_c = max_c.max(*f);
                        }
                    } else if let Some(ParamValue::Int(i)) = node.params.get("ambient_c") {
                        max_c = max_c.max(*i as f64);
                    }
                    if let Some(insp) = self.core.inspect_plan(inst.id) {
                        if let Some(SlotSummary::ThermalFlux { ambient_c, .. }) =
                            insp.last_outputs.get(&OutputRef::new(nid, "melt"))
                        {
                            if ambient_c.is_finite() {
                                max_c = max_c.max(*ambient_c);
                            }
                        }
                    }
                }
            }
        }
        if max_c.is_finite() {
            max_c
        } else {
            -1.5
        }
    }

    pub fn next_deadline_ns(&self) -> Option<u64> {
        let clock = self.primary_clock();
        if clock.paused || clock.scale_num == 0 {
            return None;
        }
        let snowball_thaw = !self.env.enabled
            && self.snowballs.snowball_count() > 0
            && self.max_thermal_ambient_c() > 0.0;
        let empty = BTreeSet::new();
        let excluded = if self.env.enabled {
            &self.env_owned_instances
        } else {
            &empty
        };
        let active = !self.core.pool().active_page_indices().is_empty()
            || self.core.meshes().iter().any(|m| !m.dormant)
            || self.core.has_active_plans_excluding(excluded)
            || self.snowballs.has_active_work()
            || snowball_thaw
            || self.env.has_active_work()
            || !self.wakes.is_empty()
            || !self.pointer_queue.is_empty()
            || self.updraft.total_energy() > 0.002;
        if active {
            Some(clock.tick_ns)
        } else {
            None
        }
    }

    pub fn step_ns(&mut self, ns: u64) -> u64 {
        self.core.reset_visits();
        self.core.set_last_evaluated_ticks(Vec::new());
        if self.next_deadline_ns().is_none() {
            return 0;
        }
        let planned = self.core.primary_clock_mut().plan_steps_ns(ns);
        let mut evaluated = Vec::with_capacity(planned.min(1024) as usize);
        let mut executed = 0u64;
        for _ in 0..planned {
            if executed > 0 && self.next_deadline_ns().is_none() {
                break;
            }
            let step = self.core.primary_clock_mut().commit_next_tick();
            evaluated.push(step.tick);
            let dt = (step.dt_ns as f32) * 1e-9;
            self.pointer_clock_ms = step.end_ns / 1_000_000;
            let pointer_slice = self
                .pointer_queue
                .take_tick_slice(step.start_ns, step.end_ns);
            let cols = self.viewport().0;
            let rows = self.ground_bounds().ground_rows();
            self.wakes.decay(f64::from(dt));
            self.wakes
                .index(f64::from(cols) * 8.0, f64::from(rows) * 16.0);
            self.updraft.step_decay_and_curl();
            let empty = BTreeSet::new();
            let excluded = if self.env.enabled {
                &self.env_owned_instances
            } else {
                &empty
            };
            self.core
                .step_plans_at_tick_excluding(step.tick.0, dt, excluded);
            if !self.env.enabled && self.snowballs.snowball_count() > 0 {
                let ambient_c = self.max_thermal_ambient_c();
                if ambient_c > 0.0 {
                    self.snowballs
                        .thaw_step(ambient_c as f32, dt, self.core.ledger_mut());
                }
            }
            self.apply_flow_and_divider_forces(dt, rows);
            self.core.integrate(dt);
            let g = self.core.gravity();
            let (pool, ledger) = self.core.matter_mut();
            self.snowballs.step(dt, g, cols, rows, pool, ledger);
            self.env.step_16ms_with_sweep(f64::from(dt), &pointer_slice);
            executed = executed.saturating_add(1);
        }
        self.core.set_last_evaluated_ticks(evaluated);
        executed
    }
}
impl Scene for EngineWorld {
    fn install(&mut self, plan: EffectPlan, scope: SceneScope) -> Result<InstanceId, PlanError> {
        let normalized = normalize_weather_plan(plan);
        let id = self.core.install(normalized, scope)?;
        let inst = &self.core.instances()[&id];
        let explicit_env_world = inst.compiled.nodes.values().any(|n| {
            n.op == OpKind::EmitParticles
                && n.params.get("environment_version") == Some(&ParamValue::Int(1))
        });
        let explicit_env_stock = explicit_env_world
            || inst.compiled.nodes.values().any(|n| {
                n.op == OpKind::EmitParticles
                    && n.params.get("environment_stock") == Some(&ParamValue::Bool(true))
            });
        if explicit_env_world {
            self.env.enabled = true;
        }
        if explicit_env_stock {
            self.env_owned_instances.insert(id);
        }
        Ok(id)
    }
    fn transact(&mut self, at: SimTick, ops: &[Command]) -> Result<Receipt, EditError> {
        let normalized: Vec<Command> = ops
            .iter()
            .map(|op| match op {
                Command::SetParam {
                    instance,
                    node,
                    key,
                    value,
                } => Command::SetParam {
                    instance: *instance,
                    node: *node,
                    key: normalize_weather_param_key(key).to_string(),
                    value: value.clone(),
                },
                other => other.clone(),
            })
            .collect();
        let receipt = self.core.transact(at, &normalized)?;
        for op in ops {
            if let Command::Cancel(id) = op {
                self.env_owned_instances.remove(id);
            }
        }
        Ok(receipt)
    }
    fn query(&self, q: Query) -> QueryPage {
        self.core.query(q)
    }
    fn observe(&self, after: u64) -> Vec<SceneEvent> {
        self.core.observe(after)
    }
}
