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
 * Rain, splashes, sparks, and the bolt are drawn on the dot canvas, so they
 * move in quarter rows and half columns, and leave the background of a cell
 * as it was: a guess at the terminal's default background would show as
 * boxes.
 *
 * The clouds are low-resolution pixels of background along the top, two
 * layers that drift with the wind at different speeds and change shape.
 * Unlit they are barely seen; a bolt lights them along its path out of
 * them, and between bolts light flickers inside them here and there. They
 * are drawn only when the host has given the terminal's own background
 * (fx_set_theme).
 *
 * A weather drives it through fx.h: the level is how hard it rains (at 0
 * only a few clouds gather, for lightning out of a dry sky), the wind slants the
 * rain its way with gusts on top, and fx_strike strikes. */
#include "fx_internal.h"
#include <math.h>
#include <stdlib.h>
#include <string.h>

#define DROPS 180
#define SPLASHES 320
#define BOLT_MAX 720
#define BUILD_S 2.5f
#define CLEAR_S 1.2f
#define AFTER_S 0.5f /* the bolt's afterimage */
#define SCORCH_S 1.6f /* how long struck text glows */
#define CLOUD_SEED 0xc10du
#define CLOUD_MAX 10 /* rows the clouds take at most */

static const struct fx_rgb RAIN = {0x8a, 0xa4, 0xc8}, SKY = {0x05, 0x08, 0x12}, FLASH = {0xd8, 0xe4, 0xff},
                           BOLT = {0xf4, 0xf6, 0xff}, AFTER = {0x7a, 0x5c, 0xd8}, EMBER = {0xff, 0x9a, 0x3c},
                           DUSK = {0x26, 0x2a, 0x36}, GLOW = {0x9c, 0xa4, 0xe0}; /* a cloud unlit, lit from inside */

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
    float stopped_at;          /* when fx_stop was called (valid when stopping) */
    bool stopping;             /* true once fx_stop has been called */
    float wind;
    float drift;               /* how far the wind has moved the clouds, in cells */
    /* The clouds are pixels of two columns by one row, about square. */
    int pw;                    /* cloud pixels across */
    float *glow;               /* one per cloud pixel: how near the last bolt passes it, 0 to 1 */
    float *front;              /* one per cloud pixel: how thick the near layer is this frame */
    float pulse_at, next_pulse, pulse_x, pulse_y; /* a flicker inside the cloud, with no bolt; in cloud pixels */
};

/* The flicker of light inside a cloud: on, off, on brighter, then fading. */
static float flicker(float u) {
    if (u < 0.0f) return 0.0f;
    if (u < 0.06f) return 0.5f;
    if (u < 0.10f) return 0.1f;
    if (u < 0.16f) return 0.8f;
    return fmaxf(0.0f, 0.8f * (1.0f - (u - 0.16f) / 0.3f));
}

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
    return fminf(fmaxf((float)f->rows * 0.3f, 2.0f), (float)CLOUD_MAX);
}

static int cloud_alloc(struct storm *s, int cols) {
    s->pw = cols > 1 ? (cols + 1) / 2 : 1;
    size_t n = (size_t)s->pw * CLOUD_MAX * sizeof(float);
    float *g = realloc(s->glow, n);
    if (g) s->glow = g;
    float *fr = realloc(s->front, n);
    if (fr) s->front = fr;
    if (!g || !fr) return -1;
    memset(s->glow, 0, n);
    memset(s->front, 0, n);
    return 0;
}

/* The distance from (x, y) to a segment of the bolt. */
static float seg_dist(float x, float y, const struct seg *g) {
    float dx = g->x1 - g->x0, dy = g->y1 - g->y0, l2 = dx * dx + dy * dy;
    float u = l2 > 0.0f ? fx_clamp01(((x - g->x0) * dx + (y - g->y0) * dy) / l2) : 0.0f;
    return hypotf(x - (g->x0 + u * dx), y - (g->y0 + u * dy));
}

/* How near the bolt passes each cloud pixel, once a strike. Why once: the
 * bolt does not move while it lights the cloud, and the pixels are many. */
