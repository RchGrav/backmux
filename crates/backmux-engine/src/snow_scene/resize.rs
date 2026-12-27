//! Lossless resize helper for `SnowSceneEffect` preserving drifts, piles, ledges, and balls.
use super::bank_and_slump::PlowBank;
use super::terrain::LooseDrift;
use super::SnowSceneEffect;

impl SnowSceneEffect {
    /// Resize the snow scene while preserving accumulated drifts, piles, ledges, and balls.
    pub fn resize(&mut self, surf_w: usize, surf_h: usize) {
        let new_px_w = surf_w.max(8);
        let new_px_h = surf_h.max(8);
        let old_ref_w = self.ref_w.max(1.0);
        let old_ref_h = self.ref_h.max(1.0);
        let new_ref_w = (new_px_w as f64) * 4.0;
        let new_ref_h = (new_px_h as f64) * 4.0;
        let w_cols = new_ref_w.floor() as usize;

        let mut new_drift = LooseDrift::new((w_cols + 5) as f64, 0.0, 0.0);
        let old_dw = self.drift.width;
        if old_dw > 0 && new_drift.width > 0 {
            let denom = new_drift.width.saturating_sub(1).max(1) as f64;
            let resample = |src: &[f64], dst: &mut [f64]| {
                for (i, slot) in dst.iter_mut().enumerate() {
                    let s = i as f64 * (old_dw - 1) as f64 / denom;
                    let idx = s.floor() as usize;
                    let frac = s.fract();
                    let a = src[idx];
                    let b = src[(idx + 1).min(old_dw - 1)];
                    *slot = a + (b - a) * frac;
                }
            };
            resample(&self.drift.depth, &mut new_drift.depth);
            resample(&self.drift.mass, &mut new_drift.mass);
            resample(&self.drift.loose, &mut new_drift.loose);
        }
        new_drift.seconds = self.drift.seconds;
        self.drift = new_drift;

        let had_exposure = self.exposure > 0.0;
        self.piles.fit_box(w_cols);
        self.piles.fit_ground(w_cols, new_ref_h);
        if had_exposure {
            self.piles.on_box.grow(0.0);
            self.piles.ground.grow(0.0);
        }

        self.hand.bank = PlowBank::new(self.drift.width);
        let sx = new_ref_w / old_ref_w;
        for b in &mut self.hand.balls.all {
            b.x = (b.x * sx).clamp(4.0, (new_ref_w - 4.0).max(4.0));
        }
        for fl in &mut self.flakes {
            fl.x = (fl.x * sx).rem_euclid(new_ref_w);
            fl.y = (fl.y * (new_ref_h / old_ref_h)).clamp(-20.0, new_ref_h);
        }
        self.workspace = Default::default();
        self.wakes.clear();
        self.scene_px_h = new_px_h;
        self.ref_w = new_ref_w;
        self.ref_h = new_ref_h;
        self.ledges.resize(new_px_w, new_px_h);
        self.bank_top.clear();
        self.painted = (0, 0);
        self.stamped.clear();
        self.prev_pixels.clear();
        self.next_pixels.clear();
        if self.snowing {
            self.sync_flake_population();
        }
    }
}
