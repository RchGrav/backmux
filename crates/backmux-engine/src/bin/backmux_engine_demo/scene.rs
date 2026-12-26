//! Scene layer registry, mode flags, and fixed-step effect runner for the demo.
use backmux_engine::compositor::{EffectDeclaration, VisualOverlay};
use backmux_engine::effects::{
    DisintegrateEffect, DolphinEffect, Effect, GalaxyEffect, GravityEffect, SnowballEffect,
    WaveEffect, WaveMode,
};
use backmux_engine::pixel_art::LayerStack;
use backmux_engine::sim::{EffectAuthoringContext, SimWorld};
use backmux_engine::snow_scene::SnowSceneEffect;
use backmux_engine::vt::VtGrid;

pub type ModeFlags = (bool, bool, bool, bool, bool, bool);

pub fn mode_label(mode: u8) -> &'static str {
    match mode {
        1 => "snow",
        2 => "dolphin",
        3 => "snowball",
        4 => "disint",
        5 => "gravity",
        6 => "galaxy",
        7 => "wave",
        _ => "all",
    }
}

pub fn mode_flags(mode: u8, wave_mode: Option<WaveMode>) -> (Option<WaveMode>, ModeFlags) {
    let active_wave = if mode == 7 { Some(WaveMode::White) } else { wave_mode };
    let flags = (
        mode == 0 || mode == 1,
        mode == 0 || mode == 2,
        mode == 0 || mode == 3,
        mode == 4,
        mode == 5,
        mode == 6,
    );
    (active_wave, flags)
}

pub struct Layers {
    pub wave: usize,
    pub snow: usize,
    pub dolphin: usize,
    pub ball: usize,
    pub disint: usize,
    pub gravity: usize,
    pub galaxy: usize,
}

pub fn build_stack(surf_w: usize, full_h: usize) -> (LayerStack, Layers) {
    let mut stack = LayerStack::new(surf_w, full_h);
    let ids = Layers {
        wave: stack.add_layer("wave"),
        snow: stack.add_layer("snow-scene"),
        dolphin: stack.add_layer("dolphin"),
        ball: stack.add_layer("snowball"),
        disint: stack.add_layer("disintegrate"),
        gravity: stack.add_layer("gravity"),
        galaxy: stack.add_layer("galaxy"),
    };
    (stack, ids)
}

pub struct Effects {
    pub wave: WaveEffect,
    pub snow: SnowSceneEffect,
    pub dolphin: DolphinEffect,
    pub ball: SnowballEffect,
    pub disint: DisintegrateEffect,
    pub gravity: GravityEffect,
    pub galaxy: GalaxyEffect,
}

impl Effects {
    pub fn step_ticks(
        &mut self,
        tick_count: usize,
        next_tick_ms: &mut impl FnMut() -> u64,
        world: &mut SimWorld,
        active_wave: Option<WaveMode>,
        flags: ModeFlags,
    ) -> (usize, usize) {
        let (s_snow, s_dolph, s_ball, s_dis, s_grav, s_gal) = flags;
        let (mut active, mut dormant) = (0usize, 0usize);
        for _ in 0..tick_count {
            active = 0;
            dormant = 0;
            let mut ctx = EffectAuthoringContext {
                now_ms: next_tick_ms(),
                dt_s: 0.016,
                world,
                pointer_px: None,
                last_key: None,
                reported_damage: Vec::new(),
            };
            if let Some(wm) = active_wave {
                self.wave.set_mode(wm);
                self.wave.tick(&mut ctx);
                active += self.wave.active_objects();
            }
            if s_snow {
                self.snow.tick(&mut ctx);
                active += self.snow.active_objects();
                dormant += self.snow.dormant_objects();
            }
            if s_dolph {
                self.dolphin.tick(&mut ctx);
                active += self.dolphin.active_objects();
            }
            if s_ball {
                self.ball.tick(&mut ctx);
                active += self.ball.active_objects();
            }
            if s_dis {
                self.disint.tick(&mut ctx);
                active += self.disint.active_objects();
            }
            if s_grav {
                self.gravity.tick(&mut ctx);
                active += self.gravity.active_objects();
            }
            if s_gal {
                self.galaxy.tick(&mut ctx);
                active += self.galaxy.active_objects();
            }
        }
        (active, dormant)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn rasterize_active(
        &mut self,
        stack: &mut LayerStack,
        ids: &Layers,
        ov: &mut VisualOverlay,
        vt: &VtGrid,
        active_wave: Option<WaveMode>,
        flags: ModeFlags,
        active_decls: &mut Vec<EffectDeclaration>,
    ) {
        let (s_snow, s_dolph, s_ball, s_dis, s_grav, s_gal) = flags;
        stack.set_layer_enabled(ids.wave, active_wave.is_some());
        stack.set_layer_enabled(ids.snow, s_snow);
        stack.set_layer_enabled(ids.dolphin, s_dolph);
        stack.set_layer_enabled(ids.ball, s_ball);
        stack.set_layer_enabled(ids.disint, s_dis);
        stack.set_layer_enabled(ids.gravity, s_grav);
        stack.set_layer_enabled(ids.galaxy, s_gal);
        ov.clear();
        active_decls.clear();
        if active_wave.is_some() {
            self.wave.rasterize(stack.layer_mut(ids.wave), ov, vt);
            active_decls.push(self.wave.declaration());
        }
        if s_snow {
            self.snow.rasterize(stack.layer_mut(ids.snow), ov, vt);
            active_decls.push(self.snow.declaration());
        }
        if s_dolph {
            self.dolphin.rasterize(stack.layer_mut(ids.dolphin), ov, vt);
            active_decls.push(self.dolphin.declaration());
        }
        if s_ball {
            self.ball.rasterize(stack.layer_mut(ids.ball), ov, vt);
            active_decls.push(self.ball.declaration());
        }
        if s_dis {
            self.disint.rasterize(stack.layer_mut(ids.disint), ov, vt);
            active_decls.push(self.disint.declaration());
        }
        if s_grav {
            self.gravity.rasterize(stack.layer_mut(ids.gravity), ov, vt);
            active_decls.push(self.gravity.declaration());
        }
        if s_gal {
            self.galaxy.rasterize(stack.layer_mut(ids.galaxy), ov, vt);
            active_decls.push(self.galaxy.declaration());
        }
    }
}
