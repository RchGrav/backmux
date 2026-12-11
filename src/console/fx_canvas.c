/* console/fx_canvas.c - dot and pixel canvases: drawing finer than a cell.
 *
 * Dots: Braille characters hold a 2 x 4 grid of dots, so particles move in
 * steps of half a column and a quarter of a row instead of whole cells.
 * Pixels: an upper half block in one color on a background of another
 * draws two pixels in a cell, so flames and beams have twice the rows. */
#include "fx_internal.h"
#include <math.h>
#include <stdlib.h>
#include <string.h>

/* The Braille bit of each dot, by column (0, 1) and row (0 to 3). */
static const uint8_t BRAILLE_BIT[4][2] = {{0x01, 0x08}, {0x02, 0x10}, {0x04, 0x20}, {0x40, 0x80}};

int fx_dots_init(struct fx_dots *d, int rows, int cols) {
    size_t n = (size_t)(rows > 0 ? rows : 1) * (size_t)(cols > 0 ? cols : 1);
    memset(d, 0, sizeof(*d));
    d->bits = calloc(n, 1);
    d->level = calloc(n, sizeof(float));
    d->color = calloc(n, sizeof(struct fx_rgb));
    if (!d->bits || !d->level || !d->color) {
        fx_dots_free(d);
        return -1;
    }
    d->rows = rows, d->cols = cols;
    return 0;
}

void fx_dots_free(struct fx_dots *d) {
    free(d->bits);
    free(d->level);
    free(d->color);
    memset(d, 0, sizeof(*d));
}

void fx_dots_clear(struct fx_dots *d) {
    size_t n = (size_t)d->rows * d->cols;
    if (!n) return;
    memset(d->bits, 0, n);
    memset(d->level, 0, n * sizeof(float));
}

void fx_dot(struct fx_dots *d, float x, float y, struct fx_rgb c, float level) {
    if (x < 0.0f || y < 0.0f || level <= 0.0f) return;
    int dx = (int)x, dy = (int)y;
    int col = dx / 2, row = dy / 4;
    if (row >= d->rows || col >= d->cols) return;
    size_t i = (size_t)row * d->cols + col;
    d->bits[i] |= BRAILLE_BIT[dy % 4][dx % 2];
    if (level > d->level[i]) d->level[i] = level, d->color[i] = c;
}

void fx_dot_line(struct fx_dots *d, float x0, float y0, float x1, float y1, struct fx_rgb c, float level) {
    float dx = x1 - x0, dy = y1 - y0;
    int n = (int)ceilf(fmaxf(fabsf(dx), fabsf(dy)));
    if (n < 1) n = 1;
    for (int i = 0; i <= n; i++) fx_dot(d, x0 + dx * (float)i / (float)n, y0 + dy * (float)i / (float)n, c, level);
}

void fx_dots_paint(const struct fx *f, const struct fx_dots *d, struct backmux_snapshot *out, float glow, float over_text) {
    for (int row = 0; row < d->rows && row < out->rows; row++) {
        const uint8_t *bits = &d->bits[(size_t)row * d->cols];
        for (int col = 0; col < d->cols && col < out->cols; col++) {
            if (!bits[col]) continue; /* most cells have no dot */
            size_t i = (size_t)row * d->cols + col;
            struct backmux_cell *c = fx_at(out, row, col);
            float k = fx_clamp01(d->level[i]);
            if (k < over_text && (fx_has_text(c) || c->width != 1)) { /* the text stays, lit */
                fx_light(f, c, d->color[i], 0.5f * k, glow * k * 0.25f);
                continue;
            }
            struct fx_rgb bg = fx_bg_of(f, c);
            struct fx_rgb fg = fx_lerp(bg, d->color[i], 0.35f + 0.65f * k);
            if (glow <= 0.0f) { /* Why NULL: the background stays as it was, as fx_light_cell keeps it */
                fx_glyph(out, row, col, 0x2800u + d->bits[i], fg, NULL);
                continue;
            }
            bg = fx_add(bg, d->color[i], glow * k * 0.35f);
            fx_glyph(out, row, col, 0x2800u + d->bits[i], fg, &bg);
        }
    }
}

int fx_pixels_init(struct fx_pixels *p, int rows, int cols) {
    size_t n = (size_t)(rows > 0 ? rows : 1) * 2 * (size_t)(cols > 0 ? cols : 1);
    memset(p, 0, sizeof(*p));
    p->c = calloc(n, sizeof(struct fx_rgb));
    p->a = calloc(n, sizeof(float));
    if (!p->c || !p->a) {
        fx_pixels_free(p);
        return -1;
    }
    p->rows = rows, p->cols = cols;
    return 0;
}

void fx_pixels_free(struct fx_pixels *p) {
    free(p->c);
    free(p->a);
    memset(p, 0, sizeof(*p));
}

void fx_pixels_clear(struct fx_pixels *p) {
    size_t n = (size_t)p->rows * 2 * p->cols;
    if (n) memset(p->a, 0, n * sizeof(float));
}

void fx_pixel(struct fx_pixels *p, int x, int y, struct fx_rgb c, float a) {
    if (x < 0 || y < 0 || x >= p->cols || y >= p->rows * 2 || a <= 0.0f) return;
    size_t i = (size_t)y * p->cols + x;
    a = fx_clamp01(a);
    if (p->a[i] <= 0.0f) p->c[i] = c, p->a[i] = a;
    else { /* over what is there */
        p->c[i] = fx_lerp(p->c[i], c, a);
        p->a[i] = p->a[i] + a * (1.0f - p->a[i]);
    }
}

void fx_pixels_paint(const struct fx *f, const struct fx_pixels *p, struct backmux_snapshot *out) {
    for (int row = 0; row < p->rows && row < out->rows; row++)
        for (int col = 0; col < p->cols && col < out->cols; col++) {
            size_t top = (size_t)(row * 2) * p->cols + col, bottom = top + (size_t)p->cols;
            float at = p->a[top], ab = p->a[bottom];
            if (at <= 0.0f && ab <= 0.0f) continue;
            struct backmux_cell *c = fx_at(out, row, col);
            struct fx_rgb base = fx_bg_of(f, c);
            /* A half that is mostly see-through lets the text under it show. */
            if (at < 0.5f && ab < 0.5f && fx_has_text(c)) {
                fx_light(f, c, p->a[top] > ab ? p->c[top] : p->c[bottom], 0.6f * fmaxf(at, ab), 1.0f * fmaxf(at, ab));
                continue;
            }
            struct fx_rgb up = fx_lerp(base, p->c[top], at), down = fx_lerp(base, p->c[bottom], ab);
            fx_glyph(out, row, col, 0x2580u, up, &down); /* the upper half block: fg up, bg down */
        }
}
