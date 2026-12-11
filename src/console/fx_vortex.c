/* console/fx_vortex.c - a black hole swallows the frame; after fx_stop the
 * frame it is given bursts back out of it.
 *
 * Swallowing, about 4 s: a dark point opens in the center and grows. The
 * frame around it bends (gravitational lensing), twists into a spiral that
 * turns fastest near the hole, and falls inward, darkening and reddening
 * as it nears the edge. A tilted disk of glowing matter circles the hole,
 * brighter and hotter on the side coming toward the viewer, and the disk's
 * far side shows again as an arc over the top of the hole. A thin bright
 * ring marks the edge. Beyond the frame is a field of stars, bent the same
 * way. When the frame is gone the hole shrinks to a pulsing point and goes
 * out: FX_COVERED, with only the stars left.
 *
 * Bursting out (fx_stop), about 1.4 s: a shock ring races outward and
 * every cell of the newest frame flies from the center to its place along
 * a spiral, white-hot at first and cooling to its own colors.
 *
 * How: each cell of the screen is looked up backward. For a cell at
 * distance r from the center and angle a, the effect finds where in the
 * frame its light came from: farther out (lensing, r + L^2 / r, and the
 * fall), and turned (the twist). Why: drawing every cell from a source
 * leaves no gaps and no cell drawn twice, so the spiral stays smooth.
 *
 * Distances are measured with rows counted FX_ASPECT times, so the hole is
 * round. Sizes grow with the screen; times do not. */
#include "fx_internal.h"
#include <math.h>

#define T_OPEN 1.6f    /* the hole has opened to its first size */
#define T_SWALLOW 3.4f /* the hole has grown over the whole screen */
#define T_COLLAPSE 0.9f
#define T_BURST 1.4f
#define DISK_N 700
#define DISK_TILT 0.30f   /* how much of the disk's depth shows: 0 is edge-on */
#define STAR_SEED 0x5ea7u

static const struct fx_rgb VOID = {0x04, 0x05, 0x0a}, SHADOW = {0, 0, 0}, RING = {0xff, 0xf1, 0xd8},
                           REDSHIFT = {0x3a, 0x06, 0x00}, SHOCK = {0xd8, 0xe8, 0xff}, STAR = {0xc8, 0xd4, 0xff};

struct mote {
    float radius, phase, speed, heat;
};

struct vortex {
    struct fx_dots dots;
    struct mote disk[DISK_N];
    float cx, cy, rmax;
    float covered_at, burst_at; /* seconds since the start */
};

/* The hole opens to a first size, holds while the frame streams into it,
 * then grows over the whole screen; after that it collapses. */
static float hole_radius(const struct fx *f, const struct vortex *s) {
    float first = fmaxf(2.5f, s->rmax * 0.13f), all = s->rmax * 1.05f;
    if (f->phase != FX_RUNNING) return 0.0f;
    if (f->t < T_OPEN) return 0.6f + (first - 0.6f) * fx_ease_out_cubic(f->t / T_OPEN);
    if (f->t < T_SWALLOW) return first + (all - first) * fx_ease_in_cubic((f->t - T_OPEN) / (T_SWALLOW - T_OPEN));
    return all * (1.0f - fx_ease_in_out_sine((f->t - T_SWALLOW) / T_COLLAPSE));
}

static int vortex_begin(struct fx *f, const struct backmux_snapshot *in) {
    (void)in;
    struct vortex *s = f->st;
    if (fx_dots_init(&s->dots, f->rows, f->cols) != 0) return -1;
    s->cx = (float)f->cols / 2.0f, s->cy = (float)f->rows / 2.0f;
    s->rmax = hypotf(s->cx, s->cy * FX_ASPECT);
    for (int i = 0; i < DISK_N; i++) {
        float u = fx_randf(f);
        s->disk[i] = (struct mote){.radius = 1.4f + 2.2f * u * u, .phase = fx_randr(f, 0.0f, 2.0f * FX_PI),
                                   .heat = 1.0f - 0.55f * u + fx_randr(f, -0.08f, 0.08f)};
        s->disk[i].speed = 2.6f / powf(s->disk[i].radius, 1.5f); /* Kepler: slower farther out */
    }
    return 0;
}

static void vortex_release(struct fx *f) {
    fx_dots_free(&((struct vortex *)f->st)->dots);
}

