/* console/fx_storm.c - a thunderstorm over the frame.
 *
 * Clouds gather along the top and rain builds over about 2.5 s. The rain falls in three
 * layers: far drops small, dim, and slow; near drops long, bright, and
 * fast, all slanted by a gusting wind. Near drops land on the first text in
 * their way and splash. Every few seconds lightning strikes: a jagged,
 * branching bolt from the top of the screen that flickers through two or
 * three strokes, lights the whole screen with each, sprays sparks where it
 * lands, and leaves an afterimage and glowing text behind. After fx_stop
 * no new rain or lightning comes; the effect ends when the last drop has
 * fallen and the sky has cleared.
 *
 * Rain, splashes, sparks, the bolt, and the clouds are drawn on the dot
 * canvas, so they move in quarter rows and half columns. Nothing changes
 * the background of a cell except the flash: the background the terminal
 * shows by default is not known, and a guess at it would show as boxes.
 *
 * The clouds are a thin band of sparse grey dots: warped noise, so they
 * change shape as they drift with the wind. Light comes down through them
 * and each cell's cloud takes some away, so the tops of clusters are lighter
 * than their undersides; a bolt lights them from inside.
 *
 * A weather drives it through fx.h: the level is how hard it rains (at 0
 * only a few clouds gather, for lightning out of a dry sky), the wind slants the
 * rain its way with gusts on top, and fx_strike strikes. */
#include "fx_internal.h"
#include <math.h>
#include <stdlib.h>

#define DROPS 180
#define SPLASHES 320
#define BOLT_MAX 720
#define BUILD_S 2.5f
#define CLEAR_S 1.2f
#define AFTER_S 0.5f /* the bolt's afterimage */
#define SCORCH_S 1.6f /* how long struck text glows */
#define CLOUD_SEED 0xc10du

static const struct fx_rgb RAIN = {0x8a, 0xa4, 0xc8}, SKY = {0x05, 0x08, 0x12}, FLASH = {0xd8, 0xe4, 0xff},
                           BOLT = {0xf4, 0xf6, 0xff}, AFTER = {0x7a, 0x5c, 0xd8}, EMBER = {0xff, 0x9a, 0x3c},
                           BELLY = {0x5c, 0x62, 0x6e}, CREST = {0xa4, 0xac, 0xb8}; /* a cloud's underside, its top */

struct drop {
    float x, y, speed; /* in dots */
    uint8_t layer;      /* 0 far, 1 middle, 2 near */
    bool live;
};
struct splash {
    float x, y, vx, vy, life;
    bool spark;
};
struct seg {
    float x0, y0, x1, y1, level;
};

struct storm {
    struct fx_dots dots;
    struct drop drop[DROPS];
    struct splash splash[SPLASHES];
    struct seg bolt[BOLT_MAX];
    int nbolt;
    float bolt_at, next_bolt;  /* when the last bolt struck, when the next will */
    float hit_x, hit_y;        /* where it struck, in cells */
    float stopped_at;          /* when fx_stop was called; 0 while it runs */
    float wind;
    float drift;               /* how far the wind has moved the clouds, in cells */
    float bolt_x;              /* where the last bolt left the cloud, in cells */
    float *shade;              /* one per column: how much light is left as it comes down */
};

static float stroke(const struct storm *s, float t) {
    /* the strokes of one flash: on, off, on brighter, a flicker, then fading */
    float u = t - s->bolt_at;
    if (s->nbolt == 0 || u < 0.0f) return 0.0f;
    if (u < 0.05f) return 0.85f;
    if (u < 0.10f) return 0.15f;
    if (u < 0.17f) return 1.0f;
    if (u < 0.21f) return 0.3f;
    if (u < 0.26f) return 0.8f;
    return fmaxf(0.0f, 0.6f * (1.0f - (u - 0.26f) / 0.35f));
}

/* A jagged line from a to b: the midpoint moved sideways, again and again. */
static void zigzag(struct fx *f, struct storm *s, float x0, float y0, float x1, float y1, int depth, float level) {
    if (depth == 0 || s->nbolt >= BOLT_MAX - 1) {
        if (s->nbolt < BOLT_MAX) s->bolt[s->nbolt++] = (struct seg){x0, y0, x1, y1, level};
        return;
    }
    float len = hypotf(x1 - x0, y1 - y0);
    float mx = (x0 + x1) / 2.0f + fx_randr(f, -0.5f, 0.5f) * len * 0.45f, my = (y0 + y1) / 2.0f;
    zigzag(f, s, x0, y0, mx, my, depth - 1, level);
    zigzag(f, s, mx, my, x1, y1, depth - 1, level);
    if (depth >= 3 && level > 0.5f && fx_randf(f) < 0.35f) { /* a branch, fainter, off to one side */
        float dir = fx_randf(f) < 0.5f ? -1.0f : 1.0f;
        zigzag(f, s, mx, my, mx + dir * len * fx_randr(f, 0.4f, 0.8f), my + len * fx_randr(f, 0.4f, 0.7f), depth - 2,
               level * 0.55f);
    }
}

