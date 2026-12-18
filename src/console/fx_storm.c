/* console/fx_storm.c - a thunderstorm over the frame.
 *
 * Coupled with the Rust 2D water solver: raindrops carry conserved fractional
 * Braille-dot masses (1, 1/2, 1/4, 1/8 dot) in matching blue shades, permeate
 * glyphs at character-dependent rates, split into conserved fractional splash
 * droplets on impact, drive surface chop and waterfall drift under wind, and
 * arch a faint rainbow above wet ground when sunlight breaks through. */
#include "fx_storm.h"
#include <math.h>
#include <stdlib.h>

#define BUILD_S 2.5f
#define CLEAR_S 1.2f

static const struct fx_rgb RAIN = {0x92, 0xb4, 0xdc}, RAIN_HALF = {0x6c, 0x8e, 0xb8},
                           RAIN_QUARTER = {0x4e, 0x6e, 0x98}, RAIN_EIGHTH = {0x34, 0x4e, 0x72},
                           FLASH = {0xd8, 0xe4, 0xff}, BOLT = {0xf4, 0xf6, 0xff}, EMBER = {0xff, 0x9a, 0x3c};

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
    if (fx_storm_cloud_alloc(s, f->rows, f->cols) || fx_dots_init(&s->dots, f->rows, f->cols)) {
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

static struct fx_rgb water_quantum_color(float mass, bool ice, float flash, float *level_out) {
    struct fx_rgb base =
        mass >= 0.75f ? RAIN : mass >= 0.375f ? RAIN_HALF : mass >= 0.1875f ? RAIN_QUARTER : RAIN_EIGHTH;
    float lv = mass >= 0.75f ? 0.88f : mass >= 0.375f ? 0.66f : mass >= 0.1875f ? 0.46f : 0.28f;
    if (ice) base = fx_lerp(base, BOLT, 0.55f);
    if (flash > 0.0f) base = fx_lerp(base, FLASH, fx_clamp01(flash * 0.35f));
    *level_out = lv;
    return base;
}

/* Split an impacting drop of `mass` Braille dots into conserved fractional
 * splash droplets (1/4 = 0.25 or 1/8 = 0.125 dot); returns the mass placed into
 * splashes so the caller deposits `(mass - splashed)` into the pool. */
static float split_splash(struct fx *f, struct storm *s, float x, float y, float mass, bool sleet) {
    if (mass < 0.25f) return 0.0f;
    float budget = mass * 0.5f, used = 0.0f;
    float vy_min = sleet ? -1.30f : -0.92f, vy_max = sleet ? -0.52f : -0.34f;
    int want = fx_randi(f, 1, 3);
    for (int i = 0; want > 0 && budget - used >= 0.125f && i < STORM_SPLASHES; i++) {
        if (s->splash[i].life > 0.0f) continue;
        float q = (mass >= 1.0f && used == 0.0f && budget >= 0.25f && (fx_rand(f) & 1)) ? 0.25f : 0.125f;
        if (used + q > budget + 1e-5f) q = 0.125f;
        s->splash[i] = (struct storm_splash){x, fmaxf(0.25f, y - 0.8f), fx_randr(f, -0.65f, 0.65f) + s->wind * 0.25f,
                                             fx_randr(f, vy_min, vy_max), fx_randr(f, 0.16f, 0.34f), q, false};
        used += q;
        want--;
    }
    return used;
}

static void obstacles(struct fx *f, struct storm *s, const struct backmux_snapshot *in) {
    for (size_t i = 0; i < (size_t)f->rows * f->cols; i++) {
        const struct backmux_cell *c = &in->cells[i];
        s->solid[i] = bm_classify_glyph(c->ch, c->attrs, c->width);
    }
}

static int clamp_int(int v, int lo, int hi) {
    return v < lo ? lo : v > hi ? hi : v;
}

static bool resize_storm(struct fx *f, struct storm *s, const struct backmux_snapshot *in) {
    int old_cols = s->dots.cols;
    fx_dots_free(&s->dots);
    s->nbolt = 0;
    if (fx_storm_cloud_alloc(s, in->rows, in->cols) || fx_dots_init(&s->dots, in->rows, in->cols)) {
        fx_set_phase(f, FX_OFF);
        return false;
    }
    obstacles(f, s, in);
    bm_pool_configure(s->pool, f->flow_mode, f->drain_mode, f->life_on, s->wind, f->sky.air);
    bm_pool_set_thermal(s->pool, f->sky.temp_c, f->sky.temp_known != 0, f->level > 0.01f && !s->stopping);
    s->water = bm_pool_step(s->pool, f->rows, f->cols, s->solid);
    if (f->rows > 0 && f->cols > 0) {
        float x_scale = old_cols > 0 ? (float)f->cols / (float)old_cols : 1.0f;
        float max_w = (float)(f->cols * 2), max_h = (float)(f->rows * 4);
        for (int i = 0; i < STORM_DROPS; i++) {
            if (!s->drop[i].live) continue;
            s->drop[i].x = fminf(fmaxf(s->drop[i].x * x_scale, 0.05f), max_w - 0.05f);
            if (s->drop[i].y >= max_h) {
                bm_pool_add(s->pool, f->rows - 1, clamp_int(fx_floor(s->drop[i].x), 0, f->cols * 2 - 1),
                            s->drop[i].mass);
                s->drop[i].live = false;
            }
        }
        for (int i = 0; i < STORM_SPLASHES; i++) {
            if (s->splash[i].life <= 0.0f) continue;
            s->splash[i].x = fminf(fmaxf(s->splash[i].x * x_scale, 0.05f), max_w - 0.05f);
            if (!s->splash[i].spark && s->splash[i].y >= max_h) {
                if (s->splash[i].mass > 0.0f)
                    bm_pool_add(s->pool, f->rows - 1, clamp_int(fx_floor(s->splash[i].x), 0, f->cols * 2 - 1),
                                s->splash[i].mass);
                s->splash[i] = (struct storm_splash){0};
            }
        }
    }
    return true;
}

static void rain_step(struct fx *f, struct storm *s, const struct backmux_snapshot *in, float density) {
    bm_pool_configure(s->pool, f->flow_mode, f->drain_mode, f->life_on, s->wind, f->sky.air);
    bm_pool_set_thermal(s->pool, f->sky.temp_c, f->sky.temp_known != 0, density > 0.01f);
    obstacles(f, s, in);
    if (f->borders && f->flow_mode == BM_FLOW_PANE) {
        for (int i = 0; i < f->cols * f->rows; i++)
            if (f->borders[i]) s->solid[i] = BM_GLYPH_SEALED;
    }
    if (f->outlet.left || f->drain_mode != BM_DRAIN_MANUAL) {
        if (f->borders)
            for (int i = 0; i < f->cols * f->rows; i++)
                if (f->borders[i]) s->solid[i] = BM_GLYPH_SEALED;
        f->outlet = bm_pool_discharge(s->pool, s->solid, f->outlet);
        if (f->borders && f->flow_mode != BM_FLOW_PANE) obstacles(f, s, in);
    }
    if (f->line_count) bm_pool_dividers(s->pool, s->solid, f->cols, f->rows, f->lines, f->line_count);

    float w = (float)(f->cols * 2);
    if (w < 2.0f || f->rows < 1) return;
    bool sleet = f->sky.air == BM_ICE || f->sky.air == BM_SLEET;
    static const float speed[] = {0.95f, 1.65f, 2.60f};
    for (int i = 0; i < STORM_DROPS; i++) {
        struct storm_drop *d = &s->drop[i];
        if (!d->live) {
            if (density <= 0.0f || fx_randf(f) >= density * 0.075f) continue;
            uint8_t layer = (uint8_t)(i % 3);
            /* Exact fractional Braille-dot masses: 1/8, 1/4 or 1/2, and 1 full dot. */
            float mass = layer == 0 ? 0.125f : (layer == 1 ? ((i & 1) ? 0.5f : 0.25f) : 1.0f);
            float sp = speed[layer] * (sleet ? 1.25f : 1.0f) * fx_randr(f, 0.85f, 1.15f);
            *d = (struct storm_drop){fx_randr(f, 0.0f, w), fx_randr(f, -12.0f, -0.2f), sp, mass, layer, true};
            s->sky_emitted += (double)mass;
            continue;
        }
        float prev_y = d->y;
        d->y += d->speed;
        d->x = fmodf(d->x + s->wind * d->speed * 0.45f, w);
        if (d->x < 0.0f) d->x += w;
        if (d->y < 0.0f) continue;

        int x = clamp_int(fx_floor(d->x), 0, f->cols * 2 - 1);
        int r0 = prev_y > 0.0f ? fx_floor(prev_y / 4.0f) : 0, r1 = fx_floor(d->y / 4.0f);
        int hit_row = -1;
        float surface = (float)(f->rows * 4);
        for (int r = r0; r <= r1; r++) {
            if (r >= f->rows) {
                hit_row = f->rows - 1;
                surface = (float)(f->rows * 4);
                break;
            }
            uint8_t g = s->solid[(size_t)r * f->cols + x / 2];
            if (g == BM_GLYPH_OPEN) {
                float depth = s->water.depth ? s->water.depth[(size_t)r * f->cols * 2 + x] : 0.0f;
                bool cov = s->water.cover && s->water.cover[(size_t)r * f->cols + x / 2] >= 24;
                if (depth > 0.05f || cov) {
                    float sy = (float)(r * 4) + 4.0f - fminf(depth, 4.0f);
                    if (d->y >= sy) {
                        hit_row = r;
                        surface = sy;
                        break;
                    }
                }
            } else if (prev_y < (float)(r * 4) + 0.01f) {
                float perm = bm_glyph_drop_permeation(g);
                if (perm > 0.0f && fx_randf(f) < perm) {
                    d->speed = fmaxf(0.45f, d->speed * (0.68f + 0.25f * perm));
                    if (g == BM_GLYPH_SLANT) {
                        d->x = fmodf(d->x + ((fx_rand(f) & 1) ? 0.35f : -0.35f) + w, w);
                        x = clamp_int(fx_floor(d->x), 0, f->cols * 2 - 1);
                    }
                } else {
                    hit_row = r > 0 ? r - 1 : 0;
                    surface = (float)(r * 4);
                    break;
                }
            }
        }
        if (hit_row < 0) continue;
        float splashed = split_splash(f, s, d->x, surface, d->mass, sleet);
        float deposit = d->mass - splashed;
        d->live = false;
        if (deposit > 0.0f) bm_pool_impact(s->pool, hit_row, x, deposit, d->speed);
    }

    for (int i = 0; i < STORM_SPLASHES; i++) {
        struct storm_splash *p = &s->splash[i];
        if (p->life <= 0.0f) continue;
        p->x += p->vx, p->y += p->vy;
        p->vy += p->spark ? 0.12f : 0.09f;
        p->life -= FX_STEP_S;
        if (p->spark) continue;
        if (p->x < 0.05f) {
            p->x = 0.05f;
            p->vx = -p->vx * 0.4f;
        } else if (p->x > w - 0.05f) {
            p->x = w - 0.05f;
            p->vx = -p->vx * 0.4f;
        }
        int sx = clamp_int(fx_floor(p->x), 0, f->cols * 2 - 1);
        int sr = fx_floor(p->y / 4.0f);
        bool landed = p->life <= 0.0f || p->y >= (float)(f->rows * 4);
        if (!landed && p->vy > 0.0f && sr >= 0 && sr < f->rows) {
            uint8_t g = s->solid[(size_t)sr * f->cols + sx / 2];
            float depth = s->water.depth ? s->water.depth[(size_t)sr * f->cols * 2 + sx] : 0.0f;
            if (g != BM_GLYPH_OPEN || (depth > 0.1f && p->y >= (float)(sr * 4) + 4.0f - fminf(depth, 4.0f)))
                landed = true;
        }
        if (landed) {
            int raw_r = sr >= f->rows ? f->rows - 1
                                      : (sr > 0 && s->solid[(size_t)sr * f->cols + sx / 2] != BM_GLYPH_OPEN ? sr - 1
                                                                                                            : sr);
            int dst_r = clamp_int(raw_r, 0, f->rows - 1);
            if (p->mass > 0.0f) bm_pool_impact(s->pool, dst_r, sx, p->mass, fabsf(p->vy));
            *p = (struct storm_splash){0};
        }
    }
    s->water = bm_pool_step(s->pool, f->rows, f->cols, s->solid);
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
    if (s->rings.moving && (++s->wave_step % 4)) fx_rings_step(&s->rings, s->solid, f->cols, 1);
    if ((in->rows != s->dots.rows || in->cols != s->dots.cols) && !resize_storm(f, s, in)) return;
    float gust = (fx_noise3(0x77u, f->t * 0.35f, 0.0f, 0.0f) - 0.35f) * 1.4f;
    gust *= 0.55f + 0.45f * s->surge + 0.45f * f->sky.gust;
    s->wind = f->wind_set ? f->wind * (1.3f + gust * 0.35f) : gust;
    s->drift += s->wind * 0.03f;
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
        fx_storm_strike(f, s);
    }
    if (!s->stopping && f->t >= s->next_pulse) {
        s->pulse_at = f->t;
        s->pulse_x = fx_randr(f, 0.0f, (float)s->pw);
        s->pulse_y = fx_randr(f, 0.0f, fx_storm_cloud_rows(f) * 0.7f);
        s->next_pulse = f->t + fx_randr(f, 1.2f, 4.5f) / (0.5f + f->level);
    }
    if (s->stopping && f->t > s->stopped_at + CLEAR_S) {
        bool any = false;
        for (int i = 0; i < STORM_DROPS && !any; i++) any = s->drop[i].live;
        for (int i = 0; i < STORM_SPLASHES && !any; i++) any = s->splash[i].life > 0.0f;
        if (!any) fx_set_phase(f, FX_OFF);
    }
}

