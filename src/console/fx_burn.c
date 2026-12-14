/* Two ignition points spread upward across a noise field. The leading
 * edge heats a half-row grid that carries the flames upward. Cells behind
 * the edge reveal the incoming frame as the last sparks cool. */
#include "fx_internal.h"
#include <math.h>
#include <stdlib.h>

#define BURN_S 2.8f   /* the last cell catches */
#define SCORCH_S 0.55f /* how long before a cell catches its text browns */
#define GLOW_S 0.30f  /* how long a cell glows after it catches */
#define ASH_S 0.55f   /* how long the heat tint lasts */
#define SPARKS 160
#define COOLING 0.16f /* the heat a flame pixel loses each step, at most */

static const struct fx_rgb SCORCH = {0x6a, 0x3c, 0x14},
                           PAPER_HOT = {0xff, 0xd2, 0x7a};

struct spark {
    float x, y, vx, vy, life;
};

struct burn {
    float *at;   /* rows * cols: when each cell catches, in seconds */
    float *heat; /* rows * 2 * cols: the flames */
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
    if (!s->at || !s->heat || fx_dots_init(&s->dots, f->rows, f->cols))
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
    for (int y = 0; y < h - 1; y++) {
        float curl = sinf(y * 0.53f + f->t * 9);
        const float *below = &s->heat[(size_t)(y + 1) * w];
        float *row = &s->heat[(size_t)y * w];
        for (int x = 0; x < w; x++) {
            int left = x ? x - 1 : x, right = x + 1 < w ? x + 1 : x;
            if (below[x] + below[left] + below[right] + row[x] < 0.04f) {
                row[x] = 0;
                continue;
            }
            float drift = wind * 0.5f + curl * 0.28f + fx_randr(f, -0.18f, 0.18f);
            float side = below[drift > 0 ? left : right];
            float carried = below[x] + (side - below[x]) * fabsf(drift);
            row[x] = fx_max(row[x] * 0.48f, carried - fx_randr(f, 0.03f, COOLING * 0.75f));
        }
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
static void burn_cell(const struct fx *f, struct backmux_cell *d, const struct backmux_cell *under, float age) {
    if (age < -SCORCH_S) return;
    bool bg = f->theme_known || !(d->flags & BACKMUX_CELL_BG_DEFAULT);
    if (age < 0.0f) { /* the heat ahead of the edge */
        float k = fx_smoothstep(-SCORCH_S, 0.0f, age);
        fx_tint(f, d, SCORCH, 0.75f * k, bg * 0.35f * k * k);
        return;
    }
    if (age < GLOW_S) {
        float k = age / GLOW_S;
        fx_tint(f, d, fx_lerp(PAPER_HOT, SCORCH, k), 0.94f, bg * 0.16f * (1 - k));
        return;
    }
    *d = *under;
    float k = 1 - fx_smoothstep(GLOW_S, GLOW_S + ASH_S, age);
    if (k > 0) fx_tint(f, d, SCORCH, k * 0.35f, f->theme_known ? k * 0.10f : 0);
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
            if (age >= -SCORCH_S)
                burn_cell(f, &out->cells[i], below ? &below[i] : &blank, age);
            /* Spread heat across adjacent columns to light the rising plume. */
            const float *row = &s->heat[(size_t)(r * 2) * f->cols];
            float heat = row[c] + row[c + f->cols];
            if (c) heat += row[c - 1];
            if (c + 1 < f->cols) heat += row[c + 1];
            if (heat > 0.1f)
                fx_light(f, &out->cells[i], (struct fx_rgb){255, 83, 12}, heat * 0.11f, heat * 0.092f);
        }
    fx_dots_clear(&s->dots);
    for (int y = 0; y < f->rows * 2; y++) {
        float sway = sinf(y * 0.43f + f->t * 9);
        for (int x = 0; x < f->cols; x++) {
            float h = s->heat[(size_t)y * f->cols + x];
            if (h < 0.12f) continue;
            float u = x * 2 + (fx_hash3(0xb12u, x, y / 4, 0) & 1);
            fx_dot_line(&s->dots, u, y * 2 + 1, u + sway, y * 2 - h,
                        fx_heat(0.15f + h * 0.85f), fx_smoothstep(0.1f, 0.7f, h));
        }
    }
    for (int i = 0; i < SPARKS; i++) {
        const struct spark *p = &s->spark[i];
        if (p->life > 0.0f) fx_dot(&s->dots, p->x, p->y, fx_heat(0.45f + 0.5f * fx_clamp01(p->life)), fx_clamp01(p->life * 1.5f));
    }
    fx_dots_paint(f, &s->dots, out, f->theme_known ? 0.055f : 0, 0.55f);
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