static void vortex_end(struct fx *f) {
    struct vortex *s = f->st;
    s->burst_at = f->t;
    fx_set_phase(f, FX_ENDING);
}

static void vortex_step(struct fx *f, const struct backmux_snapshot *in) {
    struct vortex *s = f->st;
    if (in->rows != s->dots.rows || in->cols != s->dots.cols) { /* the screen changed size: measure again */
        fx_dots_free(&s->dots);
        if (fx_dots_init(&s->dots, in->rows, in->cols) != 0) {
            fx_set_phase(f, FX_OFF);
            return;
        }
        s->cx = (float)in->cols / 2.0f, s->cy = (float)in->rows / 2.0f;
        s->rmax = hypotf(s->cx, s->cy * FX_ASPECT);
    }
    float spin = f->phase == FX_RUNNING ? 1.0f + 3.0f * fx_smoothstep(T_SWALLOW - 0.5f, T_SWALLOW + T_COLLAPSE, f->t) : 1.0f;
    for (int i = 0; i < DISK_N; i++) s->disk[i].phase += s->disk[i].speed * spin * FX_STEP_S * 2.2f;
    if (f->phase == FX_RUNNING && f->t >= T_SWALLOW + T_COLLAPSE) {
        s->covered_at = f->t;
        fx_set_phase(f, FX_COVERED);
    }
}

/* Deep space at a place outside the frame: mostly dark, a star in about
 * one place of 40, each twinkling at its own pace. */
static struct backmux_cell space(const struct fx *f, int col, int row, float fade) {
    struct backmux_cell c = fx_blank();
    fx_set_bg(&c, fx_lerp(f->theme_bg, VOID, fade));
    uint32_t h = fx_hash3(STAR_SEED, col, row, 0);
    if ((h & 0xff) >= 7 || fade <= 0.0f) return c;
    static const uint32_t glyph[] = {0x00b7, '.', 0x2027, '*', '+', 0x00b7};
    float twinkle = 0.65f + 0.35f * sinf(f->t * (1.5f + (float)(h >> 28)) + (float)(h >> 8 & 0xff));
    c.ch = glyph[(h >> 8) % 6];
    fx_set_fg(&c, fx_lerp(VOID, STAR, fade * twinkle * (0.35f + 0.65f * (float)(h >> 16 & 0xff) / 255.0f)));
    return c;
}

/* Where the light at (x, y) from the center came from, as a cell of the
 * frame (sc, sr), for a hole of radius rs, at time t. */
static void source(const struct vortex *s, float x, float y, float rs, float t, int *sc, int *sr) {
    float r = hypotf(x, y), a = atan2f(y, x);
    /* The fall is strongest near the hole: what is close streams in first. */
    float lens = rs * 1.4f, ref = fmaxf(4.0f, rs * 2.0f), near = powf(ref / (r + ref), 1.5f);
    float fall = 1.0f + (0.25f + 1.6f * near) * fx_ease_in_cubic(t / T_SWALLOW) * 2.0f;
    float twist = 0.9f * t * t * near;
    float rr = (r + lens * lens / fmaxf(r, 0.01f)) * fall;
    *sc = (int)floorf(s->cx + rr * cosf(a + twist));
    *sr = (int)floorf(s->cy + rr * sinf(a + twist) / FX_ASPECT);
}

/* The disk, the arc of its far side over the hole, and the ring. The disk
 * keeps its size once the hole has opened, so a hole that grows past it
 * swallows it. When the hole collapses the disk shows again around it, a
 * little tighter, and shrinks with it at the end. */
