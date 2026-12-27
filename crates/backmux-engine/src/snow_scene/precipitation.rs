//! Console precipitation in simulation units. Reported wind is independent
//! of the chosen snowfall rate.
use super::{SnowSceneEffect, SnowSeverity};

impl SnowSceneEffect {
    pub fn workspace_weather(
        &mut self,
        snow: Option<SnowSeverity>,
        dusting: bool,
        wind: f64,
        thaw_f: u8,
    ) {
        self.workspace.snowfall = snow.map(|s| match s {
            SnowSeverity::Off => 0.,
            SnowSeverity::Light if dusting => 0.10,
            SnowSeverity::Light => 0.45,
            SnowSeverity::Ordinary => 1.,
            SnowSeverity::Heavy => 3.,
            SnowSeverity::Blizzard => 9.,
        });
        self.apply_report(snow, wind);
        if thaw_f == 0 {
            return;
        }

        // One Braille dot in about ten seconds at 42 F. Never introduce
        // negative depths or leave the buried stage ready to spring back.
        let loss = f64::from(thaw_f.min(50)) * 0.04 * 0.016;
        for pile in [&mut self.piles.ground, &mut self.piles.on_box] {
            for i in 0..pile.width {
                pile.take(i, loss);
            }
            pile.recompute_max();
        }
        for i in 0..self.drift.width {
            self.drift.cut(i, self.drift.depth[i] - loss, 0.);
        }
        self.ledges.thaw((loss / 4.) as f32);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn intensity_changes_density_and_accumulation_on_the_same_surface() {
        use SnowSeverity::*;
        let mut counts = vec![];
        let mut masses = vec![];
        for (sev, dust) in [
            (Light, true),
            (Light, false),
            (Ordinary, false),
            (Heavy, false),
            (Blizzard, false),
        ] {
            let mut s = SnowSceneEffect::with_severity(160, 96, 17, Off);
            s.workspace_weather(Some(sev), dust, 0., 0);
            for _ in 0..625 {
                s.step_workspace(&[0; 1920], &[0; 80], 80, 24);
            }
            counts.push(s.airborne_flakes());
            masses.push(s.snow_depth_sum());
        }
        eprintln!("80x24 after 10 s {counts:?} {masses:?}");
        assert!(counts.windows(2).all(|v| v[0] < v[1]));
        assert!(masses.windows(2).all(|v| v[0] < v[1]));
        assert!(counts[4] > 8 * counts[2]);
        assert!(masses[4] > 10. * masses[0]);
    }

    #[test]
    fn warm_air_reduces_ground_and_caps_faster_than_cold_air() {
        let mut depths = vec![];
        for thaw in [0, 2, 20] {
            let mut s = SnowSceneEffect::new(160, 96, 12);
            s.prewarm_seconds(60.);
            s.clear_airborne_for_test();
            let mut mask = [0; 1920];
            mask[10 * 80 + 12] = 1;
            s.step_workspace(&mask, &[0; 80], 80, 24);
            assert!(s.ledges.try_land(24, 39., 40.));
            let mut surface = crate::pixel_art::PixelSurface::new(160, 96);
            s.paint_workspace(&mut surface);
            assert!(surface.get(24, 39).1 > 0);
            let before = s.snow_depth_sum();
            for _ in 0..250 {
                s.workspace_weather(None, false, 0., thaw);
                s.step_workspace(&mask, &[0; 80], 80, 24);
            }
            if thaw == 0 {
                assert_eq!(s.snow_depth_sum(), before);
                assert!(s.ledge_snow_pixels() > 0);
            }
            if thaw == 20 {
                assert_eq!(s.ledge_snow_pixels(), 0);
            }
            depths.push(s.snow_depth_sum());
        }
        assert!(depths.windows(2).all(|v| v[0] > v[1]));
    }
}
