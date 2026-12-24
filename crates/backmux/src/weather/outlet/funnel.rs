//! The drawn funnel of a whirlpool.
use super::super::waterfall::WFX_STREAM;
use super::super::Pool;

impl Pool {
    /// Project the near side of a spiral onto the terminal. Each tracer
    /// descends as the vortex turns. Its radius follows the measured air core.
    pub(in super::super) fn draw_vortex(&mut self, solid: &[u8]) {
        let v = self.vortex;
        if !self.draining || v.circulation < 0.15 || v.axis >= self.w {
            return;
        }
        let turn = (v.circulation * 0.115).min(0.38);
        self.vortex.phase = (v.phase + turn) % std::f32::consts::TAU;
        let base = self.h * 4;
        let depth = (v.head as usize).min(base);
        for j in 0..depth / 3 {
            let offset = (3. * j as f32 + v.phase * 3. / std::f32::consts::TAU) as usize;
            let y = base - depth + offset;
            let angle = offset as f32 * 0.44 - v.phase + (j % 2) as f32 * std::f32::consts::PI;
            let dir = if angle.cos() > 0. { 1 } else { -1 };
            let mut r = 0;
            while r < v.reach {
                let x = (v.axis as isize + dir * r as isize) as usize;
                if x >= self.w || self.depth[y / 4 * self.w + x] > 0.5 {
                    break;
                }
                r += 1;
            }
            if r >= v.reach {
                continue;
            }
            let dx = angle.cos() * (r as f32 + 3.);
            let x = (v.axis as f32 + dx) as usize;
            if x < self.w && solid[(y / 4 * self.w + x) / 2] == 0 {
                let tone = (140. + 105. * angle.sin()) as u8;
                self.plot_wfx(x as i32, y as i32, WFX_STREAM, tone);
            }
        }
    }
}