/* How many rows the clouds take at most. */
static float cloud_rows(const struct fx *f) {
    return fminf(fmaxf((float)f->rows * 0.2f, 2.0f), 8.0f);
}

static void strike(struct fx *f, struct storm *s) {
    float x0 = fx_randr(f, 0.15f, 0.85f) * (float)f->cols * 2.0f;
    float x1 = x0 + fx_randr(f, -0.25f, 0.25f) * (float)f->cols * 2.0f;
    float y1 = fx_randr(f, 0.55f, 0.95f) * (float)f->rows * 4.0f;
    s->nbolt = 0;
    zigzag(f, s, x0, cloud_rows(f) * fx_randr(f, 1.0f, 2.5f), x1, y1, 7, 1.0f); /* from inside the cloud */
    s->bolt_x = x0 / 2.0f;
    s->bolt_at = f->t;
    s->hit_x = x1 / 2.0f, s->hit_y = y1 / 4.0f;
    s->next_bolt = f->strikes_driven ? 1e9f : f->t + fx_randr(f, 3.0f, 6.5f);
    for (int k = 0, i = 0; k < 24 && i < SPLASHES; i++) { /* sparks thrown up from where it struck */
        if (s->splash[i].life > 0.0f) continue;
        float a = fx_randr(f, -FX_PI * 0.95f, -FX_PI * 0.05f), v = fx_randr(f, 0.6f, 2.2f);
        s->splash[i] = (struct splash){x1, y1, cosf(a) * v, sinf(a) * v, fx_randr(f, 0.4f, 0.9f), true};
        k++;
    }
}

static int storm_begin(struct fx *f, const struct backmux_snapshot *in) {
    (void)in;
    struct storm *s = f->st;
    s->next_bolt = fx_randr(f, 2.2f, 3.2f);
    s->shade = malloc((size_t)(f->cols > 0 ? f->cols : 1) * sizeof(float));
    if (!s->shade) return -1;
    return fx_dots_init(&s->dots, f->rows, f->cols);
}

static void storm_release(struct fx *f) {
    struct storm *s = f->st;
    fx_dots_free(&s->dots);
    free(s->shade);
    s->shade = NULL;
}

static void storm_end(struct fx *f) {
    ((struct storm *)f->st)->stopped_at = f->t;
    fx_set_phase(f, FX_ENDING);
}

static void splash_at(struct fx *f, struct storm *s, float x, float y) {
    for (int k = fx_randi(f, 2, 4), i = 0; k > 0 && i < SPLASHES; i++) {
        if (s->splash[i].life > 0.0f) continue;
        s->splash[i] = (struct splash){x, y - 1.0f, fx_randr(f, -0.6f, 0.6f) + s->wind * 0.2f, fx_randr(f, -0.9f, -0.35f),
                                       fx_randr(f, 0.15f, 0.35f), false};
        k--;
    }
}

static void rain_step(struct fx *f, struct storm *s, const struct backmux_snapshot *in, float density) {
    static const float speed[] = {0.9f, 1.6f, 2.6f}; /* dots per step, by layer */
    for (int i = 0; i < DROPS; i++) {
        struct drop *d = &s->drop[i];
        if (!d->live) {
            if (fx_randf(f) > density * 0.08f) continue;
            uint8_t layer = (uint8_t)(i % 3);
            *d = (struct drop){fx_randr(f, -10.0f, (float)f->cols * 2.0f + 10.0f), fx_randr(f, -12.0f, 0.0f),
                               speed[layer] * fx_randr(f, 0.85f, 1.15f), layer, true};
            continue;
        }
        d->y += d->speed;
        d->x += s->wind * d->speed * 0.45f;
        int col = (int)(d->x / 2.0f), row = (int)(d->y / 4.0f);
        if (row >= f->rows) {
            if (d->layer == 2) splash_at(f, s, d->x, (float)f->rows * 4.0f - 1.0f);
            d->live = false;
            continue;
        }
        const struct backmux_cell *c = fx_get(in, row, col);
        if (d->layer == 2 && c && fx_has_text(c) && ((int)(d->y) % 4) < (int)d->speed + 1 && fx_randf(f) < 0.6f) {
            splash_at(f, s, d->x, (float)row * 4.0f); /* it landed on the text's top */
            d->live = false;
        }
    }
    for (int i = 0; i < SPLASHES; i++) {
        struct splash *p = &s->splash[i];
        if (p->life <= 0.0f) continue;
        p->x += p->vx, p->y += p->vy;
        p->vy += p->spark ? 0.12f : 0.09f; /* gravity */
        p->life -= FX_STEP_S;
    }
}

