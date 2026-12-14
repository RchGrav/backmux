/* console/fx_ripple.c - the screen as a water surface: each key typed
 * drops a pebble where it was typed.
 *
 * Rings spread from each drop, cross and pass through each other, reflect
 * from the screen's edges, and fade. Each cell
 * shows the cell its light comes from through the water: one shifted down
 * the slope of the surface under it. The slope also shades the cell, light
 * where the surface faces the upper left and dark where it faces away, so
 * the rings read as raised glass.
 *
 * How: the classic two-buffer wave: each step a point's new height is half
 * the sum of its four neighbors minus its height a step ago, a little
 * damped. The surface has two points a cell, one for each half of the cell,
 * so its points are about square. Nothing moves when the water is still:
 * the effect asks for no frames then. fx_stop lets the water settle first.
 *
 * The level (fx_set_level) is how deep the water is: a shallow puddle
 * takes a smaller pebble and stills sooner. */
#include "fx_internal.h"
#include <math.h>
#include <stdlib.h>
#include <string.h>

#define DAMPING 0.982f
#define DROP_DEPTH 5.0f
#define DROP_RADIUS 2.2f /* in points */
#define BEND 1.1f        /* cells of shift for a slope of 1 */
#define STILL 0.02f      /* below this height everywhere the water is still */

static const struct fx_rgb SHINE = {0xd8, 0xf0, 0xff}, DEEP = {0x00, 0x08, 0x14};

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
    int reach = (int)ceilf(DROP_RADIUS * 2.5f);
    float depth = DROP_DEPTH * (0.3f + 0.7f * level);
    for (int y = (int)cy - reach; y <= (int)cy + reach; y++)
        for (int x = (int)cx - reach; x <= (int)cx + reach; x++) {
            if (x < 1 || y < 1 || x >= s->w - 1 || y >= s->h - 1) continue;
            float dx = (float)x - cx, dy = (float)y - cy;
            s->now[(size_t)y * s->w + x] -= depth * expf(-(dx * dx + dy * dy) / (DROP_RADIUS * DROP_RADIUS));
        }
    s->moving = true;
}

static void ripple_end(struct fx *f) {
    struct ripple *s = f->st;
    fx_set_phase(f, s->moving ? FX_ENDING : FX_OFF); /* the water settles first */
}

static void ripple_step(struct fx *f, const struct backmux_snapshot *in) {
    struct ripple *s = f->st;
    if (in->rows * 2 != s->h || in->cols != s->w) { /* the screen changed size: still water of the new size */
        if (water(s, in->rows, in->cols) != 0) fx_set_phase(f, FX_OFF);
        return;
    }
    if (!s->moving) {
        if (f->phase == FX_ENDING) fx_set_phase(f, FX_OFF);
        return;
    }
    fx_rings_step(s, f->level);
}

void fx_rings_step(struct ripple *s, float level) {
    float most = 0.0f, damping = DAMPING - (1.0f - level) * 0.02f;
    for (int y = 1; y < s->h - 1; y++)
        for (int x = 1; x < s->w - 1; x++) {
            size_t i = (size_t)y * s->w + x;
            float v = (s->now[i - 1] + s->now[i + 1] + s->now[i - (size_t)s->w] + s->now[i + (size_t)s->w]) * 0.5f -
                      s->was[i];
            s->was[i] = v * damping; /* was becomes the next step's now */
            most = fx_max(fabsf(s->was[i]), most);
        }
    float *t = s->now;
    s->now = s->was, s->was = t;
    if (most < STILL) {
        memset(s->now, 0, sizeof(float) * (size_t)s->w * s->h);
        memset(s->was, 0, sizeof(float) * (size_t)s->w * s->h);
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
            /* the slope at the cell's middle, from both of its points */
            float gx, gy;
            if (c > 0 && c < s->w - 1 && y > 0 && y + 2 < s->h) { /* away from the edges: the points are all there */
                const float *p = &s->now[(size_t)y * s->w + c];
                gx = (p[1] + p[s->w + 1] - p[-1] - p[s->w - 1]) * 0.25f;
                gy = (p[2 * s->w] - p[-s->w]) * (1.0f / 3.0f);
            } else {
                gx = (height(s, c + 1, y) + height(s, c + 1, y + 1) - height(s, c - 1, y) - height(s, c - 1, y + 1)) * 0.25f;
                gy = (height(s, c, y + 2) - height(s, c, y - 1)) * (1.0f / 3.0f);
            }
            if (fabsf(gx) + fabsf(gy) < 0.01f) continue;
            /* Several keys can land at one cursor position in a single
             * frame. Limit refraction without clipping the wave itself. */
            float scale = fade / (1.0f + 0.58f * (fabsf(gx) + fabsf(gy)));
            gx *= scale;
            gy *= scale;
            int sc = c + fx_round(gx * BEND), sr = r + fx_round(gy * BEND / FX_ASPECT);
            sc = sc < 0 ? 0 : sc >= f->cols ? f->cols - 1 : sc;
            sr = sr < 0 ? 0 : sr >= f->rows ? f->rows - 1 : sr;
            if (cover && cover[(size_t)sr * f->cols + sc] < 128) continue;
            const struct backmux_cell *src = fx_get(in, sr, sc);
            if (src->width == 0 && sc > 0) src = fx_get(in, sr, sc - 1);
            float light = -(gx * 0.6f + gy * 0.8f) * 0.6f; /* the surface facing the upper left is lit */
            if (cover && src->width == 2 && (c + 1 == f->cols || cover[i + 1] < 128)) continue;
            bool moved = sr != r || sc != c;
            if (moved || f->ops == &fx_ripple_ops) fx_place(out, r, c, src);
            for (int k = 0; k < src->width && c + k < f->cols; k++) { /* a wide character moves whole */
                struct backmux_cell *d = fx_at(out, r, c + k);
                if (moved && f->ops == &fx_storm_ops)
                    fx_submerge(f, d, cover ? fade * cover[i + k] / 255.0f : fade);
                if (light > 0.0f) {
                    float crest = fx_smoothstep(0.08f, 0.48f, light);
                    struct fx_rgb hue = fx_lerp((struct fx_rgb){48, 155, 209}, SHINE, crest);
                    fx_light(f, d, hue, fx_clamp01(light * 1.4f), fx_clamp01(light * 0.24f + crest * 0.14f));
                } else fx_tint(f, d, DEEP, fx_clamp01(-light * 0.9f), fx_clamp01(-light * 0.8f));
            }
            if (src->width == 2) c++;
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
