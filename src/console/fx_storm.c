/* console/fx_storm.c - a thunderstorm over the frame.
 *
 * The nearest of three rain layers can splash against text, reversed
 * cells, water or the pane floor. Each splash adds water once, regardless
 * of how many particles it emits. Lightning sparks share the particle
 * buffer but contribute no water. The cloud layers drift at different
 * speeds. A strike can cross the clouds or descend through the pane. */
#include "fx_internal.h"
#include "backmux_weather.h"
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
    struct bm_pool *pool;
    uint8_t *solid;
    struct bm_water water;
    struct ripple rings;
    unsigned wave_step;
    bool sheet;
    float surge, target, next_band, strength;
    struct drop drop[DROPS];
    struct splash splash[SPLASHES];
    struct seg bolt[BOLT_MAX];
    int nbolt;
    float bolt_at, next_bolt;  /* when the last bolt struck, when the next will */
    float stopped_at;          /* when fx_stop was called (valid when stopping) */
    bool stopping;             /* true once fx_stop has been called */
    float wind;
    float drift;               /* how far the wind has moved the clouds, in cells */
    /* The clouds are pixels of two columns by one row, about square. */
    int pw;                    /* cloud pixels across */
    float *glow;               /* one per cloud pixel: how near the last bolt passes it, 0 to 1 */
    struct fx_cloud *layers;   /* cloud opacity for bolts and stars */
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
    float offset = fx_randr(f, -0.225f, 0.225f);
    float mx = (x0 + x1) * 0.5f + offset * (y1 - y0);
    float my = (y0 + y1) * 0.5f - offset * (x1 - x0);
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

static int cloud_alloc(struct storm *s, int rows, int cols) {
    s->pw = cols > 1 ? (cols + 1) / 2 : 1;
    size_t n = (size_t)s->pw * CLOUD_MAX * sizeof(*s->layers);
    uint8_t *solid = realloc(s->solid, (size_t)rows * cols);
    if (!solid) return -1;
    s->solid = solid;
    s->water = (struct bm_water){0};
    size_t sky = (size_t)s->pw * rows * sizeof(float);
    float *g = realloc(s->glow, sky);
    if (g) s->glow = g;
    struct fx_cloud *fr = realloc(s->layers, n);
    if (fr) s->layers = fr;
    if (!g || !fr) return -1;
    memset(s->glow, 0, sky);
    memset(s->layers, 0, n);
    return 0;
}

/* Rasterize once per strike. Two sweeps spread light from the channel
 * across the air without testing each pixel against every segment. */
static void light_map(const struct fx *f, struct storm *s) {
    int w = s->pw, h = f->rows;
    memset(s->glow, 0, (size_t)w * h * sizeof(float));
    for (int i = 0; i < s->nbolt; i++) {
        const struct seg *g = &s->bolt[i];
        float dx = g->x1 - g->x0, dy = g->y1 - g->y0;
        int n = 1 + (int)(fmaxf(fabsf(dx), fabsf(dy)) * 0.5f);
        for (int k = 0; k <= n; k++) {
            float u = (float)k / n;
            int x = fx_floor((g->x0 + u * dx) * 0.25f), y = fx_floor((g->y0 + u * dy) * 0.25f);
            if (x >= 0 && x < w && y >= 0 && y < h) {
                float *v = &s->glow[(size_t)y * w + x];
                *v = fx_max(*v, g->level);
            }
        }
    }
    for (int pass = 0; pass < 2; pass++) {
        int d = pass ? -1 : 1;
        for (int y = pass ? h - 1 : 0; y >= 0 && y < h; y += d)
            for (int x = pass ? w - 1 : 0; x >= 0 && x < w; x += d) {
                float *v = &s->glow[(size_t)y * w + x];
                if (x != (pass ? w - 1 : 0)) *v = fx_max(*v, v[-d] * 0.83f);
                if (y != (pass ? h - 1 : 0)) *v = fx_max(*v, v[-d*w] * 0.83f);
            }
    }
}

