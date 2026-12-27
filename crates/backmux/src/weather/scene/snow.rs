//! Both weather and manual snow use the same console-scale simulation.
use super::{Scene, DOT, SNOW};
use backmux_engine::pixel_art::PixelSurface;
use backmux_engine::snow_scene::{SgrMouseEvent, SgrMousePhase, SnowSceneEffect, SnowSeverity};

pub(super) struct Snow {
    scene: SnowSceneEffect,
    surface: PixelSurface,
    mask: Vec<u8>,
    lines: Vec<u16>,
}

impl Scene {
    pub(super) fn step_snow(&mut self, mask: &[u8], water: &[f32], draw: bool) {
        let (w, h) = (self.w, self.h);
        if w == 0 || h == 0 {
            return;
        }
        let severity = match self.sky.snow_strength {
            1 | 4 => SnowSeverity::Light,
            2 => SnowSeverity::Heavy,
            3 => SnowSeverity::Blizzard,
            _ => SnowSeverity::Ordinary,
        };
        let snow = self.snow.get_or_insert_with(|| Snow {
            scene: SnowSceneEffect::with_severity(w, h, self.seed.into(), SnowSeverity::Off),
            surface: PixelSurface::new(w, h),
            mask: vec![0; w * h / 8],
            lines: vec![0; w / 2],
        });
        if (snow.surface.width(), snow.surface.height()) != (w, h) {
            snow.scene.resize(w, h);
            snow.surface = PixelSurface::new(w, h);
            snow.mask.resize(w * h / 8, 0);
            snow.lines = vec![0; w / 2];
        }
        if mask.is_empty() {
            snow.mask.fill(0);
        } else {
            snow.mask.copy_from_slice(mask);
        }
        let falling = self.kind == SNOW || self.sky.snow != 0;
        snow.scene.workspace_weather(
            falling.then_some(severity),
            self.sky.snow_strength == 4,
            self.sky.wind.into(),
            self.sky.thaw_f,
        );
        snow.scene
            .step_workspace(&snow.mask, &snow.lines, w / 2, h / 4);
        snow.lines.fill(0);
        if !draw {
            return;
        }
        snow.scene.paint_workspace(&mut snow.surface);
        for (i, cell) in self.cells.iter_mut().enumerate() {
            if snow.mask[i] != 0 {
                continue;
            }
            let (x, y) = (i % (w / 2) * 2, i / (w / 2) * 4);
            let mut dots = 0;
            let mut tone = 0;
            for (k, bit) in DOT.iter().enumerate() {
                let (rgb, alpha) = snow.surface.get(x + k % 2, y + k / 2);
                if alpha == 0 || (!water.is_empty() && water[i * 2 + k % 2] > 3.5 - (k / 2) as f32)
                {
                    continue;
                }
                dots |= bit;
                tone = tone.max(rgb.g);
            }
            if self.kind == SNOW {
                cell.dots = dots;
                cell.tone = tone;
            } else {
                cell.flakes = dots;
                cell.snow_tone = tone;
            }
        }
    }
}

#[no_mangle]
extern "C" fn bm_scene_pointer(s: &mut Scene, b: i32, x: i32, y: i32, release: bool, now: u64) {
    let Some(snow) = &mut s.snow else { return };
    if b & 64 != 0 || s.w == 0 || s.h == 0 {
        return;
    }
    let button = (b & 3) as u8;
    let phase = if release {
        SgrMousePhase::Up
    } else if b & 32 == 0 {
        SgrMousePhase::Down
    } else if button == 3 {
        SgrMousePhase::Move
    } else {
        SgrMousePhase::Drag
    };
    let ev = SgrMouseEvent {
        button,
        phase,
        mods: (b & 28) as u8,
        col_0: (x.max(0) as usize).min(s.w / 2 - 1),
        row_0: (y.max(0) as usize).min(s.h / 4 - 1),
    };
    snow.scene
        .handle_sgr_mouse(ev, s.w, s.h, now, s.w / 2, s.h / 4);
}

#[no_mangle]
extern "C" fn bm_scene_scroll(
    s: &mut Scene,
    left: i32,
    top: i32,
    width: i32,
    height: i32,
    lines: u32,
) {
    let Some(snow) = &mut s.snow else { return };
    let cols = snow.lines.len();
    if cols == 0 || lines == 0 {
        return;
    }
    let start = left.max(0) as usize;
    let end = (left.saturating_add(width).max(0) as usize).min(cols);
    let bottom = (top.saturating_add(height).max(0) as usize).min(snow.mask.len() / cols);
    for x in start..end {
        if (top.max(0) as usize..bottom)
            .rev()
            .any(|y| snow.mask[y * cols + x] == 1)
        {
            snow.lines[x] = snow.lines[x].saturating_add(lines.min(64) as u16);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{bm_scene_create, bm_scene_set_sky, SUN};
    use super::*;

    #[test]
    fn weather_and_manual_share_projection_and_weather_scales_growth() {
        let mut populations = Vec::new();
        let mut depths = Vec::new();
        for strength in [1, 0, 2, 3] {
            let mut auto = unsafe { Box::from_raw(bm_scene_create(SUN, 42)) };
            let mut manual = unsafe { Box::from_raw(bm_scene_create(SNOW, 42)) };
            let mut mask = vec![0; 80 * 24];
            mask[9 * 80..9 * 80 + 16].fill(1);
            for s in [&mut auto, &mut manual] {
                s.size(160, 96);
                s.sky.snow = 1;
                s.sky.snow_strength = strength;
                s.sky.wind = -0.6;
                s.advance(&mask, 16);
                bm_scene_scroll(s, 0, 0, 80, 24, 60);
                let snow = s.snow.as_ref().unwrap();
                assert!(snow.scene.signed_wind < 0.);
                assert_eq!(snow.lines[15], 60);
                assert_eq!(snow.lines[16], 0);
            }
            assert!(auto.cells.iter().any(|c| c.flakes != 0));
            for (a, b) in auto.cells.iter().zip(&manual.cells) {
                assert_eq!(a.flakes, b.dots);
                assert_eq!(a.snow_tone, b.tone);
            }
            let snow = &auto.snow.as_ref().unwrap().scene;
            populations.push(snow.airborne_flakes());
            depths.push(snow.snow_depth_sum());
            let mut sky = auto.sky;
            sky.snow = 0;
            bm_scene_set_sky(&mut auto, sky);
            auto.advance(&mask, 1);
            assert!(!auto.snow.as_ref().unwrap().scene.is_snowing());
            assert!(auto.snow.as_ref().unwrap().scene.snow_depth_sum() > 0.);
        }
        assert!(populations.windows(2).all(|p| p[1] > p[0]));
        assert!(depths.windows(2).all(|p| p[1] > p[0]));
    }
}
