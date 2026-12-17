/* Shimmering geomagnetic aurora curtains with altitude emission bands
 * (violet nitrogen upper fringes to emerald 557.7 nm oxygen lower borders)
 * and fine vertical ray striations without replacing glyphs. */
#include "fx_internal.h"
#include <math.h>

static void aurora_step(struct fx *f, const struct backmux_snapshot *in) {
    (void)in;
    if (f->t >= 1.15f) fx_set_phase(f, FX_OFF);
}

static void aurora_paint(struct fx *f, const struct backmux_snapshot *in,
                         const struct backmux_snapshot *under, struct backmux_snapshot *out) {
    (void)in;
    (void)under;
    const struct fx_rgb violet = {184, 96, 255}, teal = {64, 232, 224}, emerald = {72, 255, 168};
    float phase = f->t / 1.15f;
    float front = 1.95f * phase * (1.6f - 0.6f * phase) - 0.40f;
    for (int r = 0; r < f->rows; r++) {
        float y = (r + 0.5f) / f->rows;
        float center = front - 0.26f * y * y + 0.052f * sinf(y * 8.5f - phase * 6.5f);
        struct fx_rgb altitude_hue = y < 0.45f
                                         ? fx_lerp(violet, teal, y / 0.45f)
                                         : fx_lerp(teal, emerald, (y - 0.45f) / 0.55f);
        for (int c = 0; c < f->cols; c++) {
            float u = (c + 0.5f) / f->cols;
            float d = u - center;
            if (d < -0.28f || d > 0.18f) continue;
            float k = 1 - fx_smoothstep(0, 0.17f, d < 0 ? -d : d);
            float tail = d + 0.20f;
            k += 0.40f * (1 - fx_smoothstep(0, 0.08f, tail < 0 ? -tail : tail));
            /* Geomagnetic vertical ray striations shimmering along the curtain fold. */
            float rays = 0.72f + 0.28f * sinf(105 * d + u * 24 - phase * 11) * cosf(u * 41 + phase * 7);
            struct fx_rgb color = fx_lerp((struct fx_rgb){54, 88, 226}, altitude_hue, rays * fx_clamp01(k));
            fx_tint(f, fx_at(out, r, c), color, 0.78f * fx_clamp01(k), 0.28f * fx_clamp01(k) * rays);
        }
    }
}

const struct fx_ops fx_aurora_ops = {
    .name = "aurora", .step = aurora_step, .paint = aurora_paint, .cursor_shown = true,
};
