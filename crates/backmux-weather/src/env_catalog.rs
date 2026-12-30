//! Canonical 48-system and 24-transition environmental descriptor catalogs from
//! `Environmental-State-and-Backmux-Snow.md` §§C1–C6 and §E (`weathersim.md` §7).
//!
//! Descriptors identify semantics and dependency structure independently of active data.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct SystemDescriptor {
    pub id: u8,
    pub category: &'static str,
    pub name: &'static str,
    pub inputs: &'static [u8],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TransitionDescriptor {
    pub id: u8,
    pub name: &'static str,
    #[serde(skip)]
    pub systems: &'static [u8],
}

const CAT_TIME: &str = "time_astronomy_geography";
const CAT_LIGHT: &str = "light_color_optics";
const CAT_ATMOS: &str = "atmosphere_wind_clouds";
const CAT_PRECIP: &str = "precipitation_storms";
const CAT_GROUND: &str = "ground_water_accumulation";
const CAT_RESP: &str = "environmental_responses";

static SYSTEMS: [SystemDescriptor; 48] = [
    SystemDescriptor {
        id: 1,
        category: CAT_TIME,
        name: "Geographic position",
        inputs: &[],
    },
    SystemDescriptor {
        id: 2,
        category: CAT_TIME,
        name: "Solar position",
        inputs: &[1],
    },
    SystemDescriptor {
        id: 3,
        category: CAT_TIME,
        name: "Time of day",
        inputs: &[2],
    },
    SystemDescriptor {
        id: 4,
        category: CAT_TIME,
        name: "Moon",
        inputs: &[1, 2],
    },
    SystemDescriptor {
        id: 5,
        category: CAT_TIME,
        name: "Night sky",
        inputs: &[1, 2, 4, 14],
    },
    SystemDescriptor {
        id: 6,
        category: CAT_TIME,
        name: "Seasons",
        inputs: &[1, 2, 48],
    },
    SystemDescriptor {
        id: 7,
        category: CAT_TIME,
        name: "Daily thermal cycle",
        inputs: &[10, 17, 33],
    },
    SystemDescriptor {
        id: 8,
        category: CAT_TIME,
        name: "Microclimates",
        inputs: &[1, 7, 18],
    },
    SystemDescriptor {
        id: 9,
        category: CAT_LIGHT,
        name: "Sky radiance",
        inputs: &[2, 4, 14, 19],
    },
    SystemDescriptor {
        id: 10,
        category: CAT_LIGHT,
        name: "Illumination",
        inputs: &[2, 4, 11, 16, 29],
    },
    SystemDescriptor {
        id: 11,
        category: CAT_LIGHT,
        name: "Cloud illumination",
        inputs: &[2, 19, 21, 29],
    },
    SystemDescriptor {
        id: 12,
        category: CAT_LIGHT,
        name: "Shadows",
        inputs: &[1, 10, 19],
    },
    SystemDescriptor {
        id: 13,
        category: CAT_LIGHT,
        name: "Reflections",
        inputs: &[10, 18, 33, 38, 39],
    },
    SystemDescriptor {
        id: 14,
        category: CAT_LIGHT,
        name: "Visibility",
        inputs: &[17, 22, 23, 25],
    },
    SystemDescriptor {
        id: 15,
        category: CAT_LIGHT,
        name: "Atmospheric optics",
        inputs: &[2, 4, 14, 19, 25],
    },
    SystemDescriptor {
        id: 16,
        category: CAT_LIGHT,
        name: "Artificial light",
        inputs: &[3, 14, 48],
    },
    SystemDescriptor {
        id: 17,
        category: CAT_ATMOS,
        name: "Atmosphere",
        inputs: &[],
    },
    SystemDescriptor {
        id: 18,
        category: CAT_ATMOS,
        name: "Wind",
        inputs: &[8, 24],
    },
    SystemDescriptor {
        id: 19,
        category: CAT_ATMOS,
        name: "Cloud coverage",
        inputs: &[21],
    },
    SystemDescriptor {
        id: 20,
        category: CAT_ATMOS,
        name: "Cloud morphology",
        inputs: &[19, 21],
    },
    SystemDescriptor {
        id: 21,
        category: CAT_ATMOS,
        name: "Cloud dynamics",
        inputs: &[17, 18, 19],
    },
    SystemDescriptor {
        id: 22,
        category: CAT_ATMOS,
        name: "Fog and mist",
        inputs: &[7, 17, 18, 38],
    },
    SystemDescriptor {
        id: 23,
        category: CAT_ATMOS,
        name: "Airborne material",
        inputs: &[18, 33, 35, 41],
    },
    SystemDescriptor {
        id: 24,
        category: CAT_ATMOS,
        name: "Air masses and fronts",
        inputs: &[17, 18, 21],
    },
    SystemDescriptor {
        id: 25,
        category: CAT_PRECIP,
        name: "Precipitation",
        inputs: &[21, 27],
    },
    SystemDescriptor {
        id: 26,
        category: CAT_PRECIP,
        name: "Particle properties",
        inputs: &[18, 25, 27],
    },
    SystemDescriptor {
        id: 27,
        category: CAT_PRECIP,
        name: "Phase changes",
        inputs: &[17, 25, 26],
    },
    SystemDescriptor {
        id: 28,
        category: CAT_PRECIP,
        name: "Thunderstorms",
        inputs: &[17, 21, 24],
    },
    SystemDescriptor {
        id: 29,
        category: CAT_PRECIP,
        name: "Lightning",
        inputs: &[28],
    },
    SystemDescriptor {
        id: 30,
        category: CAT_PRECIP,
        name: "Localized wind events",
        inputs: &[18, 24, 28],
    },
    SystemDescriptor {
        id: 31,
        category: CAT_PRECIP,
        name: "Winter storms",
        inputs: &[18, 25, 35],
    },
    SystemDescriptor {
        id: 32,
        category: CAT_PRECIP,
        name: "Large storms",
        inputs: &[24, 28, 30, 39],
    },
    SystemDescriptor {
        id: 33,
        category: CAT_GROUND,
        name: "Surface condition",
        inputs: &[1, 7, 34, 35, 36],
    },
    SystemDescriptor {
        id: 34,
        category: CAT_GROUND,
        name: "Water storage and drainage",
        inputs: &[25, 27, 33, 37],
    },
    SystemDescriptor {
        id: 35,
        category: CAT_GROUND,
        name: "Snowpack",
        inputs: &[25, 31, 33, 37],
    },
    SystemDescriptor {
        id: 36,
        category: CAT_GROUND,
        name: "Ice and condensation",
        inputs: &[17, 33, 34, 37],
    },
    SystemDescriptor {
        id: 37,
        category: CAT_GROUND,
        name: "Surface energy",
        inputs: &[7, 10, 17, 33],
    },
    SystemDescriptor {
        id: 38,
        category: CAT_GROUND,
        name: "Inland water",
        inputs: &[18, 34, 37],
    },
    SystemDescriptor {
        id: 39,
        category: CAT_GROUND,
        name: "Ocean and coastal water",
        inputs: &[18, 32, 40],
    },
    SystemDescriptor {
        id: 40,
        category: CAT_GROUND,
        name: "Tides and shoreline",
        inputs: &[39],
    },
    SystemDescriptor {
        id: 41,
        category: CAT_RESP,
        name: "Vegetation mechanics",
        inputs: &[18, 34, 35, 36],
    },
    SystemDescriptor {
        id: 42,
        category: CAT_RESP,
        name: "Seasonal vegetation",
        inputs: &[6, 7, 33, 48],
    },
    SystemDescriptor {
        id: 43,
        category: CAT_RESP,
        name: "Loose objects",
        inputs: &[18, 33, 38],
    },
    SystemDescriptor {
        id: 44,
        category: CAT_RESP,
        name: "Smoke and vapor",
        inputs: &[7, 17, 18, 23],
    },
    SystemDescriptor {
        id: 45,
        category: CAT_RESP,
        name: "Animals and insects",
        inputs: &[3, 6, 17, 18, 25],
    },
    SystemDescriptor {
        id: 46,
        category: CAT_RESP,
        name: "Human activity",
        inputs: &[3, 17, 18, 25, 33],
    },
    SystemDescriptor {
        id: 47,
        category: CAT_RESP,
        name: "Built environment",
        inputs: &[10, 18, 25, 34, 36],
    },
    SystemDescriptor {
        id: 48,
        category: CAT_RESP,
        name: "Environmental history",
        inputs: &[],
    },
];