static void storm_paint(struct fx *f, const struct backmux_snapshot *in, const struct backmux_snapshot *under,
                        struct backmux_snapshot *out) {
    (void)under;
    struct storm *s = f->st;
    float fade = s->stopping ? 1 - fx_smoothstep(0, CLEAR_S, f->t - s->stopped_at) : 1;
    if ((in->rows != s->dots.rows || in->cols != s->dots.cols) && !resize_storm(f, s, in)) return;
    float cov = cover(f, s), flash = fx_storm_stroke(s, f->t) * s->strength, since = f->t - s->bolt_at;
    float ember = !s->sheet && s->nbolt && since > 0.1f ? 1.0f - fx_clamp01((since - 0.1f) / STORM_SCORCH_S) : 0.0f;
    fx_storm_flash_paint(f, s, out, flash, ember);
    fx_dots_clear(&s->dots);
    if (f->weather) fx_rainbow_paint(f, out, bm_pool_has_water(s->pool), f->level, fade);
    fx_storm_clouds_paint(f, s, out, f->weather && !f->level ? 0 : cov, flash);
    static const float length[] = {1.5f, 3.0f, 5.5f};
    bool ice = f->sky.air == BM_ICE || f->sky.air == BM_SLEET;
    for (int i = 0; i < STORM_DROPS; i++) {
        const struct storm_drop *d = &s->drop[i];
        if (!d->live) continue;
        float len = length[d->layer] * (0.52f + 0.48f * s->surge);
        if (f->weather) len *= 0.45f + 0.9f * f->level;
        if (ice) len *= 0.4f;
        float lv = 0.5f;
        struct fx_rgb shade = water_quantum_color(d->mass, ice, flash, &lv);
        fx_dot_line(&s->dots, d->x, d->y, d->x - s->wind * len * 0.45f, d->y - len, shade, lv);
    }
    for (int i = 0; i < STORM_SPLASHES; i++) {
        const struct storm_splash *p = &s->splash[i];
        if (p->life <= 0.0f) continue;
        if (p->spark) {
            fx_dot(&s->dots, p->x, p->y, fx_lerp(EMBER, BOLT, p->life), fx_clamp01(p->life * 3.0f));
        } else {
            float lv = 0.4f;
            struct fx_rgb shade = water_quantum_color(p->mass, ice, flash, &lv);
            fx_dot(&s->dots, p->x, p->y, shade, lv * fx_clamp01(p->life * 4.0f));
        }
    }
    fx_storm_bolts_paint(f, s, &s->dots, flash, since);
    fx_water_paint(f, &s->water, &s->dots, out, s->glow, flash, fade);
    fx_rings_paint(f, &s->rings, in, out, s->water.cover, fade);
    for (size_t i = 0; i < (size_t)f->rows * f->cols; i++)
        if (in->cells[i].attrs & BACKMUX_ATTR_REVERSE) s->dots.bits[i] = 0;
    fx_dots_paint(f, &s->dots, out, 0.0f, 1.01f);
    const struct bm_sky_cell *stars = f->weather && !f->level ? NULL : fx_stars(f);
    for (int y = 0; stars && y < (f->rows + 1) / 2; y++) {
        for (int x = 0; x < f->cols; x++) {
            size_t i = (size_t)y * f->cols + x;
            if (!stars[i].dots || (s->water.cover && s->water.cover[i])) continue;
            if (y < STORM_CLOUD_MAX && fx_cloud_cover(s->layers[(size_t)y * s->pw + x / 2]) > 0.35f) continue;
            fx_star(f, out, y, x, &stars[i], fade * (1 - fx_clamp01(flash)));
        }
    }
    if (f->world) {
        obstacles(f, s, in);
        if (f->borders)
            for (int i = 0; i < f->cols * f->rows; i++)
                if (f->borders[i]) s->solid[i] = BM_GLYPH_SEALED;
    }
}

