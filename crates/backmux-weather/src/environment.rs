//! Persistent environmental simulation contracts, physical drivers, playable ground bounds,
//! timestamped pointer/impulse inputs, and `SurfacePatchLedger` material balances (`BM-123`/`BM-124`).
//!
//! Precipitation probability is intentionally excluded as an intensity driver; callers supply
//! continuous orthogonal physical rates and conditions.
use serde::{Deserialize, Serialize};

/// Weather severity bias coefficients from `Backmux-Snow-Physics-and-Interactions.md` §3.2.
/// Never derived from forecast probability of precipitation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SnowSeverity {
    #[default]
    Off,
    Light,
    Ordinary,
    Heavy,
    Blizzard,
}

impl SnowSeverity {
    /// Returns `(density A, speed V, size S, growth G, storm_bias B)`.
    pub const fn coeffs(self) -> (f64, f64, f64, f64, f64) {
        match self {
            Self::Off => (0.0, 0.90, 0.90, 0.0, 0.0),
            Self::Light => (0.50, 0.90, 0.90, 0.50, 0.0),
            Self::Ordinary => (1.00, 1.00, 1.00, 1.00, 0.0),
            Self::Heavy => (1.75, 1.05, 1.08, 1.75, 0.15),
            Self::Blizzard => (3.00, 1.10, 1.10, 2.00, 0.40),
        }
    }

    pub fn from_label(label: &str) -> Option<Self> {
        match label.trim().to_ascii_lowercase().as_str() {
            "off" | "none" => Some(Self::Off),
            "light" | "flurries" | "dusting" => Some(Self::Light),
            "ordinary" | "normal" | "moderate" => Some(Self::Ordinary),
            "heavy" => Some(Self::Heavy),
            "blizzard" => Some(Self::Blizzard),
            _ => None,
        }
    }
}

/// Synoptic or mesoscale frontal/circulation driver (Transitions 9, 10, 23, 24).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum FrontKind {
    #[default]
    None,
    Warm,
    Cold,
    Occluded,
    SeaBreeze,
    CycloneBand,
}

/// All ten internationally recognized WMO cloud genera (System 20).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CloudGenus {
    Cirrus,
    Cirrocumulus,
    Cirrostratus,
    Altocumulus,
    Altostratus,
    Nimbostratus,
    Stratocumulus,
    Stratus,
    #[default]
    Cumulus,
    Cumulonimbus,
}

fn default_precip_rate_scale() -> f32 {
    1.0
}

/// Orthogonal continuous environmental state drivers supplied by the host or scenario.
/// Updating this report modifies biases in place without resetting airborne particles or stock.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct EnvironmentReport {
    /// Solar arc across the sky (`0.0` sunrise, `0.5` noon, `1.0` sunset).
    pub solar_arc: f32,
    /// Daylight factor (`0.0` full night .. `1.0` full day).
    pub daylight: f32,
    /// Optional direct sunlight override (`0.0..=1.0`); when `None`, derived from daylight & cloud.
    pub sunlight_override: Option<f32>,
    pub latitude_rad: f32,
    pub sidereal_rad: f32,
    /// Synodic lunar phase in `[0, 1)`: `0.0` new moon, `0.5` full moon.
    pub lunar_phase: f32,
    /// Air temperature in degrees Celsius (`< 0` freezes water/refreezes patches; `> 0` thaws).
    pub ambient_c: f32,
    pub humidity: f32,
    /// Normalized signed eastward surface wind (`-1.5..=1.5`, independent of precipitation).
    pub wind_x: f32,
    /// Optional independent upper-level cloud deck wind (supports opposing winds aloft).
    pub upper_wind_x: Option<f32>,
    pub gustiness: f32,
    pub cloud_cover: f32,
    pub cloud_genus: CloudGenus,
    pub fog_density: f32,
    pub smoke_haze: f32,
    pub front_kind: FrontKind,
    pub front_progress: f32,
    pub pressure_tendency: f32,
    /// Local liquid precipitation flux (`0.0..=1.0`; `0.08` drizzle, `0.2` light, `0.55` mod, `0.8` heavy, `1.0` torrent).
    pub rain_flux: f32,
    /// Distant shower precipitation flux (`0.0..=1.0`, enables 42-degree rainbow with zero local rain).
    pub distant_rain_flux: f32,
    pub snow_severity: SnowSeverity,
    pub dusting: bool,
    /// Continuous mixed-phase fraction (`0.0` pure snow .. `1.0` pure rain during mixed precip).
    pub mixed_rain_snow: f32,
    /// Manual precipitation intensity multiplier (`0.0..=5.0`; `0.2` = 20%, `1.0` = 100%, `5.0` = 500%).
    #[serde(default = "default_precip_rate_scale")]
    pub precip_rate_scale: f32,
    /// Fraction of liquid rain supercooled into glaze ice on contact (`0.0..=1.0`).
    pub freezing_rain_mix: f32,
    /// Independent electrical storm intensity (`0.0..=1.0`; supports dry storms & thundersnow).
    pub thunder_intensity: f32,
    /// Monotonic counter triggering an explicit lightning strike on increment.
    pub lightning_strike_seq: u64,
    /// Surface water retention capacity in mm before overflow runoff.
    pub surface_retention_mm: f32,
    pub drain_open: bool,
    /// 0 across panes, 1 separate basins, 2 permeable glyphs.
    #[serde(default)]
    pub water_flow: u8,
    /// 0 auto-level, 1 infiltrating soil, 2 manual, 3 continuously open.
    #[serde(default)]
    pub drainage: u8,
    #[serde(default = "default_true")]
    pub inhabitants: bool,

    /// Shaded surface fraction (`0.0..=1.0`) that retains snow patches longer during thaw/refreeze.
    pub shaded_fraction: f32,
}

