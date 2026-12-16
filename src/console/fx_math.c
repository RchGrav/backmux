/* console/fx_math.c - random numbers, easing curves, noise, and colors. */
#include "fx_internal.h"
#include <math.h>

int fx_randi(struct fx *f, int lo, int hi) {
    if (hi <= lo) return lo;
    return lo + (int)(fx_rand(f) % (uint32_t)(hi - lo + 1));
}

float fx_ease_out_cubic(float t) {
    t = 1.0f - fx_clamp01(t);
    return 1.0f - t * t * t;
}

float fx_ease_in_cubic(float t) {
    t = fx_clamp01(t);
    return t * t * t;
}

float fx_ease_out_expo(float t) {
    t = fx_clamp01(t);
    return t >= 1.0f ? 1.0f : 1.0f - powf(2.0f, -10.0f * t);
}

float fx_ease_in_expo(float t) {
    t = fx_clamp01(t);
    return t <= 0.0f ? 0.0f : powf(2.0f, 10.0f * t - 10.0f);
}

/* Past 1 by about 10 % before settling: an overshoot. */
float fx_ease_out_back(float t) {
    const float c1 = 1.70158f, c3 = c1 + 1.0f;
    float u = fx_clamp01(t) - 1.0f;
    return 1.0f + c3 * u * u * u + c1 * u * u;
}

float fx_ease_in_out_sine(float t) {
    return -(cosf(FX_PI * fx_clamp01(t)) - 1.0f) / 2.0f;
}

static float corner(uint32_t seed, int x, int y, int z) {
    return (float)(fx_hash3(seed, x, y, z) >> 8) / (float)(1u << 24);
}

/* The noise at (x, y, z), with l the lattice cell of the place asked for
 * last, or not known. */
static float noise_in(struct fx_lattice *l, uint32_t seed, float x, float y, float z) {
    int x0 = fx_floor(x), y0 = fx_floor(y), z0 = fx_floor(z);
    float fx0 = (float)x0, fy0 = (float)y0, fz0 = (float)z0;
    if (!l->known || l->seed != seed || l->x0 != x0 || l->y0 != y0 || l->z0 != z0) {
        for (int k = 0; k < 2; k++) {
            l->corner[k * 4] = corner(seed, x0, y0, z0 + k), l->corner[k * 4 + 1] = corner(seed, x0 + 1, y0, z0 + k);
            l->corner[k * 4 + 2] = corner(seed, x0, y0 + 1, z0 + k), l->corner[k * 4 + 3] = corner(seed, x0 + 1, y0 + 1, z0 + k);
        }
        l->known = true, l->seed = seed, l->x0 = x0, l->y0 = y0, l->z0 = z0;
    }
    float u = x - fx0, v = y - fy0, w = z - fz0;
    u = u * u * (3.0f - 2.0f * u), v = v * v * (3.0f - 2.0f * v), w = w * w * (3.0f - 2.0f * w);
    float r[2];
    for (int k = 0; k < 2; k++) {
        float a = l->corner[k * 4], b = l->corner[k * 4 + 1], c = l->corner[k * 4 + 2], d = l->corner[k * 4 + 3];
        float top = a + (b - a) * u, bottom = c + (d - c) * u;
        r[k] = top + (bottom - top) * v;
    }
    return r[0] + (r[1] - r[0]) * w;
}

float fx_noise3(uint32_t seed, float x, float y, float z) {
    struct fx_lattice l;
    l.known = false;
    return noise_in(&l, seed, x, y, z);
}

float fx_fbm3_run(struct fx_noise_run *run, uint32_t seed, float x, float y, float z, int octaves) {
    float sum = 0.0f, amp = 0.5f, total = 0.0f;
    for (int i = 0; i < octaves; i++) {
        struct fx_lattice none, *l = i < FX_RUN_OCTAVES ? &run->octave[i] : &none;
        none.known = false;
        sum += amp * noise_in(l, seed + (uint32_t)i * 101u, x, y, z);
        total += amp;
        x *= 2.03f, y *= 2.03f, z *= 2.03f;
        amp *= 0.5f;
    }
    return total > 0.0f ? sum / total : 0.0f;
}

float fx_fbm3(uint32_t seed, float x, float y, float z, int octaves) {
    float sum = 0.0f, amp = 0.5f, total = 0.0f;
    for (int i = 0; i < octaves; i++) {
        sum += amp * fx_noise3(seed + (uint32_t)i * 101u, x, y, z);
        total += amp;
        x *= 2.03f, y *= 2.03f, z *= 2.03f;
        amp *= 0.5f;
    }
    return total > 0.0f ? sum / total : 0.0f;
}

struct fx_rgb fx_scale(struct fx_rgb c, float k) {
    return (struct fx_rgb){fx_clamp8((float)c.r * k), fx_clamp8((float)c.g * k), fx_clamp8((float)c.b * k)};
}

struct fx_rgb fx_hue(float h) {
    h = (h - floorf(h)) * 6.0f;
    float x = 1.0f - fabsf(fmodf(h, 2.0f) - 1.0f);
    float r = 0, g = 0, b = 0;
    switch ((int)h) {
    case 0: r = 1, g = x; break;
    case 1: r = x, g = 1; break;
    case 2: g = 1, b = x; break;
    case 3: g = x, b = 1; break;
    case 4: r = x, b = 1; break;
    default: r = 1, b = x; break;
    }
    return (struct fx_rgb){fx_clamp8(r * 255.0f), fx_clamp8(g * 255.0f), fx_clamp8(b * 255.0f)};
}

/* Both skies use the same drifting deck and faster, warped foreground. */
struct fx_cloud fx_cloud_sample(struct fx_cloud_row *row, int px, int py, float depth,
                                float cov, float drift, float z) {
    const uint32_t seed = 0xc10du;
    float thin = 0.25f * (1.0f - cov);
    float bx = ((float)px - drift * 0.25f) * 0.09f, nx = ((float)px - drift * 0.5f) * 0.14f;
    float back = fx_smoothstep(0.3f + 0.3f * depth + thin, 0.6f + 0.3f * depth + thin,
                               fx_fbm3_run(&row->far_run, seed, bx, (float)py * 0.09f, z, 3));
    float warp = fx_fbm3_run(&row->warp_run, seed + 7u, nx * 0.5f, (float)py * 0.07f, z, 2) - 0.5f;
    float near = fx_smoothstep(0.45f + 0.35f * depth + thin, 0.65f + 0.35f * depth + thin,
                               fx_fbm3_run(&row->near_run, seed + 1u, nx + warp * 1.5f, (float)py * 0.14f + warp * 0.5f,
                                           z * 1.3f, 3));
    return (struct fx_cloud){back * cov, near * cov};
}