/* How thick the near cloud is at a dot: 0 where there is none. */
static float front_at(const struct fx *f, const struct storm *s, float x, float y) {
    int px = (int)(x / 4.0f), py = (int)(y / 4.0f);
    if (x < 0.0f || y < 0.0f || px >= s->pw || (float)py >= ceilf(cloud_rows(f))) return 0.0f;
    return s->layers[(size_t)py * s->pw + px].front;
}

static void strike(struct fx *f, struct storm *s) {
    float x0 = fx_randr(f, 0.15f, 0.85f) * (float)f->cols * 2.0f;
    float x1 = x0 + fx_randr(f, -0.25f, 0.25f) * (float)f->cols * 2.0f;
    float y1 = fx_randr(f, 0.55f, 0.95f) * (float)f->rows * 4.0f;
    s->sheet = fx_randf(f) < 0.29f;
    s->strength = fx_randr(f, 0.66f, 1.0f);
    if (s->sheet) {
        x1 = x0 < f->cols ? f->cols * 1.9f : f->cols * 0.1f;
        y1 = cloud_rows(f) * 2.4f;
    }
    int x = fx_floor(x1);
    if (!s->sheet && s->water.depth && x >= 0 && x < f->cols * 2) {
        for (int y = 0; y < f->rows && y * 4 < y1; y++) {
            size_t i = (size_t)y * f->cols * 2 + x;
            if (s->water.cover[i / 2] < 32) continue;
            y1 = fminf(y1, y * 4 + (s->solid[i / 2] ? 0 : 4 - s->water.depth[i]));
            break;
        }
    }
    s->nbolt = 0;
    zigzag(f, s, x0, cloud_rows(f) * 4.0f * fx_randr(f, 0.3f, 0.6f), x1, y1, 7, 1.0f); /* from inside the cloud */
    if (s->sheet) {
        for (int i = 0; i < s->nbolt; i++) {
            struct seg *g = &s->bolt[i];
            g->y0 = fminf(cloud_rows(f)*4, g->y0 + 5*sinf(g->x0*0.09f));
            g->y1 = fminf(cloud_rows(f)*4, g->y1 + 5*sinf(g->x1*0.09f));
        }
    }
    light_map(f, s);
    s->bolt_at = f->t;
    s->next_bolt = f->strikes_driven ? 1e9f : f->t + fx_randr(f, 3.0f, 6.5f) / (0.65f + 0.35f * s->surge);
    if (s->sheet) return;
    for (int k = 0, i = 0; k < 24 && i < SPLASHES; i++) { /* sparks thrown up from where it struck */
        if (s->splash[i].life > 0.0f) continue;
        float a = fx_randr(f, -FX_PI * 0.95f, -FX_PI * 0.05f), v = fx_randr(f, 0.6f, 2.2f);
        s->splash[i] = (struct splash){x1, y1, cosf(a) * v, sinf(a) * v, fx_randr(f, 0.4f, 0.9f), true};
        k++;
    }
}

static void storm_release(struct fx *f);

static int storm_begin(struct fx *f, const struct backmux_snapshot *in) {
    (void)in;
    struct storm *s = f->st;
    s->next_bolt = fx_randr(f, 2.2f, 3.2f);
    s->next_pulse = fx_randr(f, 1.0f, 2.5f);
    s->pulse_at = -10.0f;
    s->pool = bm_pool_create();
    s->surge = s->target = 1.0f;
    s->next_band = 6;
    if (cloud_alloc(s, f->rows, f->cols) || fx_dots_init(&s->dots, f->rows, f->cols)) {
        storm_release(f);
        return -1;
    }
    return 0;
}

static void storm_release(struct fx *f) {
    struct storm *s = f->st;
    fx_dots_free(&s->dots);
    fx_rings_free(&s->rings);
    bm_pool_free(s->pool);
    free(s->solid);
    free(s->glow);
    free(s->layers);
    s->glow = NULL;
    s->layers = NULL;
}

static void storm_end(struct fx *f) {
    struct storm *s = f->st;
    s->stopping = true;
    s->stopped_at = f->t;
    fx_set_phase(f, FX_ENDING);
}

