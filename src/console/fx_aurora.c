/* Persistent horizontal undulating geomagnetic aurora curtains with altitude
 * emission bands (excited N2+ rose lower border, 557.7 nm oxygen emerald sheet,
 * teal transition, and 630.0 nm violet-crimson upper fringes) and vertical
 * field-aligned ray striations without replacing terminal glyphs. */
#include "fx_internal.h"
#include <math.h>

#define AURORA_IN_S 0.90f
#define AURORA_OUT_S 0.55f

struct aurora {
    float stopped_at;
    bool stopping;
};

static void aurora_end(struct fx *f) {
    struct aurora *s = f->st;
    s->stopping = true;
    s->stopped_at = f->t;
    fx_set_phase(f, FX_ENDING);
}

static void aurora_step(struct fx *f, const struct backmux_snapshot *in) {
    (void)in;
    struct aurora *s = f->st;
    if (s->stopping && f->t >= s->stopped_at + AURORA_OUT_S) fx_set_phase(f, FX_OFF);
}

static struct fx_rgb aurora_spectrum(float above) {
    static const struct fx_rgb rose = {216, 92, 194}, emerald = {68, 255, 162}, teal = {56, 224, 218},
                               violet = {168, 86, 248};
    if (above < 0.022f) return fx_lerp(rose, emerald, fx_clamp01((above + 0.035f) / 0.057f));
    if (above < 0.135f) return fx_lerp(emerald, teal, (above - 0.022f) / 0.113f);
    return fx_lerp(teal, violet, fx_clamp01((above - 0.135f) / 0.19f));
}

void fx_aurora_paint_sky(const struct fx *f, struct backmux_snapshot *out, const uint8_t *submerged, float t,
                         float strength) {
    if (!out || out->rows < 2 || out->cols < 1 || strength < FX_LIGHT_MIN) return;
    int sky_rows = (int)ceilf((float)out->rows * 0.58f);
    if (sky_rows > out->rows) sky_rows = out->rows;

    for (int c = 0; c < out->cols; c++) {
        float u = ((float)c + 0.5f) / (float)out->cols;
        /* Two softly undulating horizontal curtain arcs drifting across the upper sky. */
        float base1 = 0.31f + 0.056f * sinf(u * 5.4f + t * 0.36f) + 0.026f * cosf(u * 11.2f - t * 0.24f);
        float base2 = 0.18f + 0.044f * cosf(u * 4.1f - t * 0.29f) + 0.022f * sinf(u * 9.4f + t * 0.43f);

        for (int r = 0; r < sky_rows; r++) {
            size_t idx = (size_t)r * out->cols + c;
            if (submerged && submerged[idx] >= 128) continue;
            struct backmux_cell *cell = &out->cells[idx];
            if (cell->attrs & BACKMUX_ATTR_REVERSE) continue;

            float y = ((float)r + 0.5f) / (float)out->rows;
            float dy1 = base1 - y;
            float band1 = 0.0f;
            if (dy1 > -0.052f) {
                float edge = fx_smoothstep(-0.052f, 0.004f, dy1);
                float decay = dy1 > 0.0f ? expf(-dy1 * 5.8f) : 1.0f;
                float u1 = u + dy1 * 0.13f;
                float rays1 = 0.54f + 0.46f * (0.5f + 0.5f * sinf(u1 * 44.0f - t * 1.15f)) *
                                          (0.62f + 0.38f * cosf(u1 * 81.0f + t * 0.82f));
                band1 = edge * decay * rays1;
            }

            float dy2 = base2 - y;
            float band2 = 0.0f;
            if (dy2 > -0.045f) {
                float edge = fx_smoothstep(-0.045f, 0.005f, dy2);
                float decay = dy2 > 0.0f ? expf(-dy2 * 6.5f) : 1.0f;
                float u2 = u - dy2 * 0.10f;
                float rays2 = 0.58f + 0.42f * (0.5f + 0.5f * cosf(u2 * 37.0f + t * 0.94f));
                band2 = 0.58f * edge * decay * rays2;
            }

            float total = band1 + band2;
            float horizon_fade = 1.0f - fx_smoothstep(0.42f, 0.58f, y);
            float k = fx_clamp01(total * horizon_fade * strength);
            if (k < FX_LIGHT_MIN) continue;

            struct fx_rgb c1 = aurora_spectrum(dy1);
            struct fx_rgb c2 = aurora_spectrum(dy2 + 0.04f);
            struct fx_rgb hue = band2 > 0.001f ? fx_lerp(c1, c2, band2 / (total + 1e-5f)) : c1;

            if (!f->theme_known && (cell->flags & BACKMUX_CELL_BG_DEFAULT)) {
                fx_set_bg(cell, fx_lerp(f->theme_bg, hue, 0.34f * k));
                if (fx_has_text(cell)) fx_light(f, cell, hue, 0.36f * k, 0.0f);
            } else {
                fx_tint(f, cell, hue, fx_has_text(cell) ? 0.34f * k : 0.0f, 0.34f * k);
            }
        }
    }
}

static void aurora_paint(struct fx *f, const struct backmux_snapshot *in, const struct backmux_snapshot *under,
                         struct backmux_snapshot *out) {
    (void)in;
    (void)under;
    const struct aurora *s = f->st;
    float fade_in = fx_smoothstep(0.0f, AURORA_IN_S, s->stopping ? s->stopped_at : f->t);
    float fade_out = s->stopping ? 1.0f - fx_smoothstep(0.0f, AURORA_OUT_S, f->t - s->stopped_at) : 1.0f;
    fx_aurora_paint_sky(f, out, NULL, f->t, f->level * fade_in * fade_out);
}

const struct fx_ops fx_aurora_ops = {
    .name = "aurora",
    .state_size = sizeof(struct aurora),
    .cursor_shown = true,
    .end = aurora_end,
    .step = aurora_step,
    .paint = aurora_paint,
};
