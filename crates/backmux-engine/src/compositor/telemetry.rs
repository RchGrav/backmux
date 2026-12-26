//! Layer 3/4 performance observability telemetry covering simulation,
//! rasterization, composition, and ANSI emission.

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EffectTelemetry {
    pub cpu_time_ns: u64,
    pub sim_time_ns: u64,
    pub raster_time_ns: u64,
    pub compose_time_ns: u64,
    pub emit_time_ns: u64,
    pub active_objects: usize,
    pub dormant_objects: usize,
    pub pixels_changed: usize,
    pub cells_evaluated: usize,
    pub cells_emitted: usize,
    pub cache_hits: u64,
    pub cache_misses: u64,
    pub memory_bytes: usize,
    pub missed_deadlines: u64,
}

impl EffectTelemetry {
    pub fn reset_frame(&mut self) {
        self.cpu_time_ns = 0;
        self.sim_time_ns = 0;
        self.raster_time_ns = 0;
        self.compose_time_ns = 0;
        self.emit_time_ns = 0;
        self.pixels_changed = 0;
        self.cells_evaluated = 0;
        self.cells_emitted = 0;
    }

    pub fn format_hud(&self) -> String {
        format!(
            "cpu:{}us(s{} r{} c{} e{}) obj:{}/{} px:{} eval:{} emit:{} mem:{}K",
            self.cpu_time_ns / 1000,
            self.sim_time_ns / 1000,
            self.raster_time_ns / 1000,
            self.compose_time_ns / 1000,
            self.emit_time_ns / 1000,
            self.active_objects,
            self.dormant_objects,
            self.pixels_changed,
            self.cells_evaluated,
            self.cells_emitted,
            self.memory_bytes / 1024
        )
    }
}
