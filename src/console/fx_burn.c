/* console/fx_burn.c - the frame burns like paper, and under shows through
 * the holes.
 *
 * Fire starts at two points low on the screen and spreads, faster upward
 * than downward, along a ragged edge. Ahead of the edge the heat browns the
 * text; at the edge the paper glows orange and white; behind it the char
 * turns to ash that crumbles away and shows under. Flames rise from the
 * glowing edge over the text above it, and sparks drift up from it. About
 * 3.5 s. When nothing of the frame is left the phase is FX_COVERED; the
 * last flames and sparks die down over under.
 *
 * How: when each cell catches is fixed at the start (a burn-time field):
 * its distance from the nearest start point, with rows upward counted as
 * shorter, plus fractal noise. The look of a cell follows from how long
 * ago it caught. The flames are a heat field on the pixel canvas: each
 * step, the glowing edge heats the pixels on it, and each pixel takes the
 * heat of a pixel below it, less some, so heat climbs and fades. */
#include "fx_internal.h"
#include <math.h>
#include <stdlib.h>

#define BURN_S 2.8f   /* the last cell catches */
#define SCORCH_S 0.55f /* how long before a cell catches its text browns */
#define GLOW_S 0.30f  /* how long a cell glows after it catches */
#define ASH_S 0.55f   /* how long its ash takes to crumble */
#define SPARKS 160
#define COOLING 0.16f /* the heat a flame pixel loses each step, at most */

static const struct fx_rgb SCORCH = {0x6a, 0x3c, 0x14}, CHAR_BG = {0x24, 0x18, 0x10}, ASH = {0x0c, 0x0a, 0x09},
                           PAPER_HOT = {0xff, 0xd2, 0x7a};

struct spark {
    float x, y, vx, vy, life;
};

struct burn {
    float *at;   /* rows * cols: when each cell catches, in seconds */
    float *heat; /* rows * 2 * cols: the flames */
    struct fx_pixels px;
    struct fx_dots dots;
    struct spark spark[SPARKS];
    bool done;
    bool cold; /* done, and the last flame and spark have gone out */
};

static int burn_begin(struct fx *f, const struct backmux_snapshot *in) {
    (void)in;
    struct burn *s = f->st;
    size_t n = (size_t)f->rows * f->cols;
    s->at = calloc(n, sizeof(float));
    s->heat = calloc(n * 2, sizeof(float));
    if (!s->at || !s->heat || fx_pixels_init(&s->px, f->rows, f->cols) || fx_dots_init(&s->dots, f->rows, f->cols))
        return -1;
    float sx[2], sy[2];
    for (int k = 0; k < 2; k++) { /* low on the screen, one in each half */
        sx[k] = (float)f->cols * (0.15f + 0.3f * fx_randf(f) + 0.5f * (float)k);
        sy[k] = (float)f->rows * fx_randr(f, 0.65f, 0.95f);
    }
    uint32_t seed = fx_rand(f);
    float most = 0.0f;
    for (int r = 0; r < f->rows; r++)
        for (int c = 0; c < f->cols; c++) {
            float best = 1e9f;
            for (int k = 0; k < 2; k++) {
                float dx = (float)c - sx[k], dy = ((float)r - sy[k]) * FX_ASPECT;
                dy *= dy < 0.0f ? 0.55f : 1.4f; /* fire climbs */
                best = fminf(best, hypotf(dx, dy));
            }
            float ragged = fx_fbm3(seed, (float)c * 0.09f, (float)r * 0.18f, 0.0f, 4);
            float v = best + ragged * 26.0f;
            s->at[(size_t)r * f->cols + c] = v;
            most = fmaxf(most, v);
        }
    float least = 1e9f;
    for (size_t i = 0; i < n; i++) least = fminf(least, s->at[i]);
    for (size_t i = 0; i < n; i++) s->at[i] = (s->at[i] - least) / fmaxf(most - least, 1.0f) * BURN_S;
    return 0;
}

static void burn_release(struct fx *f) {
    struct burn *s = f->st;
    free(s->at);
    free(s->heat);
    fx_pixels_free(&s->px);
    fx_dots_free(&s->dots);
}

static void flames_step(struct fx *f, struct burn *s) {
    int w = f->cols, h = f->rows * 2;
    for (int r = 0; r < f->rows; r++) /* the glowing edge heats the flames */
        for (int c = 0; c < w; c++) {
            float age = f->t - s->at[(size_t)r * w + c];
            if (age < 0.0f || age > GLOW_S * 0.6f || fx_randf(f) < 0.55f) continue; /* tongues, not a sheet */
            float hot = 1.0f - age / (GLOW_S * 0.6f);
            float *p = &s->heat[(size_t)(r * 2 + 1) * w + c];
            *p = fx_max(*p, hot * fx_randr(f, 0.7f, 1.0f));
        }
    float wind = (fx_noise3(0x3171u, f->t * 0.7f, 0.0f, 0.0f) - 0.5f) * 1.6f;
    for (int y = 0; y < h - 1; y++) /* each pixel takes the heat below it, less some, pushed by the wind */
        for (int x = 0; x < w; x++) {
            int from = x + fx_round(fx_randr(f, -1.0f, 1.0f) + wind * fx_randf(f));
            if (from < 0) from = 0;
            if (from >= w) from = w - 1;
            float below = s->heat[(size_t)(y + 1) * w + from];
            float *p = &s->heat[(size_t)y * w + x];
            *p = fx_max(*p * 0.3f, below - fx_randf(f) * COOLING);
        }
    for (int x = 0; x < w; x++) s->heat[(size_t)(h - 1) * w + x] *= 0.5f;
}

