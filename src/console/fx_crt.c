/* console/fx_crt.c - an old picture tube switching on (crt-on) and off
 * (crt-off): for a terminal attaching and detaching.
 *
 * crt-on, about 1.6 s: the glass is dark. A point of light appears in the
 * center, stretches into a line across the screen, and the line opens
 * into the picture, past full height and back. The picture starts washed
 * out and too bright and settles as the tube warms. The degaussing coil
 * swirls colored blotches through it and shakes the rows sideways; snow
 * fades; the picture rolls once before the vertical hold locks it; and a
 * faint bright bar rolls down. Then the effect ends by itself.
 *
 * crt-off, about 1.2 s: the picture flares, collapses top and bottom into
 * a bright line, the line shrinks into a point, and the point fades the way
 * phosphor does, and the glass with it into the terminal's background.
 * Then the phase is FX_COVERED, the background shown, until fx_stop.
 *
 * Both draw the beam on a pixel canvas (two pixels a cell, about square),
 * so the line and the point are finer than a row. Both ignore under: a
 * tube that is off shows dark glass, not a picture. */
#include "fx_internal.h"
#include <math.h>
#include <string.h>

#define ON_DOT 0.10f   /* the point appears */
#define ON_LINE 0.27f  /* the line has reached the edges */
#define ON_OPEN 0.62f  /* the picture has opened */
#define ON_ROLL 0.70f  /* the picture starts its one roll */
#define ON_ROLL_S 0.45f
#define ON_END 1.60f
#define OFF_FLARE 0.07f
#define OFF_FOLD 0.30f /* the picture is a line */
#define OFF_LINE 0.46f /* the line is a point */
#define OFF_END 1.25f

static const struct fx_rgb GLASS = {0x0b, 0x0e, 0x0c}, BEAM = {0xe6, 0xf0, 0xff}, PHOSPHOR = {0x9c, 0xc8, 0xb8},
                           WHITE = {0xff, 0xff, 0xff};

struct crt {
    struct fx_pixels px;
};

static int crt_begin(struct fx *f, const struct backmux_snapshot *in) {
    (void)in;
    return fx_pixels_init(&((struct crt *)f->st)->px, f->rows, f->cols);
}

static void crt_release(struct fx *f) {
    fx_pixels_free(&((struct crt *)f->st)->px);
}

/* The dark glass: blank cells, k of the way from the terminal's background
 * to the tube's color. */
static void glass(const struct fx *f, struct backmux_snapshot *out, float k) {
    struct backmux_cell d = fx_blank(); /* every cell of the glass is this cell */
    fx_tint(f, &d, GLASS, k, k);
    size_t n = (size_t)out->rows * out->cols;
    for (size_t i = 0; i < n; i++) out->cells[i] = d;
}

/* The picture squeezed into a band half rows tall around the middle (in
 * rows, may be less than one), lit by bloom, and rolled up by roll rows
 * (the picture wraps; the row where it wraps is the dark blanking bar).
 * Rows outside the band are glass. */
static void band(const struct fx *f, const struct backmux_snapshot *in, struct backmux_snapshot *out, float half,
                 float bloom, float glow, int roll) {
    float mid = (float)f->rows / 2.0f;
    struct fx_ramp lit; /* the bloom: the same light for every cell of the picture */
    lit.made = false;
    fx_light_ramp(&lit, WHITE, bloom, glow);
    for (int r = 0; r < f->rows; r++) {
        float y = (float)r + 0.5f - mid; /* from the middle, in rows */
        if (fabsf(y) > half || half < 0.5f) continue;
        int src = (int)floorf(mid + y * mid / half);
        if (src < 0 || src >= f->rows) continue;
        if (roll) {
            src = (src + roll) % f->rows;
            if (src == 0) continue; /* the blanking bar */
        }
        for (int c = 0; c < f->cols; c++) {
            struct backmux_cell *d = fx_at(out, r, c);
            *d = *fx_get(in, src, c);
            fx_ramp_cell(f, &lit, d);
        }
    }
}

/* The beam as a line half_w columns each side of the center, at pixel row y,
 * with a glow above and below it. */
static void beam_line(struct fx_pixels *px, float y, float half_w, float level) {
    float cx = (float)px->cols / 2.0f;
    for (int x = 0; x < px->cols; x++) {
        float edge = fx_smoothstep(half_w + 0.5f, half_w - 3.0f, fabsf((float)x + 0.5f - cx));
        if (edge <= 0.0f) continue;
        int yi = (int)floorf(y);
        float offset = y - yi;
        float power = level * edge;
        /* Split the core between scan lines. The blue and green phosphors
         * leave different fringes as the beam crosses a row. */
        for (int k = -4; k <= 5; k++) {
            float dy = k - offset;
            float core = fmaxf(0, 1 - fabsf(dy));
            float halo = 0.60f / (1 + 1.65f * dy * dy);
            struct fx_rgb tint = dy < 0 ? (struct fx_rgb){104, 145, 255} : (struct fx_rgb){65, 255, 194};
            fx_pixel(px, x, yi + k, fx_lerp(tint, BEAM, core), power * (core + (1 - core) * halo));
        }
    }
}