static void light_map(const struct fx *f, struct storm *s) {
    int ph = (int)ceilf(cloud_rows(f));
    float reach = (float)ph * 4.0f + 8.0f; /* in dots: the bolt below the clouds lights none of them */
    for (int py = 0; py < ph; py++)
        for (int px = 0; px < s->pw; px++) {
            float cx = (float)px * 4.0f + 2.0f, cy = (float)py * 4.0f + 2.0f, best = 0.0f;
            for (int i = 0; i < s->nbolt; i++) {
                const struct seg *g = &s->bolt[i];
                if (fminf(g->y0, g->y1) > reach) continue;
                float v = g->level * expf(-seg_dist(cx, cy, g) / 12.0f); /* 3 pixels to fall to a third */
                if (v > best) best = v;
            }
            s->glow[(size_t)py * s->pw + px] = best;
        }
}

/* How thick the near cloud is at a dot: 0 where there is none. */
static float front_at(const struct fx *f, const struct storm *s, float x, float y) {
    int px = (int)(x / 4.0f), py = (int)(y / 4.0f);
    if (x < 0.0f || y < 0.0f || px >= s->pw || (float)py >= ceilf(cloud_rows(f))) return 0.0f;
    return s->front[(size_t)py * s->pw + px];
}

static void strike(struct fx *f, struct storm *s) {
    float x0 = fx_randr(f, 0.15f, 0.85f) * (float)f->cols * 2.0f;
    float x1 = x0 + fx_randr(f, -0.25f, 0.25f) * (float)f->cols * 2.0f;
    float y1 = fx_randr(f, 0.55f, 0.95f) * (float)f->rows * 4.0f;
    s->nbolt = 0;
    zigzag(f, s, x0, cloud_rows(f) * 4.0f * fx_randr(f, 0.3f, 0.6f), x1, y1, 7, 1.0f); /* from inside the cloud */
    light_map(f, s);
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
    s->next_pulse = fx_randr(f, 1.0f, 2.5f);
    s->pulse_at = -10.0f;
    if (cloud_alloc(s, f->cols) != 0) return -1;
    return fx_dots_init(&s->dots, f->rows, f->cols);
}

static void storm_release(struct fx *f) {
    struct storm *s = f->st;
    fx_dots_free(&s->dots);
    free(s->glow);
    free(s->front);
    s->glow = s->front = NULL;
}

static void storm_end(struct fx *f) {
    struct storm *s = f->st;
    s->stopping = true;
    s->stopped_at = f->t;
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
    float up = fx_smoothstep(0.0f, BUILD_S, s->stopping ? s->stopped_at : f->t) * (0.4f + 0.6f * f->level);
    return s->stopping ? up * (1.0f - fx_smoothstep(s->stopped_at, s->stopped_at + CLEAR_S, f->t)) : up;
}

static void storm_step(struct fx *f, const struct backmux_snapshot *in) {
    struct storm *s = f->st;
    if (in->rows != s->dots.rows || in->cols != s->dots.cols) {
        fx_dots_free(&s->dots);
        s->nbolt = 0; /* its light map was for the old size */
        if (cloud_alloc(s, in->cols) != 0 || fx_dots_init(&s->dots, in->rows, in->cols) != 0) fx_set_phase(f, FX_OFF);
        return;
    }
    float gust = (fx_noise3(0x77u, f->t * 0.35f, 0.0f, 0.0f) - 0.35f) * 1.4f;
    s->wind = f->wind_set ? f->wind * 1.3f + gust * 0.35f : gust;
    s->drift += s->wind * 0.03f; /* clouds go the way the rain slants, slower */
    float density = s->stopping ? 0.0f : fx_smoothstep(0.0f, BUILD_S, f->t) * f->level;
    rain_step(f, s, in, density);
    if (f->strikes_driven) s->next_bolt = 1e9f;
    if (!s->stopping && (f->t >= s->next_bolt || f->strikes > 0)) {
        if (f->strikes > 0) f->strikes--;
        strike(f, s);
    }
    if (!s->stopping && f->t >= s->next_pulse) { /* light moving inside the cloud between bolts */
        s->pulse_at = f->t;
        s->pulse_x = fx_randr(f, 0.0f, (float)s->pw);
        s->pulse_y = fx_randr(f, 0.0f, cloud_rows(f) * 0.7f);
        s->next_pulse = f->t + fx_randr(f, 1.2f, 4.5f) / (0.5f + f->level);
    }
    if (s->stopping && f->t > s->stopped_at + CLEAR_S) {
        bool any = false;
        for (int i = 0; i < DROPS && !any; i++) any = s->drop[i].live;
        for (int i = 0; i < SPLASHES && !any; i++) any = s->splash[i].life > 0.0f;
        if (!any) fx_set_phase(f, FX_OFF);
    }
}

