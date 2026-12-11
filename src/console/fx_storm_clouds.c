/* console/fx_storm_clouds.c - volumetric parallax clouds for the storm effect.
 *
 * Three independently drifting fBM cloud-density layers establish depth:
 * back and mid decks behind/around the lightning channel, and a faster
 * foreground layer that partially occludes the bolt and catches backlit rim
 * glow. Between flashes the clouds stay subtle overcast; when lightning fires,
 * localized scattering along the bolt segments reveals the layered cloudscape. */
#include "fx_internal.h"
#include <math.h>

#define MAX_EMITTERS 28
#define LIGHT_PAD 36.0f
#define LIGHT_RADIUS2 76.0f

static const struct fx_rgb SKY_DEEP = {0x04, 0x07, 0x10}, CLOUD_DARK = {0x12, 0x1a, 0x2c},
                           CLOUD_SHADOW = {0x07, 0x0b, 0x16}, CLOUD_LIT = {0x7c, 0x9c, 0xd8},
                           FLASH = {0xd8, 0xe4, 0xff}, CLOUD_AFTER = {0x6c, 0x52, 0xc4}, EMBER = {0xff, 0x9a, 0x3c};

struct emitter {
    float cx, cy, level;
};

struct bolt_light {
    struct emitter pt[MAX_EMITTERS];
    int n;
    float min_c, max_c, min_r, max_r;
};

static float deck_weight(int rows, float row, float fade_start, float fade_end, float floor_drop) {
    float ynorm = rows > 1 ? fx_clamp01(row / (float)(rows - 1)) : 0.0f;
    return 1.0f - fx_smoothstep(fade_start, fade_end, ynorm) * floor_drop;
}

static float sample_layer(uint32_t seed, float col, float row, float drift, float t, float sx, float sy, float speed,
                          float zrate, float lo, float hi) {
    float n = fx_fbm3(seed, col * sx - drift * speed, row * sy, t * zrate, 2);
    return fx_smoothstep(lo, hi, n);
}

float fx_storm_cloud_front(const struct fx *f, float drift, float col, float row) {
    float w = deck_weight(f->rows, row, 0.08f, 0.85f, 0.72f);
    return sample_layer(0x303u, col, row, drift, f->t, 0.082f, 0.195f, 1.15f, 0.11f, 0.40f, 0.84f) * w;
}

static void build_bolt_light(struct bolt_light *bl, const struct fx_bolt_seg *bolt, int nbolt) {
    bl->n = 0;
    if (!bolt || nbolt <= 0) return;
    int stride = (nbolt + MAX_EMITTERS - 1) / MAX_EMITTERS;
    if (stride < 1) stride = 1;
    for (int i = 0; i < nbolt && bl->n < MAX_EMITTERS; i += stride) {
        float cx = (bolt[i].x0 + bolt[i].x1) * 0.25f;
        float cy = (bolt[i].y0 + bolt[i].y1) * 0.125f;
        if (bl->n == 0) {
            bl->min_c = bl->max_c = cx;
            bl->min_r = bl->max_r = cy;
        } else {
            if (cx < bl->min_c) bl->min_c = cx;
            if (cx > bl->max_c) bl->max_c = cx;
            if (cy < bl->min_r) bl->min_r = cy;
            if (cy > bl->max_r) bl->max_r = cy;
        }
        bl->pt[bl->n++] = (struct emitter){cx, cy, bolt[i].level};
    }
    bl->min_c -= LIGHT_PAD;
    bl->max_c += LIGHT_PAD;
    bl->min_r -= LIGHT_PAD / FX_ASPECT;
    bl->max_r += LIGHT_PAD / FX_ASPECT;
}

static float bolt_proximity(const struct bolt_light *bl, float col, float row) {
    if (bl->n == 0) return 0.0f;
    if (col < bl->min_c || col > bl->max_c || row < bl->min_r || row > bl->max_r) return 0.0f;
    float best = 0.0f;
    for (int i = 0; i < bl->n; i++) {
        float dx = col - bl->pt[i].cx;
        float dy = (row - bl->pt[i].cy) * FX_ASPECT;
        float v = bl->pt[i].level / (1.0f + (dx * dx + dy * dy) / LIGHT_RADIUS2);
        if (v > best) best = v;
    }
    return best;
}