static bool splash_at(struct fx *f, struct storm *s, float x, float y) {
    bool emitted = false;
    for (int k = fx_randi(f, 2, 4), i = 0; k > 0 && i < SPLASHES; i++) {
        if (s->splash[i].life > 0.0f) continue;
        s->splash[i] = (struct splash){x, y - 1.0f, fx_randr(f, -0.6f, 0.6f) + s->wind * 0.2f, fx_randr(f, -0.9f, -0.35f),
                                       fx_randr(f, 0.15f, 0.35f), false};
        emitted = true;
        k--;
    }
    return emitted;
}

static void obstacles(struct fx *f, struct storm *s, const struct backmux_snapshot *in) {
    for (size_t i = 0; i < (size_t)f->rows * f->cols; i++) {
        const struct backmux_cell *c = &in->cells[i];
        s->solid[i] = fx_has_text(c) || !c->width || (c->attrs & BACKMUX_ATTR_REVERSE);
    }
}

/* A divider can move between steps. Reflow the pool on the first frame
 * of the new size without advancing the falling drops. */
static bool resize_storm(struct fx *f, struct storm *s, const struct backmux_snapshot *in) {
    fx_dots_free(&s->dots);
    s->nbolt = 0;
    f->outlet = (struct bm_outlet){0};
    if (cloud_alloc(s, in->rows, in->cols) || fx_dots_init(&s->dots, in->rows, in->cols)) {
        fx_set_phase(f, FX_OFF);
        return false;
    }
    obstacles(f, s, in);
    s->water = bm_pool_step(s->pool, f->rows, f->cols, s->solid);
    return true;
}

static void rain_step(struct fx *f, struct storm *s, const struct backmux_snapshot *in, float density) {
    obstacles(f, s, in);
    if (f->outlet.left) {
        if (f->borders)
            for (int i = 0; i < f->cols * f->rows; i++)
                if (f->borders[i]) s->solid[i] = 2;
        int r0 = f->rows - 1;
        for (int c = f->outlet.left; r0 >= 0 && c < f->outlet.left + BM_DRAIN_WIDTH && c < f->cols; c++)
            if (!f->borders || !f->borders[(size_t)r0 * f->cols + c]) s->solid[(size_t)r0 * f->cols + c] = 0;
        f->outlet = bm_pool_discharge(s->pool, s->solid, f->outlet);
        if (f->borders) obstacles(f, s, in);
        for (int c = f->outlet.left; r0 >= 0 && c < f->outlet.left + BM_DRAIN_WIDTH && c < f->cols; c++)
            if (!f->borders || !f->borders[(size_t)r0 * f->cols + c]) s->solid[(size_t)r0 * f->cols + c] = 0;
    }
    if (f->line_count) bm_pool_dividers(s->pool, s->solid, f->cols, f->rows, f->lines, f->line_count);
    struct { int x, row; } hits[DROPS];
    int count = 0;
    static const float speed[] = {0.9f, 1.6f, 2.6f}; /* dots per step, by layer */
    for (int i = 0; i < DROPS; i++) {
        struct drop *d = &s->drop[i];
        if (!d->live) {
            if (fx_randf(f) >= density * 0.08f) continue;
            uint8_t layer = (uint8_t)(i % 3);
            *d = (struct drop){fx_randr(f, -10.0f, (float)f->cols * 2.0f + 10.0f), fx_randr(f, -12.0f, 0.0f),
                               speed[layer] * fx_randr(f, 0.85f, 1.15f), layer, true};
            continue;
        }
        d->y += d->speed;
        d->x += s->wind * d->speed * 0.45f;
        int x = fx_floor(d->x), row = fx_floor(d->y / 4);
        if (row < 0 || x < 0 || x >= f->cols*2) {
            if (row >= f->rows) d->live = false;
            continue;
        }
        if (d->layer != 2) {
            if (row >= f->rows || (s->water.cover && s->water.cover[(size_t)row * f->cols + x / 2] >= 128))
                d->live = false;
            continue;
        }
        int floor = row;
        float surface = row * 4;
        if (row < f->rows && !s->solid[(size_t)row*f->cols + x/2]) {
            float depth = s->water.depth ? s->water.depth[(size_t)row*f->cols*2+x] : 0;
            surface += 4 - depth;
            if (d->y < surface) continue;
            floor++;
        } else if (row < f->rows && (d->y - d->speed >= surface || fx_randf(f) >= 0.60f)) {
            continue;
        }
        bool splashed = splash_at(f, s, d->x, surface);
        d->live = false;
        if (splashed && floor > 0 && !s->stopping) {
            hits[count].x = x;
            hits[count++].row = floor-1;
        }
    }
    if (s->water.depth) {
        float volume = fminf(5, f->cols / 220.0f * fx_max(0.85f, f->rows / 18.0f));
        if (f->weather) volume *= 0.35f + 0.65f * f->level;
        for (int k = 0; k < count; k++) bm_pool_add(s->pool, hits[k].row, hits[k].x, volume);
    }
    s->water = bm_pool_step(s->pool, f->rows, f->cols, s->solid);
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
    float up = fx_smoothstep(0.0f, BUILD_S, s->stopping ? s->stopped_at : f->t) * (0.4f + 0.6f * f->level * fx_clamp01(s->surge));
    return s->stopping ? up * (1.0f - fx_smoothstep(s->stopped_at, s->stopped_at + CLEAR_S, f->t)) : up;
}