bool fx_drain(struct fx *f, int left, bool toggle, struct bm_outlet *state) {
    if (!f || !f->begun || f->ops != &fx_storm_ops) return false;
    if (left < 1) left = 1;
    struct storm *s = f->st;
    bool has = bm_pool_has_water(s->pool);
    if (!f->outlet.left && !has && f->drain_mode == BM_DRAIN_MANUAL) return false;
    if (toggle) {
        if (f->outlet.left) f->outlet = (struct bm_outlet){0};
        else f->outlet.left = left;
    } else if (f->outlet.left) {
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

const uint8_t *fx_storm_water_cover(const struct fx *f) {
    if (!f || !f->begun || f->ops != &fx_storm_ops) return NULL;
    const struct storm *s = f->st;
    return s ? s->water.cover : NULL;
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

float fx_test_impact(struct fx *f, const struct backmux_snapshot *in, int layer, bool full) {
    struct storm *s = f->st;
    rain_step(f, s, in, 0);
    if (full)
        for (int i = 0; i < STORM_SPLASHES; i++) s->splash[i] = (struct storm_splash){.life = 1, .spark = true};
    float mass = layer == 0 ? 0.125f : layer == 1 ? 0.5f : 1.0f;
    s->drop[0] = (struct storm_drop){2.5f, 2.5f, 2.0f, mass, (uint8_t)layer, true};
    s->sky_emitted += (double)mass;
    rain_step(f, s, in, 0);
    double airborne = 0.0;
    for (int i = 0; i < STORM_DROPS; i++)
        if (s->drop[i].live) airborne += s->drop[i].mass;
    for (int i = 0; i < STORM_SPLASHES; i++)
        if (s->splash[i].life > 0.0f && !s->splash[i].spark) airborne += s->splash[i].mass;
    return (float)(airborne + bm_pool_accounted_water(s->pool));
}

void fx_test_water_budget(const struct fx *f, double *sky_emitted, double *accounted) {
    const struct storm *s = f->st;
    double air = 0.0;
    for (int i = 0; i < STORM_DROPS; i++)
        if (s->drop[i].live) air += (double)s->drop[i].mass;
    for (int i = 0; i < STORM_SPLASHES; i++)
        if (s->splash[i].life > 0.0f && !s->splash[i].spark) air += (double)s->splash[i].mass;
    *sky_emitted = s->sky_emitted;
    *accounted = air + bm_pool_accounted_water(s->pool);
}
#endif