/* The clouds: two layers of pixels shading the background along the top,
 * dark and barely there until light inside them shows them. The far layer
 * is a deck lit where the light is; the near one, in clumps and drifting
 * faster, stands between: lit from behind, it shows dark with bright
 * edges, and that gives the clouds their depth. Why only with the
 * terminal's colors known: the shade is mixed into the default background,
 * and mixed into a guess its edges show as boxes. */
static void clouds(const struct fx *f, struct storm *s, struct backmux_snapshot *out, float cov, float flash) {
    int ph = (int)ceilf(cloud_rows(f));
    memset(s->front, 0, (size_t)s->pw * CLOUD_MAX * sizeof(float));
    if (cov <= 0.0f || !f->theme_known) return;
    float z = f->t * 0.04f, pulse = 0.7f * flicker(f->t - s->pulse_at);
    for (int py = 0; py < ph; py++) {
        float depth = ((float)py + 0.5f) / cloud_rows(f), thin = 0.25f * (1.0f - cov);
        struct fx_noise_run far_run = {0}, near_run = {0}, warp_run = {0};
        for (int px = 0; px < s->pw; px++) {
            float bx = ((float)px - s->drift * 0.25f) * 0.09f, nx = ((float)px - s->drift * 0.5f) * 0.14f;
            float back = fx_smoothstep(0.3f + 0.3f * depth + thin, 0.6f + 0.3f * depth + thin,
                                       fx_fbm3_run(&far_run, CLOUD_SEED, bx, (float)py * 0.09f, z, 3));
            float warp = fx_fbm3_run(&warp_run, CLOUD_SEED + 7u, nx * 0.5f, (float)py * 0.07f, z, 2) - 0.5f;
            float near = fx_smoothstep(0.45f + 0.35f * depth + thin, 0.65f + 0.35f * depth + thin,
                                       fx_fbm3_run(&near_run, CLOUD_SEED + 1u, nx + warp * 1.5f, (float)py * 0.14f + warp * 0.5f,
                                                   z * 1.3f, 3));
            back *= cov, near *= cov;
            size_t i = (size_t)py * s->pw + px;
            s->front[i] = near;
            float light = flash * (0.12f + 1.5f * s->glow[i]);
            if (pulse > 0.0f) light += pulse * expf(-hypotf((float)px - s->pulse_x, (float)py - s->pulse_y) / 2.5f);
            float shown = 0.0f;
            if (light > 0.0f) {
                float grain = fx_noise3(CLOUD_SEED + 3u, (float)px * 0.45f, (float)py * 0.45f, z * 2.0f);
                float far_lit = back * light * (0.6f + 0.4f * grain);
                float near_lit = near * light * 0.3f + light * near * (1.0f - near) * 2.0f; /* lit from behind */
                shown = fminf(far_lit * (1.0f - 0.85f * near) + near_lit, 1.0f);
            }
            float unlit = 0.12f * back + 0.3f * near;
            for (int c = px * 2; c < px * 2 + 2 && c < f->cols; c++) {
                struct backmux_cell *d = fx_at(out, py, c);
                fx_tint(f, d, DUSK, 0.0f, unlit);
                fx_light(f, d, GLOW, 0.0f, 0.9f * shown);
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
            fx_light(f, d, FLASH, flash * (0.5f + 0.4f * near), flash * (0.09f + 0.13f * near));
            float glow = ember * near * near;
            if (glow > 0.0f && fx_has_text(d)) fx_tint(f, d, EMBER, 0.9f * glow, 0.0f); /* struck text glows */
        }
    clouds(f, s, out, cov, flash);
    fx_dots_clear(&s->dots);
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
            lv *= 1.0f - 0.85f * front_at(f, s, (g->x0 + g->x1) / 2.0f, (g->y0 + g->y1) / 2.0f); /* in the near cloud */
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
