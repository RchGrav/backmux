/* console/fx_lightning.c - storm cloud decks and branched lightning illumination. */
#include "fx_storm.h"
#include <math.h>
#include <stdlib.h>
#include <string.h>

#define CLOUD_SEED 0xc10du

static const struct fx_rgb FLASH = {0xd8, 0xe4, 0xff}, BOLT = {0xf4, 0xf6, 0xff},
                           AFTER = {0x7a, 0x5c, 0xd8}, EMBER = {0xff, 0x9a, 0x3c},
                           DUSK = {0x26, 0x2a, 0x36}, GLOW = {0x9c, 0xa4, 0xe0};

static float flicker(float u) {
    if (u < 0.0f) return 0.0f;
    if (u < 0.06f) return 0.5f;
    if (u < 0.10f) return 0.1f;
    if (u < 0.16f) return 0.8f;
    return fmaxf(0.0f, 0.8f * (1.0f - (u - 0.16f) / 0.3f));
}

float fx_storm_stroke(const struct storm *s, float t) {
    float u = t - s->bolt_at;
    if (s->nbolt == 0 || u < 0.0f) return 0.0f;
    if (u < 0.05f) return 0.85f;
    if (u < 0.10f) return 0.15f;
    if (u < 0.17f) return 1.0f;
    if (u < 0.21f) return 0.3f;
    if (u < 0.26f) return 0.8f;
    return fmaxf(0.0f, 0.6f * (1.0f - (u - 0.26f) / 0.35f));
}

float fx_storm_cloud_rows(const struct fx *f) {
    return fminf(fmaxf((float)f->rows * 0.3f, 2.0f), (float)STORM_CLOUD_MAX);
}

int fx_storm_cloud_alloc(struct storm *s, int rows, int cols) {
    s->pw = cols > 1 ? (cols + 1) / 2 : 1;
    size_t n = (size_t)s->pw * STORM_CLOUD_MAX * sizeof(*s->layers);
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

static void zigzag(struct fx *f, struct storm *s, float x0, float y0, float x1, float y1, int depth, float level) {
    if (depth == 0 || s->nbolt >= STORM_BOLT_MAX - 1) {
        if (s->nbolt < STORM_BOLT_MAX) s->bolt[s->nbolt++] = (struct storm_seg){x0, y0, x1, y1, level};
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

static void light_map(const struct fx *f, struct storm *s) {
    int w = s->pw, h = f->rows;
    memset(s->glow, 0, (size_t)w * h * sizeof(float));
    for (int i = 0; i < s->nbolt; i++) {
        const struct storm_seg *g = &s->bolt[i];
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
    if (x < 0.0f || y < 0.0f || px >= s->pw || (float)py >= ceilf(fx_storm_cloud_rows(f))) return 0.0f;
    return s->layers[(size_t)py * s->pw + px].front;
}

void fx_storm_strike(struct fx *f, struct storm *s) {
    float crows = fx_storm_cloud_rows(f);
    float x0 = fx_randr(f, 0.15f, 0.85f) * (float)f->cols * 2.0f;
    float x1 = x0 + fx_randr(f, -0.25f, 0.25f) * (float)f->cols * 2.0f;
    float y1 = fx_randr(f, 0.55f, 0.95f) * (float)f->rows * 4.0f;
    s->sheet = fx_randf(f) < 0.29f;
    s->strength = fx_randr(f, 0.66f, 1.0f);
    if (s->sheet) {
        x1 = x0 < f->cols ? f->cols * 1.9f : f->cols * 0.1f;
        y1 = crows * 2.4f;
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
    zigzag(f, s, x0, crows * 4.0f * fx_randr(f, 0.3f, 0.6f), x1, y1, 7, 1.0f);
    if (s->sheet) {
        for (int i = 0; i < s->nbolt; i++) {
            struct storm_seg *g = &s->bolt[i];
            g->y0 = fminf(crows * 4, g->y0 + 5 * sinf(g->x0 * 0.09f));
            g->y1 = fminf(crows * 4, g->y1 + 5 * sinf(g->x1 * 0.09f));
        }
    }
    light_map(f, s);
    s->bolt_at = f->t;
    s->next_bolt = f->strikes_driven ? 1e9f : f->t + fx_randr(f, 3.0f, 6.5f) / (0.65f + 0.35f * s->surge);
    if (s->sheet) return;
    if (hit_water_row >= 0) bm_pool_disturb(s->pool, hit_water_row, x / 2, 2.2f * s->strength, true);
    for (int k = 0, i = 0; k < 24 && i < STORM_SPLASHES; i++) {
        if (s->splash[i].life > 0.0f) continue;
        float a = fx_randr(f, -FX_PI * 0.95f, -FX_PI * 0.05f), v = fx_randr(f, 0.6f, 2.2f);
        s->splash[i] = (struct storm_splash){x1, y1, cosf(a) * v, sinf(a) * v, fx_randr(f, 0.4f, 0.9f), 0.0f, true};
        k++;
    }
}

void fx_storm_flash_paint(const struct fx *f, const struct storm *s, struct backmux_snapshot *out, float flash,
                          float ember) {
    if (flash == 0.0f && ember <= 0.0f) return;
    for (int r = 0; r < f->rows; r++)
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
}

void fx_storm_clouds_paint(const struct fx *f, struct storm *s, struct backmux_snapshot *out, float cov, float flash) {
    float crows = fx_storm_cloud_rows(f);
    int ph = (int)fminf(f->rows, ceilf(crows));
    memset(s->layers, 0, (size_t)s->pw * STORM_CLOUD_MAX * sizeof(*s->layers));
    if (cov <= 0.0f) return;
    float z = f->t * 0.04f, pulse = 0.7f * flicker(f->t - s->pulse_at);
    for (int py = 0; py < ph; py++) {
        float depth = ((float)py + 0.5f) / crows;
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

void fx_storm_bolts_paint(const struct fx *f, const struct storm *s, struct fx_dots *dots, float flash, float since) {
    if (!s->nbolt || since >= 0.26f + 0.35f + STORM_AFTER_S) return;
    bool lit = flash > 0.2f;
    float after = 1.0f - fx_clamp01((since - 0.26f) / (0.35f + STORM_AFTER_S));
    for (int i = 0; i < s->nbolt; i++) {
        const struct storm_seg *g = &s->bolt[i];
        struct fx_rgb c = lit ? fx_lerp(AFTER, BOLT, flash) : AFTER;
        float lv = lit ? g->level * flash : g->level * after * 0.5f;
        lv *= 1.0f - 0.85f * front_at(f, s, (g->x0 + g->x1) / 2.0f, (g->y0 + g->y1) / 2.0f);
        fx_dot_line(dots, g->x0, g->y0, g->x1, g->y1, c, lv);
    }
}