fn default_true() -> bool {
    true
}
impl Default for EnvironmentReport {
    fn default() -> Self {
        Self {
            solar_arc: 0.5,
            daylight: 1.0,
            sunlight_override: None,
            latitude_rad: 0.70,
            sidereal_rad: 0.0,
            lunar_phase: 0.5,
            ambient_c: -1.5,
            humidity: 0.55,
            wind_x: 0.0,
            upper_wind_x: None,
            gustiness: 0.0,
            cloud_cover: 0.0,
            cloud_genus: CloudGenus::Cumulus,
            fog_density: 0.0,
            smoke_haze: 0.0,
            front_kind: FrontKind::None,
            front_progress: 0.0,
            pressure_tendency: 0.0,
            rain_flux: 0.0,
            distant_rain_flux: 0.0,
            snow_severity: SnowSeverity::Off,
            dusting: false,
            mixed_rain_snow: 0.0,
            precip_rate_scale: 1.0,
            freezing_rain_mix: 0.0,
            thunder_intensity: 0.0,
            lightning_strike_seq: 0,
            surface_retention_mm: 5.0,
            drain_open: false,
            water_flow: 0,
            drainage: 0,
            inhabitants: true,
            shaded_fraction: 0.25,
        }
    }
}

impl EnvironmentReport {
    pub fn effective_sunlight(&self) -> f32 {
        if let Some(s) = self.sunlight_override {
            return s.clamp(0.0, 1.0);
        }
        (self.daylight.clamp(0.0, 1.0) * (1.0 - self.cloud_cover.clamp(0.0, 1.0) * 0.85))
            .clamp(0.0, 1.0)
    }
}

/// Public impulse API for host-driven updrafts, air disturbances, and explicit strikes.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum EnvImpulse {
    ScrollUpdraft {
        col_start: u16,
        col_end: u16,
        top_row: u16,
        bottom_row: u16,
        lines_up: u16,
    },
    RadialAir {
        col: f32,
        row: f32,
        vx: f32,
        vy: f32,
        radius_cols: f32,
    },
    LightningStrike {
        sheet_cloud_to_cloud: Option<bool>,
    },
}

/// Nonnegative integrated fluxes (mm water equivalent) applied once per interval (§D3).
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PatchFluxStep {
    pub snowfall_mm: f64,
    pub drift_in_mm: f64,
    pub lift_mm: f64,
    pub sublimation_mm: f64,
    pub snow_melt_mm: f64,
    pub ice_melt_mm: f64,
    pub rain_mm: f64,
    pub dew_mm: f64,
    pub inflow_mm: f64,
    pub freeze_mm: f64,
    pub evaporation_mm: f64,
    pub infiltration_mm: f64,
    pub retention_capacity_mm: f64,
}

/// Surface water/snow/ice material ledger (`S1`, `I1`, `W1` in mm water equivalent, §D3 & §E1).
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SurfacePatchLedger {
    pub swe_mm: f64,
    pub ice_mm: f64,
    pub liquid_mm: f64,
    pub cumulative_in_mm: f64,
    pub cumulative_lift_mm: f64,
    pub cumulative_sublimation_mm: f64,
    pub cumulative_evaporation_mm: f64,
    pub cumulative_infiltration_mm: f64,
    pub cumulative_runoff_mm: f64,
}

