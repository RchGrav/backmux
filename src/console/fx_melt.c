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
    float *start; /* one per column */
    float fall;   /* FALL_S for this level */
};

static int melt_begin(struct fx *f, const struct backmux_snapshot *in) {
    (void)in;
    struct melt *s = f->st;
    s->start = calloc((size_t)f->cols, sizeof(float));
    if (!s->start) return -1;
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
    free(((struct melt *)f->st)->start);
}

static void melt_step(struct fx *f, const struct backmux_snapshot *in) {
    (void)in;
    const struct melt *s = f->st;
    if (f->phase == FX_RUNNING && f->t >= (WAIT_S + FALL_S) * (s->fall / FALL_S)) fx_set_phase(f, FX_COVERED);
}

static void melt_paint(struct fx *f, const struct backmux_snapshot *in, const struct backmux_snapshot *under,
                       struct backmux_snapshot *out) {
    const struct melt *s = f->st;
    if (f->phase == FX_COVERED) {
        fx_fill_under(out, under);
        return;
    }
    const struct backmux_cell *below = fx_under_cells(under, out);
    for (int c = 0; c < f->cols; c++) {
        float u = fx_clamp01((f->t - s->start[c]) / s->fall);
        int drop = (int)floorf(fx_ease_in_cubic(u) * (float)(f->rows + 1));
        for (int r = 0; r < f->rows; r++) {
            struct backmux_cell *d = fx_at(out, r, c);
            int from = r - drop;
            if (from >= 0) {
                *d = *fx_get(in, from, c);
                if (drop > 0 && from < 2) fx_tint(f, d, (struct fx_rgb){0, 0, 0}, 0.0f, 0.25f * (float)(2 - from)); /* the falling edge's shade */
            } else {
                *d = below ? below[(size_t)r * f->cols + c] : fx_blank();
                if (r == drop - 1) fx_tint(f, d, (struct fx_rgb){0, 0, 0}, 0.3f, 0.35f); /* the shadow it drops on under */
            }
        }
    }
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