static void storm_key(struct fx *f, int row, int col) {
    struct storm *s = f->st;
    if (row < 0 || col < 0 || row >= f->rows || col >= f->cols) return;
    if (!s->water.cover || s->water.cover[(size_t)row * f->cols + col] < 128) return;
    fx_rings_key(&s->rings, f, row, col, 1);
}

static void storm_step(struct fx *f, const struct backmux_snapshot *in) {
    struct storm *s = f->st;
    if (s->rings.now && (s->rings.h != 2 * f->rows || s->rings.w != f->cols)) fx_rings_free(&s->rings);
    if (s->rings.moving && (++s->wave_step % 4)) fx_rings_step(&s->rings, 1);
    if ((in->rows != s->dots.rows || in->cols != s->dots.cols) && !resize_storm(f, s, in)) return;
    float gust = (fx_noise3(0x77u, f->t * 0.35f, 0.0f, 0.0f) - 0.35f) * 1.4f;
    gust *= 0.55f + 0.45f * s->surge;
    s->wind = f->wind_set ? f->wind * (1.3f + gust * 0.35f) : gust;
    s->drift += s->wind * 0.03f; /* clouds go the way the rain slants, slower */
    float density = s->stopping ? 0.0f : fx_smoothstep(0.0f, BUILD_S, f->t) * f->level;
    if (f->t >= s->next_band) {
        s->target = fx_randf(f) < 0.35f ? fx_randr(f, 0.04f, 0.22f) : fx_randr(f, 0.45f, 1.45f);
        if (f->weather) s->target = fx_randr(f, 0.9f, 1.1f);
        s->next_band = f->t + fx_randr(f, 4, 13);
    }
    s->surge += 0.012f * (s->target - s->surge);
    rain_step(f, s, in, density * s->surge);
    if (f->strikes_driven) s->next_bolt = 1e9f;
    else if (s->next_bolt == 1e9f) s->next_bolt = f->t + 2;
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
 * edges. Stipple the clouds when the terminal background is unknown. */
static void clouds(const struct fx *f, struct storm *s, struct backmux_snapshot *out, float cov, float flash) {
    int ph = (int)fminf(f->rows, ceilf(cloud_rows(f)));
    memset(s->layers, 0, (size_t)s->pw * CLOUD_MAX * sizeof(*s->layers));
    if (cov <= 0.0f) return;
    float z = f->t * 0.04f, pulse = 0.7f * flicker(f->t - s->pulse_at);
    for (int py = 0; py < ph; py++) {
        float depth = ((float)py + 0.5f) / cloud_rows(f);
        struct fx_cloud_row row = {0};
        for (int px = 0; px < s->pw; px++) {
            struct fx_cloud layer = fx_cloud_sample(&row, px, py, depth, cov, s->drift, z);
            float back = layer.back, near = layer.front;
            size_t i = (size_t)py * s->pw + px;
            s->layers[i] = layer;
            float light = flash * (0.22f + 1.8f * s->glow[i]);
            if (pulse > 0.0f) light += pulse * expf(-hypotf((float)px - s->pulse_x, (float)py - s->pulse_y) / 5.0f);
            float shown = 0.0f;
            if (light > 0.0f) {
                float grain = fx_noise3(CLOUD_SEED + 3u, (float)px * 0.45f, (float)py * 0.45f, z * 2.0f);
                float far_lit = back * light * (0.6f + 0.4f * grain);
                float near_lit = near * light * 0.3f + light * near * (1.0f - near) * 2.0f; /* lit from behind */
                shown = fminf(far_lit * (1.0f - 0.85f * near) + near_lit, 1.0f);
            }
            float unlit = 0.20f * back + 0.48f * near;
            if (!f->theme_known) {
                // Use faint stippling where a guessed background would leave rectangles.
                uint32_t grain = fx_hash3(CLOUD_SEED, px, py, 0);
                float shade = unlit + 0.85f * shown;
                if (shade > 0.15f) {
                    for (int k = 0; k < 4; k++, grain >>= 8)
                        if ((grain & 255) < shade * 185)
                            fx_dot(&s->dots, px*4 + k, py*4 + ((grain>>6)&3), fx_lerp(DUSK, GLOW, shade), 0.25f);
                }
                /* During a flash the air already has a resolved background.
                 * Light the cloud edges and keep their cores in shadow. */
                if (flash <= 0) continue;
                unlit *= flash;
                shown *= fx_clamp01(flash * 2);
            }
            for (int c = px * 2; c < px * 2 + 2 && c < f->cols; c++) {
                struct backmux_cell *d = fx_at(out, py, c);
                fx_tint(f, d, DUSK, 0.0f, unlit);
                fx_light(f, d, GLOW, 0.0f, 0.72f * shown);
            }
        }
    }
}

static void storm_paint(struct fx *f, const struct backmux_snapshot *in, const struct backmux_snapshot *under,
                        struct backmux_snapshot *out) {
    (void)under;
    struct storm *s = f->st;
    float fade = s->stopping ? 1 - fx_smoothstep(0, CLEAR_S, f->t - s->stopped_at) : 1;
    if ((in->rows != s->dots.rows || in->cols != s->dots.cols) && !resize_storm(f, s, in)) return;
    float cov = cover(f, s), flash = stroke(s, f->t) * s->strength, since = f->t - s->bolt_at;
    /* how much struck text still glows; 0 before the first bolt and when the glow has gone */
    float ember = !s->sheet && s->nbolt && since > 0.1f ? 1.0f - fx_clamp01((since - 0.1f) / SCORCH_S) : 0.0f;
    /* Why: between bolts there is no flash and no glow, so how near a cell is
     * to the bolt changes nothing, and a storm is between bolts most of its time. */
    bool bolt = flash != 0.0f || ember > 0.0f;
    for (int r = 0; bolt && r < f->rows; r++)
        for (int c = 0; c < f->cols; c++) {
            struct backmux_cell *d = fx_at(out, r, c);
            if (s->water.cover && s->water.cover[(size_t)r * f->cols + c] == 255) continue;
            float near = s->glow[(size_t)r*s->pw+c/2];
            float air = flash * (0.055f + 0.36f * near);
            if (flash > 0 && !f->theme_known && (d->flags & BACKMUX_CELL_BG_DEFAULT)) {
                fx_set_bg(d, fx_lerp(f->theme_bg, FLASH, air));
                air = 0;
            }
            fx_light(f, d, FLASH, flash * (0.5f + 0.4f * near), air);
            float glow = ember * near * near;
            if (glow > 0.0f && fx_has_text(d)) fx_tint(f, d, EMBER, 0.9f * glow, 0.0f); /* struck text glows */
        }
    fx_dots_clear(&s->dots);
    clouds(f, s, out, f->weather && !f->level ? 0 : cov, flash);
    static const float level[] = {0.25f, 0.5f, 0.85f}, length[] = {1.5f, 3.0f, 5.5f};
    for (int i = 0; i < DROPS; i++) {
        const struct drop *d = &s->drop[i];
        if (!d->live) continue;
        float len = length[d->layer] * (0.52f + 0.48f * s->surge);
        if (f->weather) len *= 0.45f + 0.9f * f->level;
        bool ice = f->sky.air == BM_ICE || f->sky.air == BM_SLEET;
        if (ice) len *= 0.4f;
        fx_dot_line(&s->dots, d->x, d->y, d->x - s->wind * len * 0.45f, d->y - len, fx_lerp(SKY, ice ? BOLT : RAIN, level[d->layer] + flash * 0.3f),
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
    fx_water_paint(f, &s->water, &s->dots, out, s->glow, flash, fade);
    fx_rings_paint(f, &s->rings, in, out, s->water.cover, fade);
    /* Why no glow: a lit cell behind each drop reads as a box, not as rain. */
    for (size_t i = 0; i < (size_t)f->rows*f->cols; i++)
        if (in->cells[i].attrs & BACKMUX_ATTR_REVERSE) s->dots.bits[i] = 0;
    fx_dots_paint(f, &s->dots, out, 0.0f, 1.01f);
    /* Fill only gaps left by rain, lightning, water and cloud cover. */
    const struct bm_sky_cell *stars = f->weather && !f->level ? NULL : fx_stars(f);
    for (int y = 0; stars && y < (f->rows + 1) / 2; y++) {
        for (int x = 0; x < f->cols; x++) {
            size_t i = (size_t)y * f->cols + x;
            if (!stars[i].dots || (s->water.cover && s->water.cover[i])) continue;
            if (y < CLOUD_MAX && fx_cloud_cover(s->layers[(size_t)y * s->pw + x/2]) > 0.35f) continue;
            fx_star(f, out, y, x, &stars[i], fade * (1 - fx_clamp01(flash)));
        }
    }
    if (f->world) {
        obstacles(f, s, in);
        if (f->borders)
            for (int i = 0; i < f->cols * f->rows; i++) s->solid[i] |= f->borders[i];
    }
}

bool fx_drain(struct fx *f, int left, bool toggle, struct bm_outlet *state) {
    if (!f || !f->begun || f->ops != &fx_storm_ops || !f->world) return false;
    if (left <= 0 || left > f->cols - BM_DRAIN_WIDTH) return false;
    struct storm *s = f->st;
    if (f->outlet.left && f->outlet.left != left) f->outlet = (struct bm_outlet){0};
    if (!f->outlet.left && !bm_pool_has_water(s->pool)) return false;
    if (toggle) {
        if (f->outlet.left == left) f->outlet = (struct bm_outlet){0};
        else f->outlet.left = left;
    }
    if (state) *state = f->outlet;
    return true;
}

const struct fx_ops fx_storm_ops = {
    .name = "storm",
    .state_size = sizeof(struct storm),
    .cursor_shown = true,
    .begin = storm_begin,
    .end = storm_end,
    .step = storm_step,
    .paint = storm_paint,
    .key = storm_key,
    .release = storm_release,
};

#ifdef BACKMUX_TESTING
void fx_test_fill(struct fx *f, float depth) {
    struct storm *s = f->st;
    for (int i = 0; i < f->cols * 2; i++) bm_pool_add(s->pool, f->rows - 1, i, depth);
    s->water = bm_pool_step(s->pool, f->rows, f->cols, s->solid);
}

float fx_test_rain_band(struct fx *f, bool *sheet) {
    struct storm *s = f->st;
    *sheet = s->nbolt && s->sheet;
    return s->surge;
}

/* Inject one impact with no concurrent rainfall. */
float fx_test_impact(struct fx *f, const struct backmux_snapshot *in, int layer, bool full) {
    struct storm *s = f->st;
    rain_step(f, s, in, 0);
    if (full)
        for (int i = 0; i < SPLASHES; i++) s->splash[i] = (struct splash){.life = 1, .spark = true};
    s->drop[0] = (struct drop){2, 3, 2, (uint8_t)layer, true};
    rain_step(f, s, in, 0);
    float total = 0;
    for (int i = 0; i < f->rows * f->cols * 2; i++) total += s->water.depth[i];
    return total;
}
#endif
