/* console/fx_storm.c - a thunderstorm over the frame.
 *
 * Coupled with the Rust 2D water solver: raindrops inject downward impact
 * momentum, wind drives surface chop and waterfall drift, lightning strikes
 * disturb the pool, underwater keystrokes spawn bubbles and waves, and
 * post-rain sunlight arches a faint rainbow above wet ground. */
#include "fx_internal.h"
#include "backmux_weather.h"
#include <math.h>
#include <stdlib.h>
#include <string.h>

#define DROPS 2048
#define SPARKS 96
#define BOLT_MAX 720
#define BUILD_S 2.5f
#define CLEAR_S 1.2f
#define AFTER_S 0.5f
#define SCORCH_S 1.6f
#define CLOUD_SEED 0xc10du
#define CLOUD_MAX 10

static const struct fx_rgb RAIN = {0x8a, 0xa4, 0xc8}, SKY = {0x05, 0x08, 0x12}, FLASH = {0xd8, 0xe4, 0xff},
                           BOLT = {0xf4, 0xf6, 0xff}, AFTER = {0x7a, 0x5c, 0xd8}, EMBER = {0xff, 0x9a, 0x3c},
                           DUSK = {0x26, 0x2a, 0x36}, GLOW = {0x9c, 0xa4, 0xe0};

struct drop {
    float x, y, speed;
    uint8_t layer, behind;
};
struct spark {
    float x, y, vx, vy, life;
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
    bool sheet, airborne;
    float surge, target, next_band, strength, rainbow_until;
    struct drop drop[DROPS];
    int live;
    float source;
    uint64_t emitted, collected;
    struct spark spark[SPARKS];
    struct seg bolt[BOLT_MAX];
    int nbolt;
    float bolt_at, next_bolt;
    float stopped_at;
    bool stopping;
    float wind, drift;
    int pw;
    float *glow;
    struct fx_cloud *layers;
    float pulse_at, next_pulse, pulse_x, pulse_y;
};

static float flicker(float u) {
    if (u < 0.0f) return 0.0f;
    if (u < 0.06f) return 0.5f;
    if (u < 0.10f) return 0.1f;
    if (u < 0.16f) return 0.8f;
    return fmaxf(0.0f, 0.8f * (1.0f - (u - 0.16f) / 0.3f));
}

static float stroke(const struct storm *s, float t) {
    float u = t - s->bolt_at;
    if (s->nbolt == 0 || u < 0.0f) return 0.0f;
    if (u < 0.05f) return 0.85f;
    if (u < 0.10f) return 0.15f;
    if (u < 0.17f) return 1.0f;
    if (u < 0.21f) return 0.3f;
    if (u < 0.26f) return 0.8f;
    return fmaxf(0.0f, 0.6f * (1.0f - (u - 0.26f) / 0.35f));
}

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
    if (depth >= 3 && level > 0.5f && fx_randf(f) < 0.35f) {
        float dir = fx_randf(f) < 0.5f ? -1.0f : 1.0f;
        zigzag(f, s, mx, my, mx + dir * len * fx_randr(f, 0.4f, 0.8f), my + len * fx_randr(f, 0.4f, 0.7f), depth - 2,
               level * 0.55f);
    }
}

static float cloud_rows(const struct fx *f) {
    return fminf(fmaxf((float)f->rows * 0.3f, 2.0f), (float)CLOUD_MAX);
}