static float cover(const struct fx *f, const struct storm *s) {
    /* Why: a dry sky that throws a bolt has a few clouds; a downpour a deck of them. */
    float up = fx_smoothstep(0.0f, BUILD_S, f->t) * (0.4f + 0.6f * f->level);
    return s->stopped_at > 0.0f ? up * (1.0f - fx_smoothstep(s->stopped_at, s->stopped_at + CLEAR_S, f->t)) : up;
}

static void storm_step(struct fx *f, const struct backmux_snapshot *in) {
    struct storm *s = f->st;
    if (in->rows != s->dots.rows || in->cols != s->dots.cols) {
        fx_dots_free(&s->dots);
        float *shade = realloc(s->shade, (size_t)(in->cols > 0 ? in->cols : 1) * sizeof(float));
        if (shade) s->shade = shade;
        if (!shade || fx_dots_init(&s->dots, in->rows, in->cols) != 0) fx_set_phase(f, FX_OFF);
        return;
    }
    float gust = (fx_noise3(0x77u, f->t * 0.35f, 0.0f, 0.0f) - 0.35f) * 1.4f;
    s->wind = f->wind_set ? f->wind * 1.3f + gust * 0.35f : gust;
    s->drift += s->wind * 0.03f; /* clouds go the way the rain slants, slower */
    float density = s->stopped_at > 0.0f ? 0.0f : fx_smoothstep(0.0f, BUILD_S, f->t) * f->level;
    rain_step(f, s, in, density);
    if (f->strikes_driven) s->next_bolt = 1e9f;
    if (!s->stopped_at && (f->t >= s->next_bolt || f->strikes > 0)) {
        if (f->strikes > 0) f->strikes--;
        strike(f, s);
    }
    if (s->stopped_at > 0.0f && f->t > s->stopped_at + CLEAR_S) {
        bool any = false;
        for (int i = 0; i < DROPS && !any; i++) any = s->drop[i].live;
        for (int i = 0; i < SPLASHES && !any; i++) any = s->splash[i].life > 0.0f;
        if (!any) fx_set_phase(f, FX_OFF);
    }
}

/* The clouds, as dots. Each column's light starts full above the screen and
 * each cell of cloud it passes takes some away: a cheap volume. */
static void clouds(const struct fx *f, struct storm *s, float cov, float flash) {
    if (cov <= 0.0f) return;
    int band = (int)ceilf(cloud_rows(f));
    float z = f->t * 0.05f, shift = floorf(s->drift * 2.0f);
    for (int c = 0; c < f->cols; c++) s->shade[c] = 1.0f;
    for (int r = 0; r < band && r < f->rows; r++) {
        float depth = ((float)r + 0.5f) / cloud_rows(f);
        float edge = 0.38f + 0.32f * depth + 0.3f * (1.0f - cov); /* thinner lower down and in a light storm */
        struct fx_noise_run warp_run = {0}, run = {0};
        for (int c = 0; c < f->cols; c++) {
            float wx = ((float)c - s->drift) * 0.06f, wy = (float)r * 0.3f;
            float warp = fx_fbm3_run(&warp_run, CLOUD_SEED + 7u, wx * 0.5f, wy * 0.5f, z, 2) - 0.5f;
            float n = fx_fbm3_run(&run, CLOUD_SEED, wx + warp * 1.8f, wy + warp * 0.6f, z, 3);
            float thick = fx_smoothstep(edge, edge + 0.2f, n);
            float light = s->shade[c];
            s->shade[c] *= 1.0f - 0.45f * thick;
            if (thick <= 0.0f) continue;
            /* a bolt lights the whole deck a little and the cloud it leaves a lot */
            float inside = flash * (0.35f + 0.65f * expf(-fabsf((float)c - s->bolt_x) / 12.0f));
            struct fx_rgb col = fx_lerp(fx_lerp(BELLY, CREST, light), FLASH, inside);
            float lv = 0.3f + 0.2f * light * thick + 0.45f * inside;
            for (int k = 0; k < 8; k++) { /* sparse dots, fixed to the cloud as it moves */
                int dx = k & 1, dy = k >> 1;
                uint32_t h = fx_hash3(CLOUD_SEED, c * 2 + dx - (int)shift, r * 4 + dy, 0);
                if ((float)(h >> 8) * (1.0f / 16777216.0f) < thick * 0.55f)
                    fx_dot(&s->dots, (float)(c * 2 + dx) + 0.5f, (float)(r * 4 + dy) + 0.5f, col, lv);
            }
        }
    }
}