static void draw_disk(const struct fx *f, struct vortex *s, float rs, float bright) {
    struct fx_dots *d = &s->dots;
    float k = f->t > T_SWALLOW ? fminf(rs, fmaxf(2.0f, s->rmax * 0.09f)) : fminf(rs, fmaxf(2.5f, s->rmax * 0.13f));
    for (int i = 0; i < DISK_N; i++) {
        const struct mote *m = &s->disk[i];
        float co = cosf(m->phase), si = sinf(m->phase);
        float x = m->radius * k * co, y = m->radius * k * si * DISK_TILT;
        float doppler = 1.0f - 0.55f * co; /* the side moving toward the viewer is brighter */
        struct fx_rgb c = fx_heat(fx_clamp01(0.35f + 0.6f * m->heat * doppler));
        if (hypotf(x, y) < rs * 0.98f && (si < 0.0f || m->radius * k < rs)) continue; /* inside, or behind, the hole */
        fx_dot(d, (s->cx + x) * 2.0f, (s->cy + y / FX_ASPECT) * 4.0f, c, bright * fx_clamp01(0.5f + 0.35f * doppler));
        if (si < 0.0f && m->radius * k > rs) { /* the far side, bent up over the top */
            float rl = rs * (1.25f + 0.22f * (m->radius - 1.45f));
            float lx = rl * co, ly = -sqrtf(fmaxf(0.0f, rl * rl - lx * lx));
            fx_dot(d, (s->cx + lx) * 2.0f, (s->cy + ly / FX_ASPECT) * 4.0f, c, bright * fx_clamp01(0.4f * doppler));
        }
    }
    int n = (int)(rs * 14.0f) + 24; /* the photon ring */
    for (int i = 0; i < n; i++) {
        float a = 2.0f * FX_PI * (float)i / (float)n, rr = rs * 1.06f;
        fx_dot(d, (s->cx + rr * cosf(a)) * 2.0f, (s->cy + rr * sinf(a) / FX_ASPECT) * 4.0f, RING,
               bright * (0.75f - 0.25f * cosf(a)));
    }
}

static void paint_swallow(struct fx *f, struct vortex *s, const struct backmux_snapshot *in,
                          struct backmux_snapshot *out) {
    float rs = hole_radius(f, s), t = fminf(f->t, T_SWALLOW);
    for (int row = 0; row < f->rows; row++)
        for (int col = 0; col < f->cols; col++) {
            float x = (float)col + 0.5f - s->cx, y = ((float)row + 0.5f - s->cy) * FX_ASPECT;
            float r = hypotf(x, y);
            struct backmux_cell *d = fx_at(out, row, col);
            if (r < rs) { /* the shadow: no light comes back */
                *d = fx_blank();
                fx_set_bg(d, SHADOW);
                continue;
            }
            int sc, sr;
            source(s, x, y, rs, t, &sc, &sr);
            const struct backmux_cell *src = f->t < T_SWALLOW ? fx_get(in, sr, sc) : NULL; /* after: only space */
            if (src && src->width == 0 && sc > 0) src = fx_get(in, sr, sc - 1);
            *d = src ? *src : space(f, sc, sr, fx_smoothstep(0.0f, 1.0f, f->t));
            if (src && d->width == 2) *d = fx_blank(); /* a wide character cannot be bent in half */
            if (src) { /* the frame's edges thin out into space, so its outline does not show */
                int edge = sc < sr ? sc : sr;
                if (f->cols - 1 - sc < edge) edge = f->cols - 1 - sc;
                if (f->rows - 1 - sr < edge) edge = f->rows - 1 - sr;
                float fade = (1.0f - fx_smoothstep(0.0f, 4.0f, (float)edge)) * fx_smoothstep(0.2f, 1.2f, f->t);
                float dusk = fx_smoothstep(0.2f, 1.6f, f->t); /* the frame's background turns to space */
                fx_tint(f, d, VOID, fade, fmaxf(fade, dusk));
            }
            float z = fx_smoothstep(rs * 3.0f, rs * 1.02f, r); /* redshift toward the edge */
            fx_tint(f, d, REDSHIFT, 0.85f * z, 0.3f * z * z);
        }
    fx_dots_clear(&s->dots);
    float bright = fx_smoothstep(0.15f, 1.2f, f->t);
    if (rs > 0.3f) draw_disk(f, s, rs, bright);
    fx_dots_paint(f, &s->dots, out, 0.25f, 0.0f);
    if (f->t > T_SWALLOW) { /* the collapse: a point pulsing as it shrinks */
        static const uint32_t pulse[] = {0x25e6, 0x25ce, 0x25c9, 0x25cf, 0x25c9, 0x25ce};
        float u = (f->t - T_SWALLOW) / T_COLLAPSE;
        fx_glyph(out, (int)s->cy, (int)s->cx, pulse[(int)(f->t * 18.0f) % 6], fx_lerp(RING, (struct fx_rgb){255, 255, 255}, u),
                 &SHADOW);
    }
}

