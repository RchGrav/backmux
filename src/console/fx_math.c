/* console/fx_math.c - random numbers, easing curves, noise, and colors. */
#include "fx_internal.h"
#include <math.h>

uint32_t fx_rand(struct fx *f) {
    uint32_t x = f->rng;
    x ^= x << 13;
    x ^= x >> 17;
    x ^= x << 5;
    return f->rng = x;
}

float fx_randf(struct fx *f) {
    return (float)(fx_rand(f) >> 8) / (float)(1u << 24);
}

float fx_randr(struct fx *f, float lo, float hi) {
    return lo + (hi - lo) * fx_randf(f);
}

int fx_randi(struct fx *f, int lo, int hi) {
    if (hi <= lo) return lo;
    return lo + (int)(fx_rand(f) % (uint32_t)(hi - lo + 1));
}

float fx_clamp01(float v) {
    return v < 0.0f ? 0.0f : v > 1.0f ? 1.0f : v;
}

float fx_smoothstep(float e0, float e1, float v) {
    float t = fx_clamp01((v - e0) / (e1 - e0));
    return t * t * (3.0f - 2.0f * t);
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

uint32_t fx_hash3(uint32_t seed, int x, int y, int z) {
    uint32_t h = seed ^ (uint32_t)x * 0x8da6b343u ^ (uint32_t)y * 0xd8163841u ^ (uint32_t)z * 0xcb1ab31fu;
    h ^= h >> 16;
    h *= 0x7feb352du;
    h ^= h >> 15;
    h *= 0x846ca68bu;
    h ^= h >> 16;
    return h;
}

static float corner(uint32_t seed, int x, int y, int z) {
    return (float)(fx_hash3(seed, x, y, z) >> 8) / (float)(1u << 24);
}

float fx_noise3(uint32_t seed, float x, float y, float z) {
    float fx0 = floorf(x), fy0 = floorf(y), fz0 = floorf(z);
    int x0 = (int)fx0, y0 = (int)fy0, z0 = (int)fz0;
    float u = x - fx0, v = y - fy0, w = z - fz0;
    u = u * u * (3.0f - 2.0f * u), v = v * v * (3.0f - 2.0f * v), w = w * w * (3.0f - 2.0f * w);
    float r[2];
    for (int k = 0; k < 2; k++) {
        float a = corner(seed, x0, y0, z0 + k), b = corner(seed, x0 + 1, y0, z0 + k);
        float c = corner(seed, x0, y0 + 1, z0 + k), d = corner(seed, x0 + 1, y0 + 1, z0 + k);
        float top = a + (b - a) * u, bottom = c + (d - c) * u;
        r[k] = top + (bottom - top) * v;
    }
    return r[0] + (r[1] - r[0]) * w;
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

struct fx_rgb fx_lerp(struct fx_rgb a, struct fx_rgb b, float t) {
    t = fx_clamp01(t);
    return (struct fx_rgb){
        (uint8_t)lroundf((float)a.r + ((float)b.r - (float)a.r) * t),
        (uint8_t)lroundf((float)a.g + ((float)b.g - (float)a.g) * t),
        (uint8_t)lroundf((float)a.b + ((float)b.b - (float)a.b) * t),
    };
}

static uint8_t clamp8(float v) {
    return v <= 0.0f ? 0 : v >= 255.0f ? 255 : (uint8_t)lroundf(v);
}

struct fx_rgb fx_scale(struct fx_rgb c, float k) {
    return (struct fx_rgb){clamp8((float)c.r * k), clamp8((float)c.g * k), clamp8((float)c.b * k)};
}

struct fx_rgb fx_add(struct fx_rgb a, struct fx_rgb b, float k) {
    return (struct fx_rgb){clamp8((float)a.r + (float)b.r * k), clamp8((float)a.g + (float)b.g * k),
                           clamp8((float)a.b + (float)b.b * k)};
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
    return (struct fx_rgb){clamp8(r * 255.0f), clamp8(g * 255.0f), clamp8(b * 255.0f)};
}

struct fx_rgb fx_heat(float t) {
    static const struct fx_rgb ramp[] = {{0x20, 0x02, 0x00}, {0x7a, 0x0c, 0x00}, {0xd2, 0x3a, 0x00},
                                         {0xff, 0x80, 0x10}, {0xff, 0xc8, 0x40}, {0xff, 0xf4, 0xb0},
                                         {0xff, 0xff, 0xff}};
    const int n = (int)(sizeof(ramp) / sizeof(ramp[0]));
    float at = fx_clamp01(t) * (float)(n - 1);
    int i = (int)at < n - 1 ? (int)at : n - 2;
    return fx_lerp(ramp[i], ramp[i + 1], at - (float)i);
}