static void storm_paint(struct fx *f, const struct backmux_snapshot *in, const struct backmux_snapshot *under,
                        struct backmux_snapshot *out) {
    (void)in, (void)under;
    struct storm *s = f->st;
    float cov = cover(f, s), flash = stroke(s, f->t), since = f->t - s->bolt_at;
    /* how much struck text still glows; 0 before the first bolt and when the glow has gone */
    float ember = s->nbolt && since > 0.1f ? 1.0f - fx_clamp01((since - 0.1f) / SCORCH_S) : 0.0f;
    /* Why: between bolts there is no flash and no glow, so how near a cell is
     * to the bolt changes nothing, and a storm is between bolts most of its time. */
    bool bolt = flash != 0.0f || ember > 0.0f;
    for (int r = 0; bolt && r < f->rows; r++)
        for (int c = 0; c < f->cols; c++) {
            struct backmux_cell *d = fx_at(out, r, c);
            float near = s->nbolt ? fx_clamp01(1.0f - hypotf((float)c - s->hit_x, ((float)r - s->hit_y) * FX_ASPECT) / 30.0f) : 0.0f;
            fx_light(f, d, FLASH, flash * (0.5f + 0.4f * near), flash * (0.14f + 0.16f * near));
            float glow = ember * near * near;
            if (glow > 0.0f && fx_has_text(d)) fx_tint(f, d, EMBER, 0.9f * glow, 0.0f); /* struck text glows */
        }
    fx_dots_clear(&s->dots);
    clouds(f, s, cov, flash);
    static const float level[] = {0.25f, 0.5f, 0.85f}, length[] = {1.5f, 3.0f, 5.5f};
    for (int i = 0; i < DROPS; i++) {
        const struct drop *d = &s->drop[i];
        if (!d->live) continue;
        float len = length[d->layer];
        fx_dot_line(&s->dots, d->x, d->y, d->x - s->wind * len * 0.45f, d->y - len, fx_lerp(SKY, RAIN, level[d->layer] + flash * 0.3f),
                    level[d->layer]);
    }
    for (int i = 0; i < SPLASHES; i++) {
        const struct splash *p = &s->splash[i];
        if (p->life > 0.0f) fx_dot(&s->dots, p->x, p->y, p->spark ? fx_lerp(EMBER, BOLT, p->life) : RAIN, fx_clamp01(p->life * 3.0f));
    }
    if (s->nbolt && since < 0.26f + 0.35f + AFTER_S) {
        bool lit = flash > 0.2f;
        float after = 1.0f - fx_clamp01((since - 0.26f) / (0.35f + AFTER_S));
        for (int i = 0; i < s->nbolt; i++) {
            const struct seg *g = &s->bolt[i];
            struct fx_rgb c = lit ? fx_lerp(AFTER, BOLT, flash) : AFTER;
            float lv = lit ? g->level * flash : g->level * after * 0.5f;
            fx_dot_line(&s->dots, g->x0, g->y0, g->x1, g->y1, c, lv);
        }
    }
    /* Why no glow: a lit cell behind each drop reads as a box, not as rain. */
    fx_dots_paint(f, &s->dots, out, 0.0f, 0.8f);
}

static bool storm_busy(const struct fx *f) {
    (void)f;
    return true; /* rain is always falling while it runs */
}

const struct fx_ops fx_storm_ops = {
    .name = "storm",
    .state_size = sizeof(struct storm),
    .cursor_shown = true,
    .begin = storm_begin,
    .end = storm_end,
    .step = storm_step,
    .paint = storm_paint,
    .busy = storm_busy,
    .release = storm_release,
};