impl SurfacePatchLedger {
    pub fn with_initial(swe_mm: f64, ice_mm: f64, liquid_mm: f64) -> Self {
        let s = swe_mm.max(0.0);
        let i = ice_mm.max(0.0);
        let w = liquid_mm.max(0.0);
        Self {
            swe_mm: s,
            ice_mm: i,
            liquid_mm: w,
            cumulative_in_mm: s + i + w,
            ..Self::default()
        }
    }

    /// Apply integrated fluxes in §D3 order: lift -> sublimation -> melt -> freeze ->
    /// evaporation -> infiltration -> retention overflow runoff. Returns interval runoff mm.
    pub fn advance(&mut self, flux: PatchFluxStep) -> f64 {
        let snowfall = flux.snowfall_mm.max(0.0);
        let drift_in = flux.drift_in_mm.max(0.0);
        let rain = flux.rain_mm.max(0.0);
        let dew = flux.dew_mm.max(0.0);
        let inflow = flux.inflow_mm.max(0.0);
        self.cumulative_in_mm += snowfall + drift_in + rain + dew + inflow;

        let mut s = self.swe_mm + snowfall + drift_in;
        let lift = flux.lift_mm.max(0.0).min(s);
        s -= lift;
        let subl = flux.sublimation_mm.max(0.0).min(s);
        s -= subl;
        let s_melt = flux.snow_melt_mm.max(0.0).min(s);
        s -= s_melt;

        let mut ice = self.ice_mm;
        let i_melt = flux.ice_melt_mm.max(0.0).min(ice);
        ice -= i_melt;

        let mut w = self.liquid_mm + rain + dew + inflow + s_melt + i_melt;
        let freeze = flux.freeze_mm.max(0.0).min(w);
        w -= freeze;
        ice += freeze;

        let evap = flux.evaporation_mm.max(0.0).min(w);
        w -= evap;
        let infil = flux.infiltration_mm.max(0.0).min(w);
        w -= infil;

        let cap = flux.retention_capacity_mm.max(0.0);
        let runoff = (w - cap).max(0.0);
        w -= runoff;

        self.swe_mm = s;
        self.ice_mm = ice;
        self.liquid_mm = w;
        self.cumulative_lift_mm += lift;
        self.cumulative_sublimation_mm += subl;
        self.cumulative_evaporation_mm += evap;
        self.cumulative_infiltration_mm += infil;
        self.cumulative_runoff_mm += runoff;
        runoff
    }

    pub fn total_stored_mm(&self) -> f64 {
        self.swe_mm + self.ice_mm + self.liquid_mm
    }

    pub fn verify_mass_balance(&self) -> bool {
        let accounted = self.total_stored_mm()
            + self.cumulative_lift_mm
            + self.cumulative_sublimation_mm
            + self.cumulative_evaporation_mm
            + self.cumulative_infiltration_mm
            + self.cumulative_runoff_mm;
        (accounted - self.cumulative_in_mm).abs() < 1e-6
    }
}

/// Live queryable stock telemetry across all persistent environmental reservoirs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct EnvironmentStockSnapshot {
    pub airborne_flakes: usize,
    pub airborne_raindrops: usize,
    pub airborne_powder_and_spray: usize,
    pub drift_mass: f64,
    pub staged_pile_mass: f64,
    pub ledge_cap_mass: f64,
    pub glaze_ice_mass: f64,
    pub surface_water_volume: f64,
    pub retained_bead_volume: f64,
    pub damp_ground_volume: f64,
    pub infiltrated_or_drained_volume: f64,
    pub snowball_count: usize,
    pub snowman_count: usize,
    pub active_slump_count: usize,
    pub snowball_mass: f64,
    pub active_lightning_segments: usize,
    pub cloud_to_cloud_sheet: bool,
    pub wake_count: usize,
    pub updraft_energy: f64,
    pub patch_ledger: SurfacePatchLedger,
}

/// Serializable environmental history checkpoint for `checkpoint` / `restore` (§E1).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EnvironmentCheckpoint {
    pub report: EnvironmentReport,
    pub patch_ledger: SurfacePatchLedger,
    pub sim_time_s: f64,
    pub snow_exposure_s: f64,
    pub drift_fill: f64,
    pub glaze_avg: f32,
    pub water_total: f64,
    /// Versioned package-owned local stocks. Older snapshots only have aggregate totals.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_stock: Option<String>,
}