/* A round point of light of the given radius in pixels, white at its core. */
static void beam_dot(struct fx_pixels *px, float radius, float level, struct fx_rgb tint) {
    float cx = (float)px->cols / 2.0f, cy = (float)px->rows; /* the pixel rows are twice the cell rows */
    int reach = (int)ceilf(radius * 3.0f);
    for (int y = (int)cy - reach; y <= (int)cy + reach; y++)
        for (int x = (int)cx - reach; x <= (int)cx + reach; x++) {
            float dx = (float)x + 0.5f - cx, dy = (float)y + 0.5f - cy;
            float a = level * expf(-(dx * dx + dy * dy) / (radius * radius));
            fx_pixel(px, x, y, fx_lerp(tint, WHITE, a), a);
        }
}

/* ---- crt-on --------------------------------------------------------------- */

/* The coil's blotches: slow color noise across the screen, with each row
 * pushed sideways, both fading by k. */
static void degauss(const struct fx *f, struct backmux_snapshot *out, float k) {
    if (k <= 0.0f) return;
    struct fx_noise_run run = {0}; /* the blotches are wide: neighboring cells share their noise's lattice */
    for (int r = 0; r < out->rows; r++) {
        int shift = (int)lroundf(1.8f * k * sinf((float)r * 0.55f + f->t * 38.0f));
        struct backmux_cell line[512];
        int n = out->cols < 512 ? out->cols : 512;
        memcpy(line, &out->cells[(size_t)r * out->cols], (size_t)n * sizeof(line[0]));
        for (int c = 0; c < n; c++) {
            int s = c - shift;
            struct backmux_cell *d = fx_at(out, r, c);
            *d = s >= 0 && s < n ? line[s] : fx_blank();
            float h = fx_fbm3_run(&run, 0xc0117u, (float)c * 0.045f, (float)r * 0.09f, f->t * 1.6f, 2);
            float amt = k * fx_smoothstep(0.42f, 0.75f, h);
            /* no blotch here: fx_tint would leave the cell as it is, so its hue is not needed */
            if (0.55f * amt < FX_LIGHT_MIN && 0.22f * amt < FX_LIGHT_MIN) continue;
            fx_tint(f, d, fx_hue(h * 2.3f + f->t * 0.4f), 0.55f * amt, 0.22f * amt);
        }
    }
}

static void crt_on_paint(struct fx *f, const struct backmux_snapshot *in, const struct backmux_snapshot *under,
                         struct backmux_snapshot *out) {
    struct crt *s = f->st;
    float t = f->t;
    fx_pixels_clear(&s->px);
    float warm = fx_smoothstep(ON_LINE, ON_END - 0.2f, t); /* the tube coming up to brightness */
    (void)under;
    glass(f, out, 0.9f * (1.0f - warm));
    if (t < ON_DOT) {
        beam_dot(&s->px, 0.6f + 1.6f * t / ON_DOT, fx_ease_out_cubic(t / ON_DOT), PHOSPHOR);
    } else if (t < ON_LINE) {
        float u = (t - ON_DOT) / (ON_LINE - ON_DOT);
        beam_line(&s->px, (float)f->rows, fx_ease_out_expo(u) * (float)f->cols / 2.0f + 1.0f, 1.0f);
        beam_dot(&s->px, 2.2f * (1.0f - u) + 0.5f, 1.0f - u, BEAM);
    } else {
        float u = (t - ON_LINE) / (ON_OPEN - ON_LINE);
        float half = fx_ease_out_back(u) * (float)f->rows / 2.0f;
        float bloom = 0.6f * (1.0f - fx_smoothstep(ON_LINE, ON_END, t)) + 0.2f * (1.0f - fx_clamp01(u));
        /* the vertical hold catches the picture: it rolls once and locks */
        float lock = fx_clamp01((t - ON_ROLL) / ON_ROLL_S);
        int roll = t > ON_ROLL && lock < 1.0f ? (int)lroundf((float)f->rows * (1.0f - fx_ease_out_cubic(lock))) % f->rows : 0;
        band(f, in, out, half, bloom, bloom * 0.08f, roll);
        if (u < 1.0f) { /* the opening edges are the beam */
            float edge = 0.55f * (1.0f - fx_clamp01(u));
            beam_line(&s->px, (float)f->rows - half * 2.0f, (float)f->cols, edge);
            beam_line(&s->px, (float)f->rows + half * 2.0f - 1.0f, (float)f->cols, edge);
        }
        degauss(f, out, powf(1.0f - fx_smoothstep(ON_OPEN - 0.1f, ON_END - 0.15f, t), 2.0f) *
                            fx_smoothstep(ON_LINE + 0.1f, ON_OPEN, t));
        float snow = 0.10f * powf(1.0f - fx_smoothstep(ON_LINE, ON_OPEN + 0.25f, t), 2.0f);
        float scan = 0.28f * (1.0f - fx_smoothstep(ON_OPEN, ON_END, t));
        float bar_y = (t - ON_OPEN) / (ON_END - ON_OPEN) * ((float)f->rows + 8.0f) - 4.0f;
        float bar = 0.18f * (1.0f - fx_smoothstep(ON_END - 0.4f, ON_END, t)) * (t > ON_OPEN);
        /* the scan lines: the same tint for every cell of an odd row. Why the
         * text only: a scan line is a row of text tall here, and on a window
         * with its own background, such as chat, darker rows read as stripes. */
        struct fx_ramp lines;
        lines.made = false;
        fx_tint_ramp(&lines, GLASS, scan * 0.5f, 0.0f);
        for (int r = 0; r < f->rows; r++) {
            float lit = bar * fx_smoothstep(4.0f, 0.0f, fabsf((float)r - bar_y));
            for (int c = 0; c < f->cols; c++) {
                struct backmux_cell *d = fx_at(out, r, c);
                if (r % 2) fx_ramp_cell(f, &lines, d);
                fx_light(f, d, PHOSPHOR, lit, 0.0f); /* the bar too: a band of lit background reads as a box */
                if (snow <= 0.0f) continue;
                uint32_t signal = fx_hash3(0x3175u, c, r, (int)(t * 45));
                if ((signal & 65535) < snow * 65535)
                    fx_glyph(out, r, c, 0x2801u + (signal >> 16 & 127),
                             fx_lerp(GLASS, WHITE, 0.25f + 0.5f * (signal >> 24) / 255), NULL);
            }
        }
    }
    fx_pixels_paint(f, &s->px, out);
    if (t >= ON_END) fx_set_phase(f, FX_OFF);
}

