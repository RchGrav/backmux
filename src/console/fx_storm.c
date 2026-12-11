/* console/fx_storm.c - a thunderstorm over the frame.
 *
 * The sky darkens with multi-layer drifting clouds and rain builds over about
 * 2.5 s. Rain falls in three layers scaled to pane area: far drops small, dim,
 * and slow; near drops long, bright, and fast, all slanted by a gusting wind.
 * Near drops land on the first text in their way and splash. Every few seconds
 * lightning strikes between the cloud layers: a jagged, branching bolt from the
 * top of the screen that flickers through multiple strokes, locally illuminates
 * nearby clouds while foreground clouds partially occlude the bolt, sprays
 * sparks where it lands, and leaves an afterimage and glowing text behind.
 * After fx_stop no new rain or lightning comes; the effect ends when the last
 * drop has fallen and the sky has cleared.
 *
 * Rain, splashes, sparks, and the bolt are drawn on the dot canvas, so they
 * move in quarter rows and half columns. */
#include "fx_internal.h"
#include <math.h>
#include <stdlib.h>
#include <string.h>

#define STORM_REF_AREA 1920 /* 24 x 80 reference pane */
#define DROPS_REF 180
#define DROPS_MIN 12
#define DROPS_MAX 1200
#define SPLASHES_REF 320
#define SPLASHES_MIN 32
#define SPLASHES_MAX 2048
#define BOLT_MAX 720
#define BUILD_S 2.5f
#define CLEAR_S 1.2f
#define AFTER_S 0.5f  /* the bolt's afterimage */
#define SCORCH_S 1.6f /* how long struck text glows */

static const struct fx_rgb RAIN = {0x8a, 0xa4, 0xc8}, SKY = {0x05, 0x08, 0x12}, CLOUD_LIT = {0x7c, 0x9c, 0xd8},
                           BOLT = {0xf4, 0xf6, 0xff}, AFTER = {0x7a, 0x5c, 0xd8}, EMBER = {0xff, 0x9a, 0x3c};

struct drop {
    float x, y, speed; /* in dots */
    uint8_t layer;     /* 0 far, 1 middle, 2 near */
    bool live;
};
struct splash {
    float x, y, vx, vy, life;
    bool spark;
};

struct storm {
    struct fx_dots dots;
    struct drop *drop;
    struct splash *splash;
    int ndrops, nsplashes;
    struct fx_bolt_seg bolt[BOLT_MAX];
    int nbolt;
    float bolt_at, next_bolt; /* when the last bolt struck, when the next will */
    float hit_x, hit_y;       /* where it struck, in cells */
    float stopped_at;         /* when fx_stop was called (valid when stopping) */
    bool stopping;            /* true once fx_stop has been called */
    float wind;
    float cloud_drift;
};

static int clamp_int(int v, int lo, int hi) {
    return v < lo ? lo : v > hi ? hi : v;
}