static int cloud_alloc(struct storm *s, int rows, int cols) {
    s->pw = cols > 1 ? (cols + 1) / 2 : 1;
    size_t n = (size_t)s->pw * CLOUD_MAX * sizeof(*s->layers);
    uint8_t *solid = realloc(s->solid, (size_t)rows * cols * 2);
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
                if (y != (pass ? h - 1 : 0)) *v = fx_max(*v, v[-d * w] * 0.83f);
            }
    }
}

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
    int x = fx_floor(x1), hit_water_row = -1;
    if (!s->sheet && s->water.depth && x >= 0 && x < f->cols * 2) {
        for (int y = 0; y < f->rows && y * 4 < y1; y++) {
            size_t i = (size_t)y * f->cols * 2 + x;
            if (s->water.cover[i / 2] < 32) continue;
            y1 = fminf(y1, y * 4 + (s->solid[i / 2] ? 0 : 4 - s->water.depth[i]));
            hit_water_row = y;
            break;
        }
    }
    s->nbolt = 0;
    zigzag(f, s, x0, cloud_rows(f) * 4.0f * fx_randr(f, 0.3f, 0.6f), x1, y1, 7, 1.0f);
    if (s->sheet) {
        for (int i = 0; i < s->nbolt; i++) {
            struct seg *g = &s->bolt[i];
            g->y0 = fminf(cloud_rows(f) * 4, g->y0 + 5 * sinf(g->x0 * 0.09f));
            g->y1 = fminf(cloud_rows(f) * 4, g->y1 + 5 * sinf(g->x1 * 0.09f));
        }
    }
    light_map(f, s);
    s->bolt_at = f->t;
    s->next_bolt = f->strikes_driven ? 1e9f : f->t + fx_randr(f, 3.0f, 6.5f) / (0.65f + 0.35f * s->surge);
    if (s->sheet) return;
    if (hit_water_row >= 0) bm_pool_disturb(s->pool, hit_water_row, x / 2, 2.2f * s->strength, true);
    for (int k = 0, i = 0; k < 24 && i < SPARKS; i++) {
        if (s->spark[i].life > 0.0f) continue;
        float a = fx_randr(f, -FX_PI * 0.95f, -FX_PI * 0.05f), v = fx_randr(f, 0.6f, 2.2f);
        s->spark[i] = (struct spark){x1, y1, cosf(a) * v, sinf(a) * v, fx_randr(f, 0.4f, 0.9f)};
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
    if (f->ops == &fx_ocean_ops) {
        bm_pool_ocean(s->pool);
        if (f->camera) bm_pool_anchor(s->pool, f->view.anchor);
        f->strikes_driven = true;
        f->level = 0;
    }
    s->surge = s->target = 1.0f, s->next_band = 6;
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

static bool resize_storm(struct fx *f, struct storm *s, const struct backmux_snapshot *in) {
    fx_dots_free(&s->dots);
    s->nbolt = 0;
    if (cloud_alloc(s, in->rows, in->cols) || fx_dots_init(&s->dots, in->rows, in->cols)) {
        fx_set_phase(f, FX_OFF);
        return false;
    }
    if (f->camera) bm_pool_anchor(s->pool, f->view.anchor);
    fx_water_mask(f, &s->water, s->solid, in);
    bm_pool_configure(s->pool, f->flow_mode, f->drain_mode, f->life_on, s->wind, f->sky.air, f->sky.daylight, f->level);
    s->water = bm_pool_step(s->pool, f->rows, f->cols, s->solid, s->solid + (size_t)f->rows * f->cols);
    return true;
}

static void rain_step(struct fx *f, struct storm *s, const struct backmux_snapshot *in, float density) {
    bm_pool_configure(s->pool, f->flow_mode, f->drain_mode, f->life_on, s->wind, f->sky.air, f->sky.daylight, f->level);
    fx_water_mask(f, &s->water, s->solid, in);
    if (!s->water.depth) s->water = bm_pool_step(s->pool, f->rows, f->cols, s->solid, s->solid + (size_t)f->rows * f->cols);
    if (f->outlet.left || f->drain_mode == BM_DRAIN_OPEN || f->drain_mode == BM_DRAIN_OVERFLOW)
        f->outlet = bm_pool_discharge(s->pool, s->solid, f->outlet, f->lines, f->line_count);
    bm_pool_dividers(s->pool, s->solid, f->cols, f->rows, f->lines, f->line_count, f->view.x, f->view.y);

    struct { int x, row; float speed; } hits[DROPS];
    int count = 0;
    s->airborne = false;
    bool sleet = f->sky.air == BM_ICE || f->sky.air == BM_SLEET;
    static const float speed[] = {0.9f, 1.6f, 2.6f};
    // Integrate a source per column. A long fall or a tall terminal
    // must not reduce rainfall by tying up the emitter.
    s->source += density * f->cols * 0.044f;
    int release = (int)s->source;
    s->source -= release;
    for (int i = 0; i < s->live; i++) {
        struct drop *d = &s->drop[i];
        if (d->behind) d->behind--;
        d->y += d->speed;
        d->x += s->wind * d->speed * 0.45f;
        float width = f->cols * 2.f;
        if (d->x < 0 || d->x >= width) d->x -= floorf(d->x / width) * width;
        int x = fx_floor(d->x), row = fx_floor(d->y / 4);
        if (row < 0) continue;
        int target = f->rows - 1;
        if (row < f->rows) {
            size_t i = (size_t)row * f->cols * 2 + x;
            if (s->solid[i / 2]) {
                // A trail behind a glyph must not read as runoff from it.
                d->behind = 6;
                // Only foreground rain lands on letters. Test the top edge
                // once so a missed drop can continue behind the text.
                if (!row || s->solid[i / 2 - f->cols]) continue;
                if (s->solid[i / 2] != 2 &&
                    (d->layer != 2 || d->y - d->speed >= row * 4 || fx_randf(f) >= 0.60f)) continue;
                target = row - 1;
            } else {
                if (d->layer != 2 && s->water.cover[i / 2] < 128) continue;
                float surface = row * 4 + 4 - s->water.depth[i];
                if (d->y < surface) continue;
                target = row;
            }
        }
        float speed_hit = d->speed;
        *d = s->drop[--s->live];
        i--;
        hits[count].x = x;
        hits[count].row = target;
        hits[count++].speed = speed_hit;
    }
    while (release-- > 0 && s->live < DROPS) {
        uint8_t layer = (uint8_t)(s->emitted++ % 3);
        float sp = speed[layer] * (sleet ? 1.25f : 1.0f) * fx_randr(f, 0.85f, 1.15f);
        s->drop[s->live++] = (struct drop){fx_randr(f, 0, (float)f->cols * 2.0f),
                                          fx_randr(f, -12.0f, 0.0f), sp, layer, 0};
    }
    s->airborne = s->live > 0;
    // Rust divides this fixed volume between the surface and the splash.
    s->collected += count;
    for (int k = 0; k < count; k++)
        bm_pool_impact(s->pool, hits[k].row, hits[k].x, 1, hits[k].speed);
    s->water = bm_pool_step(s->pool, f->rows, f->cols, s->solid, s->solid + (size_t)f->rows * f->cols);
    for (int i = 0; i < SPARKS; i++) {
        struct spark *p = &s->spark[i];
        if (p->life <= 0.0f) continue;
        s->airborne = true;
        p->x += p->vx, p->y += p->vy;
        p->vy += 0.12f;
        p->life -= FX_STEP_S;
    }
}

static float cover(const struct fx *f, const struct storm *s) {
    float up = fx_smoothstep(0.0f, BUILD_S, s->stopping ? s->stopped_at : f->t) *
               (0.4f + 0.6f * f->level * fx_clamp01(s->surge));
    return s->stopping ? up * (1.0f - fx_smoothstep(s->stopped_at, s->stopped_at + CLEAR_S, f->t)) : up;
}

static void storm_key(struct fx *f, int row, int col) {
    struct storm *s = f->st;
    if (row < 0 || col < 0 || row >= f->rows || col >= f->cols) return;
    if (!s->water.cover || s->water.cover[(size_t)row * f->cols + col] < 128) return;
    fx_rings_key(&s->rings, f, row, col, 1);
    bm_pool_disturb(s->pool, row, col, 1.35f, true);
}

static void storm_step(struct fx *f, const struct backmux_snapshot *in) {
    struct storm *s = f->st;
    if (s->rings.now && (s->rings.h != 2 * f->rows || s->rings.w != f->cols)) fx_rings_free(&s->rings);
    if (s->rings.moving && (++s->wave_step % 4)) fx_rings_step(&s->rings, f, in, 1);
    if ((in->rows != s->dots.rows || in->cols != s->dots.cols) && !resize_storm(f, s, in)) return;
    if (f->ops == &fx_ocean_ops) {
        float squall = s->stopping || !f->life_on ? 0 : bm_pool_squall(s->pool);
        f->level = squall;
        s->wind = 0.1f + f->sky.wind * 0.35f + squall * 0.85f;
        s->drift += s->wind * 0.03f;
        rain_step(f, s, in, squall);
        if (f->camera) bm_camera_track(f->camera, s->pool);
        if (squall > 0.65f && f->t >= s->next_bolt) {
            strike(f, s);
            s->next_bolt = f->t + fx_randr(f, 1.6f, 2.7f);
        }
        if (s->stopping && f->t > s->stopped_at + CLEAR_S) fx_set_phase(f, FX_OFF);
        return;
    }
    float gust = (fx_noise3(0x77u, f->t * 0.35f, 0.0f, 0.0f) - 0.35f) * 1.4f;
    gust *= 0.55f + 0.45f * s->surge;
    s->wind = f->wind_set ? f->wind * (1.3f + gust * 0.35f) : gust;
    s->drift += s->wind * 0.03f;
    float density = s->stopping ? 0.0f : fx_smoothstep(0.0f, BUILD_S, f->t) * f->level;
    if (f->steady_rain || f->weather) s->surge = s->target = 1;
    else if (f->t >= s->next_band) {
        s->target = fx_randf(f) < 0.35f ? fx_randr(f, 0.04f, 0.22f) : fx_randr(f, 0.45f, 1.45f);
        s->next_band = f->t + fx_randr(f, 4, 13);
    }
    s->surge += 0.012f * (s->target - s->surge);
    if (density > 0 && f->sky.air != BM_ICE && f->sky.air != BM_SLEET) s->rainbow_until = f->t + 20;
    if ((f->drain_mode == BM_DRAIN_SOIL && f->life_on) || density > 0 || !s->water.depth || s->airborne || f->outlet.flow || bm_pool_has_water(s->pool))
        rain_step(f, s, in, density * s->surge);
    if (f->strikes_driven) s->next_bolt = 1e9f;
    else if (s->next_bolt == 1e9f) s->next_bolt = f->t + 2;
    if (!s->stopping && (f->t >= s->next_bolt || f->strikes > 0)) {
        if (f->strikes > 0) f->strikes--;
        strike(f, s);
    }
    if (!s->stopping && !f->strikes_driven && f->t >= s->next_pulse) {
        s->pulse_at = f->t;
        s->pulse_x = fx_randr(f, 0.0f, (float)s->pw);
        s->pulse_y = fx_randr(f, 0.0f, cloud_rows(f) * 0.7f);
        s->next_pulse = f->t + fx_randr(f, 1.2f, 4.5f) / (0.5f + f->level);
    }
    if (s->stopping && f->t > s->stopped_at + CLEAR_S) {
        bool any = s->live > 0;
        for (int i = 0; i < SPARKS && !any; i++) any = s->spark[i].life > 0.0f;
        if (!any) fx_set_phase(f, FX_OFF);
    }
}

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
                float near_lit = near * light * 0.3f + light * near * (1.0f - near) * 2.0f;
                shown = fminf(far_lit * (1.0f - 0.85f * near) + near_lit, 1.0f);
            }
            float unlit = 0.20f * back + 0.48f * near;
            if (!f->theme_known) {
                uint32_t grain = fx_hash3(CLOUD_SEED, px, py, 0);
                float shade = unlit + 0.85f * shown;
                if (shade > 0.15f) {
                    for (int k = 0; k < 4; k++, grain >>= 8)
                        if ((grain & 255) < shade * 185)
                            fx_dot(&s->dots, px * 4 + k, py * 4 + ((grain >> 6) & 3), fx_lerp(DUSK, GLOW, shade), 0.25f);
                }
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
    float ember = !s->sheet && s->nbolt && since > 0.1f ? 1.0f - fx_clamp01((since - 0.1f) / SCORCH_S) : 0.0f;
    if (!s->airborne && !f->level && !s->nbolt && !bm_pool_has_water(s->pool) &&
        !(f->drain_mode == BM_DRAIN_SOIL && f->life_on)) return;
    bool bolt = flash != 0.0f || ember > 0.0f;
    for (int r = 0; bolt && r < f->rows; r++)
        for (int c = 0; c < f->cols; c++) {
            struct backmux_cell *d = fx_at(out, r, c);
            if (s->water.cover && s->water.cover[(size_t)r * f->cols + c] == 255) continue;
            float near = s->glow[(size_t)r * s->pw + c / 2];
            float air = flash * (0.055f + 0.36f * near);
            if (flash > 0 && !f->theme_known && (d->flags & BACKMUX_CELL_BG_DEFAULT)) {
                fx_set_bg(d, fx_lerp(f->theme_bg, FLASH, air));
                air = 0;
            }
            fx_light(f, d, FLASH, flash * (0.5f + 0.4f * near), air);
            float glow = ember * near * near;
            if (glow > 0.0f && fx_has_text(d)) fx_tint(f, d, EMBER, 0.9f * glow, 0.0f);
        }
    fx_dots_clear(&s->dots);
    if (f->weather && f->t < s->rainbow_until && !f->sky.snow && !f->sky.thunder && f->sky.air == BM_NORMAL)
        fx_rainbow_paint(f, out, bm_pool_has_water(s->pool), f->level, fade);
    if (f->ops == &fx_ocean_ops) {
        if (f->level > 0) clouds(f, s, out, f->level * cov, flash);
    } else clouds(f, s, out, f->weather && !f->level ? 0 : cov, flash);
    static const float level[] = {0.47f, 0.73f, 1.0f}, length[] = {1.5f, 3.0f, 5.5f};
    for (int i = 0; i < s->live; i++) {
        const struct drop *d = &s->drop[i];
        bool ice = f->sky.air == BM_ICE || f->sky.air == BM_SLEET;
        float len = length[d->layer] * (0.52f + 0.48f * s->surge);
        if (f->ops == &fx_ocean_ops || f->steady_rain || f->weather) len *= 0.24f + 0.65f * f->level;
        if (ice) len *= 0.4f;
        float lv = level[d->layer] * (1 - 0.05f * d->behind);
        len *= 1 - 0.16f * d->behind;
        fx_dot_line(&s->dots, d->x, d->y, d->x - s->wind * len * 0.45f, d->y - len,
                    fx_lerp(SKY, ice ? BOLT : RAIN, lv + flash * 0.3f), lv * 0.72f);
        fx_dot(&s->dots, d->x, d->y, fx_lerp(SKY, FLASH, lv), lv);
    }
    for (int i = 0; i < SPARKS; i++) {
        const struct spark *p = &s->spark[i];
        if (p->life > 0.0f)
            fx_dot(&s->dots, p->x, p->y, fx_lerp(EMBER, BOLT, p->life), fx_clamp01(p->life * 3.0f));
    }
    if (s->nbolt && since < 0.26f + 0.35f + AFTER_S) {
        bool lit = flash > 0.2f;
        float after = 1.0f - fx_clamp01((since - 0.26f) / (0.35f + AFTER_S));
        for (int i = 0; i < s->nbolt; i++) {
            const struct seg *g = &s->bolt[i];
            struct fx_rgb c = lit ? fx_lerp(AFTER, BOLT, flash) : AFTER;
            float lv = lit ? g->level * flash : g->level * after * 0.5f;
            lv *= 1.0f - 0.85f * front_at(f, s, (g->x0 + g->x1) / 2.0f, (g->y0 + g->y1) / 2.0f);
            fx_dot_line(&s->dots, g->x0, g->y0, g->x1, g->y1, c, lv);
        }
    }
    fx_water_paint(f, &s->water, &s->dots, in, out, s->glow, flash, fade);
    fx_rings_paint(f, &s->rings, in, out, s->water.cover, fade);
    for (size_t i = 0; i < (size_t)f->rows * f->cols; i++)
        if (in->cells[i].attrs & BACKMUX_ATTR_REVERSE) s->dots.bits[i] = 0;
    fx_dots_paint(f, &s->dots, out, 0.0f, 1.01f);
    const struct bm_sky_cell *stars = f->ops == &fx_ocean_ops || f->weather || f->sky.thunder ? NULL : fx_stars(f);
    for (int y = 0; stars && y < (f->rows + 1) / 2; y++) {
        for (int x = 0; x < f->cols; x++) {
            size_t i = (size_t)y * f->cols + x;
            if (!stars[i].dots || (s->water.cover && s->water.cover[i])) continue;
            if (y < CLOUD_MAX && fx_cloud_cover(s->layers[(size_t)y * s->pw + x / 2]) > 0.35f) continue;
            fx_star(f, out, y, x, &stars[i], fade * (1 - fx_clamp01(flash)));
        }
    }
}