const struct fx_ops fx_crt_on_ops = {
    .name = "crt-on",
    .state_size = sizeof(struct crt),
    .per_cell = true,
    .begin = crt_begin,
    .paint = crt_on_paint,
    .release = crt_release,
};

/* ---- crt-off -------------------------------------------------------------- */

static void crt_off_step(struct fx *f, const struct backmux_snapshot *in) {
    (void)in;
    if (f->phase == FX_RUNNING && f->t >= OFF_END) fx_set_phase(f, FX_COVERED);
}

/* Why: the dark glass does not change while the effect waits for fx_stop. */
static bool crt_off_busy(const struct fx *f) {
    return f->phase != FX_COVERED;
}

static void crt_off_paint(struct fx *f, const struct backmux_snapshot *in, const struct backmux_snapshot *under,
                          struct backmux_snapshot *out) {
    struct crt *s = f->st;
    float t = f->t;
    fx_pixels_clear(&s->px);
    (void)under;
    /* Why the glass fades as the afterglow does: what follows the tube is the
     * terminal's own background, and a shade left on the glass would jump. */
    glass(f, out, 0.9f * (1.0f - fx_smoothstep(OFF_LINE, OFF_END, t)));
    if (t < OFF_FOLD) {
        float u = fx_clamp01((t - OFF_FLARE * 0.5f) / (OFF_FOLD - OFF_FLARE * 0.5f));
        float half = (float)f->rows / 2.0f * (1.0f - fx_ease_in_cubic(u));
        float flare = 0.7f * (1.0f - fx_smoothstep(0.0f, OFF_FLARE * 2.0f, t));
        /* the picture's light gathers in what is left of it */
        band(f, in, out, half < 0.5f ? 0.5f : half, flare + 0.9f * u, 0.1f * flare + 0.45f * u * u, 0);
        if (u > 0.0f) {
            beam_line(&s->px, (float)f->rows - half * 2.0f, (float)f->cols, u);
            beam_line(&s->px, (float)f->rows + half * 2.0f - 1.0f, (float)f->cols, u);
        }
    } else if (t < OFF_LINE) {
        float u = (t - OFF_FOLD) / (OFF_LINE - OFF_FOLD);
        beam_line(&s->px, (float)f->rows, (1.0f - fx_ease_in_cubic(u)) * (float)f->cols / 2.0f + 0.5f, 1.0f);
        beam_dot(&s->px, 1.0f + 1.5f * u, u, BEAM);
    } else if (t < OFF_END) { /* the phosphor's afterglow: bright, then a long dim tail */
        float u = (t - OFF_LINE) / (OFF_END - OFF_LINE);
        float level = 0.75f * expf(-u * 5.0f) + 0.25f * (1.0f - u);
        float trail = expf(-u * 8);
        beam_line(&s->px, f->rows, 1 + trail * f->cols * 0.45f, 0.24f * trail);
        beam_dot(&s->px, 4.8f - 2.5f * u, 0.22f * level, PHOSPHOR);
        beam_dot(&s->px, 2.5f - 1.6f * u, level, fx_lerp(BEAM, PHOSPHOR, u));
    }
    fx_pixels_paint(f, &s->px, out);
}

const struct fx_ops fx_crt_off_ops = {
    .name = "crt-off",
    .state_size = sizeof(struct crt),
    .per_cell = true,
    .begin = crt_begin,
    .step = crt_off_step,
    .paint = crt_off_paint,
    .busy = crt_off_busy,
    .release = crt_release,
};
