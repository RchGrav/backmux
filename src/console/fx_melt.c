/* console/fx_melt.c - the frame melts down the screen, and under shows
 * above it: for switching from one view to another.
 *
 * The frame slides down in strips 2 to 6 columns wide, each starting a
 * little before or after its neighbors, slowly at first and then faster,
 * so the frame's lower edge runs like wax. About 1.3 s; then the phase is
 * FX_COVERED, showing only under, until fx_stop. A lower level
 * (fx_set_level: firmer ground) holds on longer and sinks slower: at 0 it
 * takes twice as long.
 *
 * Why strips: a column that is a row off from its neighbor cuts every word
 * it crosses, so single columns turn text into confetti. The strips' starts
 * follow a smooth wave across the screen, and a few strips run ahead of
 * it as drips. */
#include "fx_internal.h"
#include <math.h>
#include <stdlib.h>

#define WAIT_S 0.35f /* the latest a column starts, at level 1 */
#define FALL_S 0.85f /* how long a column takes to leave the screen, at level 1 */

struct melt {
    struct fx_dots drops;
    float *start; /* one per column */
    float fall;   /* FALL_S for this level */
};

static int melt_begin(struct fx *f, const struct backmux_snapshot *in) {
    (void)in;
    struct melt *s = f->st;
    s->start = calloc((size_t)f->cols, sizeof(float));
    if (!s->start) return -1;
    if (fx_dots_init(&s->drops, f->rows, f->cols)) {
        free(s->start);
        return -1;
    }
    uint32_t seed = fx_rand(f);
    float lo = 1e9f, hi = -1e9f;
    for (int c = 0; c < f->cols;) {
        int w = fx_randi(f, 2, 6);
        float v = fx_fbm3(seed, (float)c * 0.06f, 0.0f, 0.0f, 3) + fx_randr(f, -0.04f, 0.04f);
        if (fx_randf(f) < 0.12f) v -= fx_randr(f, 0.15f, 0.3f); /* a drip */
        for (int k = 0; k < w && c < f->cols; k++, c++) s->start[c] = v;
        lo = fminf(lo, v), hi = fmaxf(hi, v);
    }
    float slow = 2.0f - f->level;
    s->fall = FALL_S * slow;
    for (int c = 0; c < f->cols; c++) s->start[c] = (s->start[c] - lo) / fmaxf(hi - lo, 0.01f) * WAIT_S * slow;
    return 0;
}

static void melt_release(struct fx *f) {
    struct melt *s = f->st;
    free(s->start);
    fx_dots_free(&s->drops);
}

static void melt_step(struct fx *f, const struct backmux_snapshot *in) {
    (void)in;
    const struct melt *s = f->st;
    if (f->phase == FX_RUNNING && f->t >= (WAIT_S + FALL_S) * (s->fall / FALL_S)) fx_set_phase(f, FX_COVERED);
}

static void melt_paint(struct fx *f, const struct backmux_snapshot *in, const struct backmux_snapshot *under,
                       struct backmux_snapshot *out) {
    struct melt *s = f->st;
    if (f->phase == FX_COVERED) {
        fx_fill_under(out, under);
        return;
    }
    const struct backmux_cell *below = fx_under_cells(under, out);
    fx_dots_clear(&s->drops);
    for (int c = 0; c < f->cols; c++) {
        float u = fx_clamp01((f->t - s->start[c]) / s->fall);
        float distance = fx_ease_in_cubic(u) * (f->rows + 1);
        int drop = (int)floorf(distance);
        float fraction = distance - drop;
        uint32_t h = fx_hash3(0x4215u, c, 0, 0);
        for (int r = 0; r < f->rows; r++) {
            struct backmux_cell *d = fx_at(out, r, c);
            int from = r - drop;
            if (from >= 0) {
                *d = *fx_get(in, from, c);
                if (drop && from == 0)
                    fx_light(f, d, (struct fx_rgb){104, 200, 255}, 0.5f, 0.04f * (1 - u));
                /* A moving glyph pulls a tapered strand of its own color
                 * through the gap above it. Gravity separates the tip. */
                if (drop && fx_has_text(d) && d->width == 1 && (from == 0 || !fx_has_text(fx_get(in, from - 1, c)))) {
                    struct fx_rgb color = fx_fg_of(f, d);
                    float length = u * u * (6 + (h & 15));
                    float bottom = r * 4 + fraction * 4;
                    float x = c * 2 + ((h >> 4) & 1);
                    for (int j = 1; j < length; j++) {
                        float q = j / length;
                        if (q > 0.62f && q < 0.9f && length > 7) continue;
                        fx_dot(&s->drops, x, bottom - j, color, 0.85f - q * 0.63f);
                    }
                    /* Surface-tension pendant bead at the leading liquid tip. */
                    if (length > 2.5f) {
                        struct fx_rgb bead = fx_lerp(color, (struct fx_rgb){210, 240, 255}, 0.42f);
                        fx_dot(&s->drops, x, bottom, bead, 0.96f);
                        if (length > 8.0f) fx_dot(&s->drops, x + (x > 0 ? -1 : 1), bottom - 1, color, 0.52f);
                    }
                }
            } else {
                *d = below ? below[(size_t)r * f->cols + c] : fx_blank();
            }
        }
    }
    fx_dots_paint(f, &s->drops, out, 0, 1.01f);
}

/* Why: once the frame has gone, only under shows, and the effect changes nothing in it. */
static bool melt_busy(const struct fx *f) {
    return f->phase != FX_COVERED;
}

const struct fx_ops fx_melt_ops = {
    .name = "melt",
    .state_size = sizeof(struct melt),
    .per_cell = true,
    .begin = melt_begin,
    .step = melt_step,
    .paint = melt_paint,
    .busy = melt_busy,
    .release = melt_release,
};