bool fx_drain(struct fx *f, int left, bool toggle, struct bm_outlet *state) {
    if (!f || !f->begun || (f->ops != &fx_storm_ops && f->ops != &fx_ocean_ops)) return false;
    if (toggle && left < 1) left = 1;
    struct storm *s = f->st;
    if (left > 0) left += f->view.x;
    bool has = f->level > 0 || s->live || bm_pool_has_water(s->pool);
    if (!f->outlet.left && !has && (f->drain_mode == BM_DRAIN_MANUAL || f->drain_mode == BM_DRAIN_SOIL)) return false;
    if (toggle) {
        if (f->outlet.left) f->outlet = (struct bm_outlet){0};
        else f->outlet.left = left;
    } else if (left > 0 && f->outlet.left) {
        /* Keep an active drain open even when bar layout shifts the button column. */
        f->outlet.left = left;
    }
    if (!has && !f->outlet.flow && f->drain_mode == BM_DRAIN_MANUAL) {
        f->outlet = (struct bm_outlet){0};
        if (state) *state = f->outlet;
        return false;
    }
    if (state) *state = f->outlet;
    return true;
}

const struct fx_ops fx_ocean_ops = {
    .name = "ocean", .state_size = sizeof(struct storm), .cursor_shown = true,
    .begin = storm_begin, .end = storm_end, .step = storm_step,
    .paint = storm_paint, .key = storm_key, .release = storm_release,
};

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

