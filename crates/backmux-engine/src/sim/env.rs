//! Decoupled environmental state pub-sub bus.
//! The environmental state knows nothing about effects subscribed to it.

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EnvState {
    pub wind_x: f32,
    pub temperature_c: f32,
    pub precipitation_rate: f32,
    pub solar_elevation_deg: f32,
    pub ambient_light: f32,
}

impl Default for EnvState {
    fn default() -> Self {
        Self {
            wind_x: 12.0,
            temperature_c: -2.0,
            precipitation_rate: 0.6,
            solar_elevation_deg: 24.0,
            ambient_light: 0.75,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum EnvEvent {
    WindChanged(f32),
    PrecipitationChanged(f32),
    SolarChanged { elevation_deg: f32, light: f32 },
}

#[derive(Clone, Debug, Default)]
pub struct EnvBus {
    state: EnvState,
    pending: Vec<EnvEvent>,
}

impl EnvBus {
    pub fn new(initial: EnvState) -> Self {
        Self {
            state: initial,
            pending: Vec::new(),
        }
    }

    pub fn state(&self) -> EnvState {
        self.state
    }

    pub fn set_wind(&mut self, wind_x: f32) {
        if (self.state.wind_x - wind_x).abs() > f32::EPSILON {
            self.state.wind_x = wind_x;
            self.pending.push(EnvEvent::WindChanged(wind_x));
        }
    }

    pub fn set_precipitation(&mut self, rate: f32) {
        let rate = rate.max(0.0);
        if (self.state.precipitation_rate - rate).abs() > f32::EPSILON {
            self.state.precipitation_rate = rate;
            self.pending.push(EnvEvent::PrecipitationChanged(rate));
        }
    }

    pub fn set_solar(&mut self, elevation_deg: f32, ambient_light: f32) {
        let light = ambient_light.clamp(0.0, 1.0);
        self.state.solar_elevation_deg = elevation_deg;
        self.state.ambient_light = light;
        self.pending.push(EnvEvent::SolarChanged { elevation_deg, light });
    }

    pub fn drain_events(&mut self) -> Vec<EnvEvent> {
        std::mem::take(&mut self.pending)
    }
}