void fx_storm_clouds_paint(const struct fx *f, const struct fx_storm_sky *sky, struct backmux_snapshot *out) {
    struct bolt_light bl;
    bool has_bolt = sky->nbolt > 0 && (sky->flash > 0.0f || sky->after > 0.0f);
    build_bolt_light(&bl, has_bolt ? sky->bolt : NULL, has_bolt ? sky->nbolt : 0);

    for (int r = 0; r < f->rows; r++) {
        float rf = (float)r;
        float back_w = deck_weight(f->rows, rf, 0.15f, 0.95f, 0.60f);
        float front_w = deck_weight(f->rows, rf, 0.08f, 0.85f, 0.72f);
        for (int c = 0; c < f->cols; c++) {
            struct backmux_cell *d = fx_at(out, r, c);
            if (!d) continue;
            float cf = (float)c;

            float c0 = sample_layer(0x101u, cf, rf, sky->drift, f->t, 0.032f, 0.085f, 0.35f, 0.04f, 0.30f, 0.78f) * back_w;
            float c1 = sample_layer(0x202u, cf, rf, sky->drift, f->t, 0.052f, 0.135f, 0.70f, 0.07f, 0.34f, 0.80f) * back_w;
            float c2 = sample_layer(0x303u, cf, rf, sky->drift, f->t, 0.082f, 0.195f, 1.15f, 0.11f, 0.40f, 0.84f) * front_w;

            if (sky->dark > 0.0f) {
                float cover = fx_clamp01(c0 * 0.45f + c1 * 0.40f + c2 * 0.35f);
                struct fx_rgb overcast = fx_lerp(SKY_DEEP, CLOUD_DARK, cover);
                fx_tint(f, d, overcast, sky->dark * (0.20f + 0.26f * cover), sky->dark * (0.32f + 0.40f * cover));
            }

            float hit_near = 0.0f;
            if (sky->nbolt > 0 && (sky->flash > 0.0f || sky->scorch > 0.0f)) {
                hit_near = fx_clamp01(1.0f - hypotf(cf - sky->hit_x, (rf - sky->hit_y) * FX_ASPECT) / 30.0f);
            }

            float bolt_glow = has_bolt ? bolt_proximity(&bl, cf, rf) : 0.0f;
            float rim = c2 * (1.0f - 0.55f * c2) * bolt_glow;

            if (sky->flash > 0.0f) {
                float transmit = 1.0f - 0.55f * c2;
                float back_lit = (c0 * 0.55f + c1 * 0.85f) * bolt_glow;
                float global_flash = sky->flash * (0.07f + 0.24f * hit_near);
                float cloud_flash = sky->flash * (back_lit * transmit * 0.90f + rim * 0.65f + bolt_glow * 0.28f * transmit);
                struct fx_rgb lit_col = fx_lerp(CLOUD_LIT, FLASH, fx_clamp01(bolt_glow * transmit));
                fx_light(f, d, lit_col, global_flash + cloud_flash * 0.75f, global_flash * 0.32f + cloud_flash * 0.68f);

                float core = fx_smoothstep(0.55f, 0.92f, c2) * sky->flash * bolt_glow;
                if (core > 0.0f) fx_tint(f, d, CLOUD_SHADOW, core * 0.22f, core * 0.35f);
            } else if (sky->after > 0.0f && bolt_glow > 0.0f) {
                float linger = sky->after * (c0 * 0.35f + c1 * 0.50f + rim * 0.40f) * bolt_glow;
                if (linger > 0.0f) fx_light(f, d, CLOUD_AFTER, linger * 0.35f, linger * 0.32f);
            }

            if (sky->scorch > 0.0f && hit_near > 0.0f && fx_has_text(d)) {
                fx_tint(f, d, EMBER, 0.9f * sky->scorch * hit_near * hit_near, 0.0f);
            }
        }
    }
}