static TRANSITIONS: [TransitionDescriptor; 24] = [
    TransitionDescriptor {
        id: 1,
        name: "Night to morning",
        systems: &[2, 3, 5, 10, 12, 36],
    },
    TransitionDescriptor {
        id: 2,
        name: "Morning to afternoon",
        systems: &[2, 7, 17, 21, 22],
    },
    TransitionDescriptor {
        id: 3,
        name: "Afternoon to evening",
        systems: &[2, 10, 11, 12],
    },
    TransitionDescriptor {
        id: 4,
        name: "Evening to night",
        systems: &[3, 5, 7, 16],
    },
    TransitionDescriptor {
        id: 5,
        name: "Clear to cloudy",
        systems: &[19, 21, 10, 12],
    },
    TransitionDescriptor {
        id: 6,
        name: "Cloudy to clear",
        systems: &[19, 21, 10, 12],
    },
    TransitionDescriptor {
        id: 7,
        name: "Clear to fog",
        systems: &[7, 17, 22, 14, 36],
    },
    TransitionDescriptor {
        id: 8,
        name: "Fog to clear",
        systems: &[7, 17, 22, 14, 37],
    },
    TransitionDescriptor {
        id: 9,
        name: "Warm front",
        systems: &[24, 19, 21, 25],
    },
    TransitionDescriptor {
        id: 10,
        name: "Cold front",
        systems: &[24, 18, 28, 17],
    },
    TransitionDescriptor {
        id: 11,
        name: "Approaching rain",
        systems: &[21, 25, 14, 33],
    },
    TransitionDescriptor {
        id: 12,
        name: "Increasing rain",
        systems: &[25, 26, 34, 14],
    },
    TransitionDescriptor {
        id: 13,
        name: "Rain ending",
        systems: &[25, 34, 41, 47],
    },
    TransitionDescriptor {
        id: 14,
        name: "Sun after rain",
        systems: &[10, 13, 15, 34, 37],
    },
    TransitionDescriptor {
        id: 15,
        name: "Approaching thunderstorm",
        systems: &[28, 29, 30, 25],
    },
    TransitionDescriptor {
        id: 16,
        name: "Departing thunderstorm",
        systems: &[28, 29, 21, 34],
    },
    TransitionDescriptor {
        id: 17,
        name: "Dry thunderstorm",
        systems: &[27, 28, 29, 30, 23],
    },
    TransitionDescriptor {
        id: 18,
        name: "Rain to snow",
        systems: &[17, 25, 27, 35],
    },
    TransitionDescriptor {
        id: 19,
        name: "Snow to rain",
        systems: &[17, 25, 27, 34, 35],
    },
    TransitionDescriptor {
        id: 20,
        name: "Freezing rain",
        systems: &[27, 33, 36, 41],
    },
    TransitionDescriptor {
        id: 21,
        name: "Ground blizzard",
        systems: &[18, 23, 31, 35],
    },
    TransitionDescriptor {
        id: 22,
        name: "Thaw and refreeze",
        systems: &[10, 34, 35, 36, 37],
    },
    TransitionDescriptor {
        id: 23,
        name: "Coastal sea breeze",
        systems: &[7, 8, 18, 39],
    },
    TransitionDescriptor {
        id: 24,
        name: "Tropical cyclone passage",
        systems: &[32, 18, 25, 39, 40],
    },
];

pub fn environmental_system_catalog() -> &'static [SystemDescriptor; 48] {
    &SYSTEMS
}

pub fn environmental_transition_catalog() -> &'static [TransitionDescriptor; 24] {
    &TRANSITIONS
}