static void sparks_step(struct fx *f, struct burn *s) {
    for (int i = 0; i < SPARKS; i++) {
        struct spark *p = &s->spark[i];
        if (p->life > 0.0f) {
            p->x += p->vx, p->y += p->vy;
            p->vx += fx_randr(f, -0.04f, 0.04f);
            p->vy *= 0.985f;
            p->life -= FX_STEP_S;
            continue;
        }
        if (s->done || fx_randf(f) > 0.25f) continue;
        int c = fx_randi(f, 0, f->cols - 1), r = fx_randi(f, 0, f->rows - 1);
        float age = f->t - s->at[(size_t)r * f->cols + c];
        if (age < 0.0f || age > GLOW_S) continue; /* sparks leave from the glowing edge */
        *p = (struct spark){(float)c * 2.0f + 1.0f, (float)r * 4.0f, fx_randr(f, -0.25f, 0.25f), fx_randr(f, -1.1f, -0.4f),
                            fx_randr(f, 0.5f, 1.3f)};
    }
}

static bool flames_out(const struct fx *f, const struct burn *s) {
    size_t n = (size_t)f->rows * 2 * f->cols;
    for (size_t i = 0; i < n; i++)
        if (s->heat[i] > 0.05f) return false;
    for (int i = 0; i < SPARKS; i++)
        if (s->spark[i].life > 0.0f) return false;
    return true;
}

static void burn_step(struct fx *f, const struct backmux_snapshot *in) {
    (void)in;
    struct burn *s = f->st;
    s->done = f->t > BURN_S + GLOW_S + ASH_S;
    flames_step(f, s);
    sparks_step(f, s);
    /* Why here: only a step changes the flames, and fx_due_in, which asks, may be called many times between steps. */
    s->cold = s->done && flames_out(f, s);
    if (s->done && f->phase == FX_RUNNING) fx_set_phase(f, FX_COVERED);
}

/* One cell, by how long ago it caught (negative: it has not yet). */
static void burn_cell(const struct fx *f, struct backmux_cell *d, const struct backmux_cell *under, float age, uint32_t h) {
    if (age < -SCORCH_S) return;
    if (age < 0.0f) { /* the heat ahead of the edge */
        float k = fx_smoothstep(-SCORCH_S, 0.0f, age);
        fx_tint(f, d, SCORCH, 0.75f * k, 0.35f * k * k);
        return;
    }
    if (age < GLOW_S) { /* the glowing edge: the text's shape, dark, on a bright ground */
        float k = age / GLOW_S;
        struct fx_rgb ground = fx_lerp(PAPER_HOT, fx_heat(0.35f), k);
        if (!fx_has_text(d)) d->ch = (h & 3) ? ' ' : 0x2591;
        fx_set_fg(d, fx_heat(0.15f * (1.0f - k)));
        fx_set_bg(d, ground);
        d->attrs = 0;
        return;
    }
    float k = fx_clamp01((age - GLOW_S) / ASH_S); /* the char, crumbling */
    float gone = (float)(h & 0xff) / 255.0f * 0.7f + 0.15f; /* each cell falls away at its own moment */
    if (k > gone) {
        *d = *under;
        float lift = fx_smoothstep(gone, gone + 0.35f, k); /* the last of the soot clears from under */
        fx_tint(f, d, ASH, 0.6f * (1.0f - lift), 0.6f * (1.0f - lift));
        return;
    }
    static const uint32_t crumbs[] = {' ', 0x2591, 0x00b7, ' ', 0x2592, ' '};
    *d = fx_blank();
    d->ch = crumbs[(h >> 8) % 6];
    fx_set_bg(d, fx_lerp(CHAR_BG, ASH, k));
    fx_set_fg(d, fx_lerp(fx_heat(0.3f), (struct fx_rgb){0x3a, 0x36, 0x33}, fx_smoothstep(0.0f, 0.5f, k)));
}

static void burn_paint(struct fx *f, const struct backmux_snapshot *in, const struct backmux_snapshot *under,
                       struct backmux_snapshot *out) {
    (void)in;
    struct burn *s = f->st;
    const struct backmux_cell *below = fx_under_cells(under, out), blank = fx_blank();
    for (int r = 0; r < f->rows; r++)
        for (int c = 0; c < f->cols; c++) {
            size_t i = (size_t)r * f->cols + c;
            float age = f->t - s->at[i];
            if (age < -SCORCH_S) continue; /* the fire is not near this cell yet */
            burn_cell(f, &out->cells[i], below ? &below[i] : &blank, age, fx_hash3(0xb12u, c, r, 0));
        }
    fx_pixels_clear(&s->px);
    for (int y = 0; y < f->rows * 2; y++)
        for (int x = 0; x < f->cols; x++) {
            float h = s->heat[(size_t)y * f->cols + x];
            if (h > 0.08f) fx_pixel(&s->px, x, y, fx_heat(0.15f + h * 0.8f), 0.85f * fx_smoothstep(0.1f, 0.75f, h));
        }
    fx_pixels_paint(f, &s->px, out);
    fx_dots_clear(&s->dots);
    for (int i = 0; i < SPARKS; i++) {
        const struct spark *p = &s->spark[i];
        if (p->life > 0.0f) fx_dot(&s->dots, p->x, p->y, fx_heat(0.45f + 0.5f * fx_clamp01(p->life)), fx_clamp01(p->life * 1.5f));
    }
    fx_dots_paint(f, &s->dots, out, 0.2f, 0.55f);
}

static bool burn_busy(const struct fx *f) {
    const struct burn *s = f->st;
    return !s->done || !s->cold;
}

const struct fx_ops fx_burn_ops = {
    .name = "burn",
    .state_size = sizeof(struct burn),
    .per_cell = true,
    .begin = burn_begin,
    .step = burn_step,
    .paint = burn_paint,
    .busy = burn_busy,
    .release = burn_release,
};
