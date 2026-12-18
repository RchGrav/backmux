/* console/fx_ripple.c - the screen as a water surface: each key typed
 * drops a pebble where it was typed.
 *
 * Rings disperse into concentric capillary-gravity wave packets, cross and
 * interfere, pass through horizontal bars with reduced amplitude and
 * reflect off solid obstacles and screen edges. */
#include "fx_internal.h"
#include <math.h>
#include <stdlib.h>
#include <string.h>

#define DAMPING 0.983f
#define DROP_DEPTH 5.2f
#define DROP_RADIUS 2.15f /* in points */
#define STILL 0.018f      /* below this height everywhere the water is still */

static const struct fx_rgb SHINE = {0xe2, 0xf5, 0xff}, DEEP = {0x00, 0x09, 0x16};

void fx_rings_free(struct ripple *s) {
    free(s->now);
    free(s->was);
    *s = (struct ripple){0};
}

static int water(struct ripple *s, int rows, int cols) {
    fx_rings_free(s);
    s->w = cols, s->h = rows * 2;
    s->now = calloc((size_t)s->w * s->h, sizeof(float));
    s->was = calloc((size_t)s->w * s->h, sizeof(float));
    if (s->now && s->was) return 0;
    fx_rings_free(s);
    return -1;
}

static int ripple_begin(struct fx *f, const struct backmux_snapshot *in) {
    (void)in;
    return water(f->st, f->rows, f->cols);
}

static void ripple_release(struct fx *f) {
    fx_rings_free(f->st);
}

static void ripple_key(struct fx *f, int row, int col) {
    fx_rings_key(f->st, f, row, col, f->level);
}

void fx_rings_key(struct ripple *s, const struct fx *f, int row, int col, float level) {
    if ((s->w != f->cols || s->h != f->rows * 2) && water(s, f->rows, f->cols)) return;
    float cx = (float)col + 0.5f, cy = (float)row * 2.0f + 1.0f;
    int reach = (int)ceilf(DROP_RADIUS * 2.6f);
    float depth = DROP_DEPTH * (0.32f + 0.68f * level);
    for (int y = (int)cy - reach; y <= (int)cy + reach; y++)
        for (int x = (int)cx - reach; x <= (int)cx + reach; x++) {
            if (x < 1 || y < 1 || x >= s->w - 1 || y >= s->h - 1) continue;
            float dx = (float)x - cx, dy = (float)y - cy;
            float r2 = (dx * dx + dy * dy) / (DROP_RADIUS * DROP_RADIUS);
            /* Central cavity surrounded by a subtle raised capillary rim. */
            s->now[(size_t)y * s->w + x] -= depth * (1.0f - 0.35f * r2) * expf(-r2);
        }
    s->moving = true;
}

static void ripple_end(struct fx *f) {
    struct ripple *s = f->st;
    fx_set_phase(f, s->moving ? FX_ENDING : FX_OFF);
}

enum ripple_barrier { WAVE_OPEN, WAVE_BAR, WAVE_WALL };

static bool bar_cell(const struct backmux_cell *c) {
    return (c->attrs & BACKMUX_ATTR_REVERSE) || (c->ch >= 0x2580 && c->ch <= 0x2588) || c->ch == 0x2594;
}

static enum ripple_barrier typing_barrier(const struct backmux_cell *row, int x) {
    uint32_t ch = row[x].ch;
    switch (ch) {
    case 0x2500: case 0x2501: /* light and heavy */
    case 0x2504: case 0x2505: /* triple dash */
    case 0x2508: case 0x2509: /* quadruple dash */
    case 0x254c: case 0x254d: /* double dash */
    case 0x2550:              /* double line */
        return WAVE_BAR;
    }
    /* The solver only visits interior columns. Preserve isolated blocks. */
    if (bar_cell(row + x))
        return bar_cell(row + x - 1) || bar_cell(row + x + 1) ? WAVE_BAR : WAVE_WALL;
    return ch >= 0x2500 && ch <= 0x259f ? WAVE_WALL : WAVE_OPEN;
}

static void step_wave(struct ripple *s, const struct backmux_cell *cells, const uint8_t *solid,
                      const uint8_t *borders, float level);

static void ripple_step(struct fx *f, const struct backmux_snapshot *in) {
    struct ripple *s = f->st;
    if (in->rows * 2 != s->h || in->cols != s->w) {
        if (water(s, in->rows, in->cols) != 0) fx_set_phase(f, FX_OFF);
        return;
    }
    if (!s->moving) {
        if (f->phase == FX_ENDING) fx_set_phase(f, FX_OFF);
        return;
    }
    step_wave(s, in->cells, NULL, f->flow_mode == BM_FLOW_PANE ? NULL : f->borders, f->level);
}

void fx_rings_step(struct ripple *s, const uint8_t *solid, int cols, float level) {
    step_wave(s, NULL, cols == s->w ? solid : NULL, NULL, level);
}