static void paint_covered(const struct fx *f, const struct vortex *s, struct backmux_snapshot *out) {
    for (int row = 0; row < f->rows; row++)
        for (int col = 0; col < f->cols; col++) *fx_at(out, row, col) = space(f, col, row, 1.0f);
    float glint = 1.0f - fx_clamp01((f->t - s->covered_at) / 0.5f); /* what is left of the flash */
    if (glint > 0.0f) fx_glyph(out, (int)s->cy, (int)s->cx, 0x00b7, fx_lerp(VOID, RING, glint), NULL);
}

/* The burst: the newest frame's cells fly out to their places. */
static void paint_burst(struct fx *f, struct vortex *s, const struct backmux_snapshot *in,
                        struct backmux_snapshot *out) {
    float u = (f->t - s->burst_at) / T_BURST;
    float settle = fx_smoothstep(0.25f, 0.95f, u);
    for (int row = 0; row < f->rows; row++)
        for (int col = 0; col < f->cols; col++) *fx_at(out, row, col) = space(f, col, row, 1.0f - settle);
    for (int row = 0; row < f->rows; row++)
        for (int col = 0; col < f->cols; col++) {
            const struct backmux_cell *c = fx_get(in, row, col);
            bool colored = !(c->flags & BACKMUX_CELL_BG_DEFAULT) || (c->attrs & BACKMUX_ATTR_REVERSE);
            if (c->width == 0 || (!fx_has_text(c) && !colored)) continue;
            uint32_t h = fx_hash3(0xb005u, col, row, 0);
            float delay = 0.12f * (float)(h & 0xff) / 255.0f, span = 0.62f + 0.2f * (float)(h >> 8 & 0xff) / 255.0f;
            float k = fx_clamp01((u * T_BURST - delay) / (span * T_BURST));
            if (k <= 0.0f) continue;
            float e = fx_ease_out_expo(k), turn = (1.0f - e) * 2.2f;
            float hx = (float)col + 0.5f - s->cx, hy = ((float)row + 0.5f - s->cy) * FX_ASPECT;
            float x = (hx * cosf(turn) - hy * sinf(turn)) * e, y = (hx * sinf(turn) + hy * cosf(turn)) * e;
            int pc = (int)floorf(s->cx + x), pr = (int)floorf(s->cy + y / FX_ASPECT);
            if (!fx_at(out, pr, pc)) continue;
            fx_place(out, pr, pc, c);
            float cool = fx_smoothstep(0.2f, 1.0f, k);
            fx_tint(f, fx_at(out, pr, pc), fx_heat(1.0f - 0.7f * k), 1.0f - cool, 0.08f * (1.0f - cool));
        }
    fx_dots_clear(&s->dots);
    float wave = fx_clamp01(u / 0.45f);
    if (wave < 1.0f) {
        float rr = fx_ease_out_cubic(wave) * s->rmax * 1.15f;
        int n = (int)(rr * 8.0f) + 16;
        for (int i = 0; i < n; i++) {
            float a = 2.0f * FX_PI * (float)i / (float)n;
            fx_dot(&s->dots, (s->cx + rr * cosf(a)) * 2.0f, (s->cy + rr * sinf(a) / FX_ASPECT) * 4.0f, SHOCK, 1.0f - wave);
        }
    }
    fx_dots_paint(f, &s->dots, out, 0.15f, 0.0f);
    if (u >= 1.0f) fx_set_phase(f, FX_OFF);
}

static void vortex_paint(struct fx *f, const struct backmux_snapshot *in, const struct backmux_snapshot *under,
                         struct backmux_snapshot *out) {
    (void)under;
    struct vortex *s = f->st;
    if (f->phase == FX_RUNNING) paint_swallow(f, s, in, out);
    else if (f->phase == FX_COVERED) paint_covered(f, s, out);
    else paint_burst(f, s, in, out);
}

static bool vortex_busy(const struct fx *f) {
    const struct vortex *s = f->st;
    return f->phase != FX_COVERED || f->t - s->covered_at < 0.6f;
}

const struct fx_ops fx_vortex_ops = {
    .name = "vortex",
    .state_size = sizeof(struct vortex),
    .begin = vortex_begin,
    .end = vortex_end,
    .step = vortex_step,
    .paint = vortex_paint,
    .busy = vortex_busy,
    .release = vortex_release,
};