const float *fx_storm_depth(const struct fx *f, int rows, int cols) {
    if (!f || (f->ops != &fx_storm_ops && f->ops != &fx_ocean_ops) || !f->begun) return NULL;
    const struct storm *s = f->st;
    return s->dots.rows == rows && s->dots.cols == cols && bm_pool_has_water(s->pool) ? s->water.depth : NULL;
}

#ifdef BACKMUX_TESTING
float fx_test_storm_height(const struct fx *f, int row, int col) {
    const struct ripple *r = &((const struct storm *)f->st)->rings;
    return r->now ? r->now[row * 2 * r->w + col] : 0;
}

uint64_t fx_test_emitted(struct fx *f) { return ((struct storm *)f->st)->emitted; }

double fx_test_balance(struct fx *f) {
    struct storm *s = f->st;
    if (s->emitted != s->collected + s->live) return -1;
    return s->collected - bm_pool_volume(s->pool) - bm_pool_absorbed(s->pool);
}

void fx_test_fill_row(struct fx *f, int row, float depth) {
    struct storm *s = f->st;
    for (int i = 0; i < f->cols * 2; i++) bm_pool_add(s->pool, row, i, depth);
    s->water = bm_pool_step(s->pool, f->rows, f->cols, s->solid, s->solid + (size_t)f->rows * f->cols);
}

void fx_test_fill(struct fx *f, float depth) {
    fx_test_fill_row(f, f->rows - 1, depth);
}

float fx_test_rain_band(struct fx *f, bool *sheet) {
    struct storm *s = f->st;
    *sheet = s->nbolt && s->sheet;
    return s->surge;
}

float fx_test_impact(struct fx *f, const struct backmux_snapshot *in, int layer, bool full) {
    struct storm *s = f->st;
    rain_step(f, s, in, 0);
    if (full)
        for (int i = 0; i < SPARKS; i++) s->spark[i] = (struct spark){.life = 1};
    s->drop[s->live++] = (struct drop){2, f->rows * 4 - 1, 2, (uint8_t)layer, 0};
    rain_step(f, s, in, 0);
    return (float)bm_pool_volume(s->pool);
}
#endif
