//! Perceptual OKLab color balancing, explicit-black exception, and
//! highlight-offset middle-ground blending.
use crate::vt::{CellBgState, Rgb};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Oklab {
    pub l: f32,
    pub a: f32,
    pub b: f32,
}

fn srgb_to_linear(u: u8) -> f32 {
    let c = u as f32 / 255.0;
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn linear_to_srgb(c: f32) -> u8 {
    let c = c.clamp(0.0, 1.0);
    let s = if c <= 0.0031308 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    };
    (s * 255.0).round().clamp(0.0, 255.0) as u8
}

pub fn rgb_to_oklab(c: Rgb) -> Oklab {
    let r = srgb_to_linear(c.r);
    let g = srgb_to_linear(c.g);
    let b = srgb_to_linear(c.b);

    let l = (0.412_221_46 * r + 0.536_332_55 * g + 0.051_445_995 * b).cbrt();
    let m = (0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b).cbrt();
    let s = (0.088_302_46 * r + 0.281_718_85 * g + 0.629_978_7 * b).cbrt();

    Oklab {
        l: 0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s,
        a: 1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s,
        b: 0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s,
    }
}

pub fn oklch_to_rgb(lab: Oklab) -> Rgb {
    let l_ = lab.l + 0.396_337_78 * lab.a + 0.215_803_76 * lab.b;
    let m_ = lab.l - 0.105_561_346 * lab.a - 0.063_854_17 * lab.b;
    let s_ = lab.l - 0.089_484_18 * lab.a - 1.291_485_5 * lab.b;

    let l = l_ * l_ * l_;
    let m = m_ * m_ * m_;
    let s = s_ * s_ * s_;

    let r = 4.076_741_7 * l - 3.307_711_6 * m + 0.230_969_94 * s;
    let g = -1.268_438 * l + 2.609_757_4 * m - 0.341_319_38 * s;
    let b = -0.004_196_086_3 * l - 0.703_418_6 * m + 1.707_614_7 * s;
    Rgb::new(linear_to_srgb(r), linear_to_srgb(g), linear_to_srgb(b))
}

/// Blend two colors to a perceptual OKLab midpoint while preserving hue/visibility.
pub fn highlight_offset_blend(effect_bg: Rgb, region_bg: Rgb, weight: f32) -> Rgb {
    let t = weight.clamp(0.0, 1.0);
    let e = rgb_to_oklab(effect_bg);
    let r = rgb_to_oklab(region_bg);
    oklch_to_rgb(Oklab {
        l: e.l + (r.l - e.l) * t,
        a: e.a + (r.a - e.a) * t,
        b: e.b + (r.b - e.b) * t,
    })
}

/// Minimum perceptual OKLab lightness advantage kept by text over its background.
/// Text is kept at least one shade brighter than the background and is never darkened.
pub const SHADE_DELTA_L: f32 = 0.18;

/// Lower `bg`'s OKLab lightness by `drop_l` without flipping hue.
/// Chroma scales proportionally only below `L < 0.20` to avoid out-of-gamut clipping.
pub fn suppress_bg_lightness(bg: Rgb, drop_l: f32) -> Rgb {
    if drop_l <= 0.0 {
        return bg;
    }
    let mut lab = rgb_to_oklab(bg);
    let old_l = lab.l;
    let new_l = (old_l - drop_l).clamp(0.0, 1.0);
    if new_l < 0.20 && old_l > f32::EPSILON {
        let scale = (new_l / old_l).clamp(0.0, 1.0);
        lab.a *= scale;
        lab.b *= scale;
    }
    lab.l = new_l;
    oklch_to_rgb(lab)
}

/// Adjusts `(fg, bg)` perceptually to keep text at least one shade brighter than
/// an effect background without ever darkening text into dark-on-bright reverse video.
///
/// Mandatory rules:
/// - **Explicit-black exception:** If `cell_bg` is `ExplicitBlack` and `effect_bg`
///   is pure black (`#000000`), return `(orig_fg, Rgb::BLACK)` with NO mitigation.
/// - **Signed polarity:** Require `fg.l - bg.l >= SHADE_DELTA_L`; never darken `fg`.
/// - **Brighten text first, suppress background by remainder:** Lift `fg` toward white
///   first; if `fg` reaches ceiling `1.0`, suppress `bg` by the remaining deficit.
/// - **Blue-backed dark effect:** Preserve explicit RGB hue/chroma (do not destroy blue).
pub fn apply_contrast_mitigation(
    orig_fg: Rgb,
    cell_bg: CellBgState,
    effect_bg: Rgb,
    default_bg: Rgb,
    use_highlight_offset: bool,
) -> (Rgb, Rgb, bool) {
    // Explicit-black exception: never trigger mitigation merely to reveal explicit black.
    if cell_bg == CellBgState::ExplicitBlack && effect_bg.is_black() {
        return (orig_fg, Rgb::BLACK, false);
    }

    let bg_base = match cell_bg {
        CellBgState::ExplicitRgb(rgb) => {
            if use_highlight_offset {
                // Keep the explicit RGB hue intact while blending modestly toward effect.
                highlight_offset_blend(effect_bg, rgb, 0.72)
            } else {
                rgb
            }
        }
        CellBgState::ExplicitBlack => {
            if use_highlight_offset {
                highlight_offset_blend(effect_bg, Rgb::BLACK, 0.5)
            } else {
                Rgb::BLACK
            }
        }
        CellBgState::TerminalDefault | CellBgState::Unknown => effect_bg,
        CellBgState::Transparent => return (orig_fg, default_bg, false),
    };

    let mut fg_lab = rgb_to_oklab(orig_fg);
    let mut bg_lab = rgb_to_oklab(bg_base);
    let signed_delta = fg_lab.l - bg_lab.l;
    if signed_delta >= SHADE_DELTA_L {
        return (orig_fg, bg_base, false);
    }

    // Step A: brighten text first (never darken).
    let target_fg_l = (bg_lab.l + SHADE_DELTA_L).min(1.0);
    if target_fg_l > fg_lab.l {
        fg_lab.l = target_fg_l;
    }
    if fg_lab.l > 0.88 {
        fg_lab.a *= 0.45;
        fg_lab.b *= 0.45;
    }

    // Step B: suppress background only by remaining deficit after fg hits white ceiling.
    let deficit = (SHADE_DELTA_L - (fg_lab.l - bg_lab.l)).max(0.0);
    if deficit > 0.0 {
        let old_l = bg_lab.l;
        bg_lab.l = (old_l - deficit).max(0.0);
        if bg_lab.l < 0.20 && old_l > f32::EPSILON {
            let scale = (bg_lab.l / old_l).clamp(0.0, 1.0);
            bg_lab.a *= scale;
            bg_lab.b *= scale;
        }
    }
    (oklch_to_rgb(fg_lab), oklch_to_rgb(bg_lab), true)
}
