/* A pair of curved bands pass across the pane without replacing glyphs. */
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
    const struct fx_rgb mint = {68, 255, 211}, lilac = {172, 123, 255};
    float phase = f->t / 1.15f;
    float front = 1.95f * phase * (1.6f - 0.6f * phase) - 0.40f;
    for (int r = 0; r < f->rows; r++) {
        float y = (r + 0.5f) / f->rows;
        float center = front - 0.28f * y * y + 0.046f * sinf(y * 8 - phase * 6);
        struct fx_rgb hue = fx_lerp(mint, lilac, y);
        for (int c = 0; c < f->cols; c++) {
            float d = (c + 0.5f) / f->cols - center;
            if (d < -0.26f || d > 0.16f) continue;
            float k = 1 - fx_smoothstep(0, 0.16f, d < 0 ? -d : d);
            float tail = d + 0.19f;
            k += 0.36f * (1 - fx_smoothstep(0, 0.07f, tail < 0 ? -tail : tail));
            float curtain = 0.8f + 0.2f * sinf(95 * d + y * 6 + phase * 8);
            struct fx_rgb color = fx_lerp((struct fx_rgb){63, 97, 234}, hue, curtain * k);
            fx_tint(f, fx_at(out, r, c), color, 0.76f * k, 0.26f * k * curtain);
        }
    }
}

const struct fx_ops fx_aurora_ops = {
    .name = "aurora", .step = aurora_step, .paint = aurora_paint, .cursor_shown = true,
};