static int storm_resize_pools(struct storm *s, int rows, int cols) {
    int64_t area = (int64_t)(rows > 0 ? rows : 1) * (int64_t)(cols > 0 ? cols : 1);
    int ndrops = clamp_int((int)((area * DROPS_REF + STORM_REF_AREA / 2) / STORM_REF_AREA), DROPS_MIN, DROPS_MAX);
    int nsplashes =
        clamp_int((int)((area * SPLASHES_REF + STORM_REF_AREA / 2) / STORM_REF_AREA), SPLASHES_MIN, SPLASHES_MAX);
    if (s->drop && s->splash && ndrops == s->ndrops && nsplashes == s->nsplashes) return 0;

    struct drop *nd = calloc((size_t)ndrops, sizeof(*nd));
    struct splash *ns = calloc((size_t)nsplashes, sizeof(*ns));
    if (!nd || !ns) {
        free(nd);
        free(ns);
        return -1;
    }
    if (s->drop) {
        int keep = s->ndrops < ndrops ? s->ndrops : ndrops;
        memcpy(nd, s->drop, (size_t)keep * sizeof(*nd));
        free(s->drop);
    }
    if (s->splash) {
        int keep = s->nsplashes < nsplashes ? s->nsplashes : nsplashes;
        memcpy(ns, s->splash, (size_t)keep * sizeof(*ns));
        free(s->splash);
    }
    s->drop = nd;
    s->splash = ns;
    s->ndrops = ndrops;
    s->nsplashes = nsplashes;
    return 0;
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
        if (s->nbolt < BOLT_MAX) s->bolt[s->nbolt++] = (struct fx_bolt_seg){x0, y0, x1, y1, level};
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

static void strike(struct fx *f, struct storm *s) {
    float x0 = fx_randr(f, 0.15f, 0.85f) * (float)f->cols * 2.0f;
    float x1 = x0 + fx_randr(f, -0.25f, 0.25f) * (float)f->cols * 2.0f;
    float y1 = fx_randr(f, 0.55f, 0.95f) * (float)f->rows * 4.0f;
    s->nbolt = 0;
    zigzag(f, s, x0, 0.0f, x1, y1, 7, 1.0f);
    s->bolt_at = f->t;
    s->hit_x = x1 / 2.0f, s->hit_y = y1 / 4.0f;
    s->next_bolt = f->t + fx_randr(f, 3.0f, 6.5f);
    for (int k = 0, i = 0; k < 24 && i < s->nsplashes; i++) { /* sparks thrown up from where it struck */
        if (s->splash[i].life > 0.0f) continue;
        float a = fx_randr(f, -FX_PI * 0.95f, -FX_PI * 0.05f), v = fx_randr(f, 0.6f, 2.2f);
        s->splash[i] = (struct splash){x1, y1, cosf(a) * v, sinf(a) * v, fx_randr(f, 0.4f, 0.9f), true};
        k++;
    }
}

static void storm_release(struct fx *f) {
    struct storm *s = f->st;
    fx_dots_free(&s->dots);
    free(s->drop);
    free(s->splash);
    s->drop = NULL;
    s->splash = NULL;
    s->ndrops = 0;
    s->nsplashes = 0;
}

static int storm_begin(struct fx *f, const struct backmux_snapshot *in) {
    (void)in;
    struct storm *s = f->st;
    s->next_bolt = fx_randr(f, 2.2f, 3.2f);
    if (fx_dots_init(&s->dots, f->rows, f->cols) != 0 || storm_resize_pools(s, f->rows, f->cols) != 0) {
        storm_release(f);
        return -1;
    }
    return 0;
}

static void storm_end(struct fx *f) {
    struct storm *s = f->st;
    s->stopping = true;
    s->stopped_at = f->t;
    fx_set_phase(f, FX_ENDING);
}

static void splash_at(struct fx *f, struct storm *s, float x, float y) {
    for (int k = fx_randi(f, 2, 4), i = 0; k > 0 && i < s->nsplashes; i++) {
        if (s->splash[i].life > 0.0f) continue;
        s->splash[i] = (struct splash){x, y - 1.0f, fx_randr(f, -0.6f, 0.6f) + s->wind * 0.2f, fx_randr(f, -0.9f, -0.35f),
                                       fx_randr(f, 0.15f, 0.35f), false};
        k--;
    }
}

static void rain_step(struct fx *f, struct storm *s, const struct backmux_snapshot *in, float density) {
    static const float speed[] = {0.9f, 1.6f, 2.6f}; /* dots per step, by layer */
    for (int i = 0; i < s->ndrops; i++) {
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
    for (int i = 0; i < s->nsplashes; i++) {
        struct splash *p = &s->splash[i];
        if (p->life <= 0.0f) continue;
        p->x += p->vx, p->y += p->vy;
        p->vy += p->spark ? 0.12f : 0.09f; /* gravity */
        p->life -= FX_STEP_S;
    }
}

static float darkness(const struct fx *f, const struct storm *s) {
    float up = fx_smoothstep(0.0f, BUILD_S, s->stopping ? s->stopped_at : f->t);
    return s->stopping ? up * (1.0f - fx_smoothstep(s->stopped_at, s->stopped_at + CLEAR_S, f->t)) : up;
}

static void storm_step(struct fx *f, const struct backmux_snapshot *in) {
    struct storm *s = f->st;
    if (in->rows != s->dots.rows || in->cols != s->dots.cols) {
        fx_dots_free(&s->dots);
        if (fx_dots_init(&s->dots, in->rows, in->cols) != 0 || storm_resize_pools(s, in->rows, in->cols) != 0) {
            fx_set_phase(f, FX_OFF);
            return;
        }
        return;
    }
    s->wind = (fx_noise3(0x77u, f->t * 0.35f, 0.0f, 0.0f) - 0.35f) * 1.4f;
    s->cloud_drift += (0.5f + s->wind * 0.6f) * FX_STEP_S;
    float density = s->stopping ? 0.0f : fx_smoothstep(0.0f, BUILD_S, f->t);
    rain_step(f, s, in, density);
    if (!s->stopping && f->t >= s->next_bolt) strike(f, s);
    if (s->stopping && f->t > s->stopped_at + CLEAR_S) {
        bool any = false;
        for (int i = 0; i < s->ndrops && !any; i++) any = s->drop[i].live;
        for (int i = 0; i < s->nsplashes && !any; i++) any = s->splash[i].life > 0.0f;
        if (!any) fx_set_phase(f, FX_OFF);
    }
}

static void storm_paint(struct fx *f, const struct backmux_snapshot *in, const struct backmux_snapshot *under,
                        struct backmux_snapshot *out) {
    (void)in, (void)under;
    struct storm *s = f->st;
    float dark = darkness(f, s), flash = stroke(s, f->t), since = f->t - s->bolt_at;
    float after = s->nbolt && since >= 0.0f && since < 0.26f + 0.35f + AFTER_S
                      ? 1.0f - fx_clamp01((since - 0.26f) / (0.35f + AFTER_S))
                      : 0.0f;
    float scorch = s->nbolt && since > 0.1f ? 1.0f - fx_clamp01((since - 0.1f) / SCORCH_S) : 0.0f;

    struct fx_storm_sky sky = {
        .drift = s->cloud_drift,
        .dark = dark,
        .flash = flash,
        .after = after,
        .scorch = scorch,
        .hit_x = s->hit_x,
        .hit_y = s->hit_y,
        .bolt = s->bolt,
        .nbolt = s->nbolt,
    };
    fx_storm_clouds_paint(f, &sky, out);

    fx_dots_clear(&s->dots);
    static const float level[] = {0.25f, 0.5f, 0.85f}, length[] = {1.5f, 3.0f, 5.5f};
    for (int i = 0; i < s->ndrops; i++) {
        const struct drop *d = &s->drop[i];
        if (!d->live) continue;
        float len = length[d->layer];
        fx_dot_line(&s->dots, d->x, d->y, d->x - s->wind * len * 0.45f, d->y - len,
                    fx_lerp(SKY, RAIN, level[d->layer] + flash * 0.3f), level[d->layer]);
    }
    for (int i = 0; i < s->nsplashes; i++) {
        const struct splash *p = &s->splash[i];
        if (p->life > 0.0f)
            fx_dot(&s->dots, p->x, p->y, p->spark ? fx_lerp(EMBER, BOLT, p->life) : RAIN, fx_clamp01(p->life * 3.0f));
    }
    if (s->nbolt && since >= 0.0f && since < 0.26f + 0.35f + AFTER_S) {
        bool lit = flash > 0.2f;
        for (int i = 0; i < s->nbolt; i++) {
            const struct fx_bolt_seg *g = &s->bolt[i];
            float occ = fx_storm_cloud_front(f, s->cloud_drift, (g->x0 + g->x1) * 0.25f, (g->y0 + g->y1) * 0.125f);
            float vis = 1.0f - 0.65f * occ;
            struct fx_rgb c = lit ? fx_lerp(CLOUD_LIT, fx_lerp(AFTER, BOLT, flash), vis) : AFTER;
            float lv = (lit ? g->level * flash : g->level * after * 0.5f) * vis;
            fx_dot_line(&s->dots, g->x0, g->y0, g->x1, g->y1, c, lv);
        }
    }
    fx_dots_paint(f, &s->dots, out, 0.35f, 0.8f);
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