static void step_wave(struct ripple *s, const struct backmux_cell *cells, const uint8_t *solid,
                      const uint8_t *borders, float level) {
    float most = 0.0f, damping = DAMPING - (1.0f - level) * 0.02f;
    int w = s->w, h = s->h;
    for (int y = 1; y < h - 1; y++) {
        size_t row = (size_t)(y / 2) * w;
        for (int x = 1; x < w - 1; x++) {
            size_t i = (size_t)y * w + x;
            enum ripple_barrier barrier = cells && !(borders && borders[row+x])
                                              ? typing_barrier(cells + row, x) : WAVE_OPEN;
            if (barrier == WAVE_WALL || (solid && solid[row + x] >= 2)) {
                s->was[i] = 0.0f;
                continue;
            }
            float n1 = s->now[i - 1] + s->now[i + 1] + s->now[i - (size_t)w] + s->now[i + (size_t)w];
            /* Capillary surface-tension dispersion via diagonal / second-ring curvature. */
            float diag = s->now[i - (size_t)w - 1] + s->now[i - (size_t)w + 1] +
                         s->now[i + (size_t)w - 1] + s->now[i + (size_t)w + 1];
            float lap = 0.44f * n1 + 0.06f * diag;
            float disp = (x > 1 && x + 2 < w && y > 1 && y + 2 < h)
                             ? 0.014f * (s->now[i - 2] + s->now[i + 2] + s->now[i - 2 * (size_t)w] +
                                         s->now[i + 2 * (size_t)w] - n1)
                             : 0.0f;
            float v = lap + disp - s->was[i];
            /* Damp velocity over both samples of a bar. A single rule
             * transmits about half the peak height of a typing ripple. */
            if (barrier == WAVE_BAR) {
                const float drag = 0.30f;
                v = (v + drag * s->was[i]) / (1 + drag);
            }
            s->was[i] = v * damping;
            most = fx_max(fabsf(s->was[i]), most);
        }
    }
    float *t = s->now;
    s->now = s->was, s->was = t;
    if (most < STILL) {
        memset(s->now, 0, sizeof(float) * (size_t)w * h);
        memset(s->was, 0, sizeof(float) * (size_t)w * h);
        s->moving = false;
    }
}

static float height(const struct ripple *s, int x, int y) {
    if (x < 0) x = 0;
    if (y < 0) y = 0;
    if (x >= s->w) x = s->w - 1;
    if (y >= s->h) y = s->h - 1;
    return s->now[(size_t)y * s->w + x];
}

#ifdef BACKMUX_TESTING
float fx_test_ripple_height(const struct fx *f, int row, int col) {
    return height(f->st, col, row * 2);
}
#endif

static void ripple_paint(struct fx *f, const struct backmux_snapshot *in, const struct backmux_snapshot *under,
                         struct backmux_snapshot *out) {
    (void)under;
    fx_rings_paint(f, f->st, in, out, NULL, 1);
}

void fx_rings_paint(const struct fx *f, const struct ripple *s, const struct backmux_snapshot *in,
                    struct backmux_snapshot *out, const uint8_t *cover, float fade) {
    if (!s->moving || in->rows * 2 != s->h || in->cols != s->w) return;
    for (int r = 0; r < f->rows; r++)
        for (int c = 0; c < f->cols; c++) {
            size_t i = (size_t)r * f->cols + c;
            if (cover && cover[i] < 128) continue;
            int y = r * 2;
            float gx, gy;
            if (c > 0 && c < s->w - 1 && y > 0 && y + 2 < s->h) {
                const float *p = &s->now[(size_t)y * s->w + c];
                gx = (p[1] + p[s->w + 1] - p[-1] - p[s->w - 1]) * 0.25f;
                gy = (p[2 * s->w] - p[-s->w]) * (1.0f / 3.0f);
            } else {
                gx = (height(s, c + 1, y) + height(s, c + 1, y + 1) - height(s, c - 1, y) - height(s, c - 1, y + 1)) * 0.25f;
                gy = (height(s, c, y + 2) - height(s, c, y - 1)) * (1.0f / 3.0f);
            }
            if (fabsf(gx) + fabsf(gy) < 0.01f) continue;
            float scale = fade / (1.0f + 0.54f * (fabsf(gx) + fabsf(gy)));
            gx *= scale;
            gy *= scale;
            float light = -(gx * 0.6f + gy * 0.8f) * 0.64f;
            struct backmux_cell *d = fx_at(out, r, c);
            if (light > 0.0f) {
                float crest = fx_smoothstep(0.07f, 0.44f, light);
                float glint = crest * crest;
                struct fx_rgb hue = fx_lerp((struct fx_rgb){52, 166, 218}, SHINE, crest);
                fx_light(f, d, hue, fx_clamp01(light * 1.45f), fx_clamp01(light * 0.25f + glint * 0.18f));
            } else fx_tint(f, d, DEEP, fx_clamp01(-light * 0.9f), fx_clamp01(-light * 0.8f));
        }
}

static bool ripple_busy(const struct fx *f) {
    return ((const struct ripple *)f->st)->moving;
}

const struct fx_ops fx_ripple_ops = {
    .name = "ripple",
    .state_size = sizeof(struct ripple),
    .cursor_shown = true,
    .begin = ripple_begin,
    .end = ripple_end,
    .key = ripple_key,
    .step = ripple_step,
    .paint = ripple_paint,
    .busy = ripple_busy,
    .release = ripple_release,
};
