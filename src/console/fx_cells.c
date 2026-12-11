/* console/fx_cells.c - reading, lighting, and placing cells. */
#include "fx_internal.h"

struct backmux_cell *fx_at(struct backmux_snapshot *s, int row, int col) {
    if (row < 0 || col < 0 || row >= s->rows || col >= s->cols) return NULL;
    return &s->cells[(size_t)row * s->cols + col];
}

const struct backmux_cell *fx_get(const struct backmux_snapshot *s, int row, int col) {
    if (row < 0 || col < 0 || row >= s->rows || col >= s->cols) return NULL;
    return &s->cells[(size_t)row * s->cols + col];
}

struct backmux_cell fx_blank(void) {
    return (struct backmux_cell){
        .ch = ' ', .width = 1, .flags = BACKMUX_CELL_FG_DEFAULT | BACKMUX_CELL_BG_DEFAULT};
}

bool fx_has_text(const struct backmux_cell *c) {
    return c->ch != 0 && c->ch != ' ' && !(c->attrs & BACKMUX_ATTR_CONCEAL);
}

/* A palette color's RGB is resolved in the cell (screen.h), so only the
 * default colors need the theme. */
static struct fx_rgb raw_fg(const struct fx *f, const struct backmux_cell *c) {
    return c->flags & BACKMUX_CELL_FG_DEFAULT ? f->theme_fg : (struct fx_rgb){c->fg[0], c->fg[1], c->fg[2]};
}

static struct fx_rgb raw_bg(const struct fx *f, const struct backmux_cell *c) {
    return c->flags & BACKMUX_CELL_BG_DEFAULT ? f->theme_bg : (struct fx_rgb){c->bg[0], c->bg[1], c->bg[2]};
}

struct fx_rgb fx_fg_of(const struct fx *f, const struct backmux_cell *c) {
    struct fx_rgb v = c->attrs & BACKMUX_ATTR_REVERSE ? raw_bg(f, c) : raw_fg(f, c);
    return c->attrs & BACKMUX_ATTR_DIM ? fx_lerp(raw_bg(f, c), v, 0.6f) : v;
}

struct fx_rgb fx_bg_of(const struct fx *f, const struct backmux_cell *c) {
    return c->attrs & BACKMUX_ATTR_REVERSE ? raw_fg(f, c) : raw_bg(f, c);
}

/* Both colors as RGB and reverse video undone, so they can be set apart. */
static void resolve(const struct fx *f, struct backmux_cell *c) {
    struct fx_rgb fg = fx_fg_of(f, c), bg = fx_bg_of(f, c);
    c->attrs &= (uint8_t)~(BACKMUX_ATTR_REVERSE | BACKMUX_ATTR_DIM);
    fx_set_fg(c, fg);
    fx_set_bg(c, bg);
}

void fx_set_fg(struct backmux_cell *c, struct fx_rgb v) {
    c->flags &= (uint8_t)~(BACKMUX_CELL_FG_DEFAULT | BACKMUX_CELL_FG_INDEXED);
    c->fg[0] = v.r, c->fg[1] = v.g, c->fg[2] = v.b;
}

void fx_set_bg(struct backmux_cell *c, struct fx_rgb v) {
    c->flags &= (uint8_t)~(BACKMUX_CELL_BG_DEFAULT | BACKMUX_CELL_BG_INDEXED);
    c->bg[0] = v.r, c->bg[1] = v.g, c->bg[2] = v.b;
}

void fx_glyph(struct backmux_snapshot *out, int row, int col, uint32_t ch, struct fx_rgb fg, const struct fx_rgb *bg) {
    struct backmux_cell *c = fx_at(out, row, col);
    if (!c) return;
    struct backmux_cell was = *c;
    *c = fx_blank();
    c->ch = ch;
    fx_set_fg(c, fg);
    if (bg) fx_set_bg(c, *bg);
    else if (!(was.attrs & BACKMUX_ATTR_REVERSE)) { /* keep the background it had */
        c->flags = (uint8_t)((c->flags & ~(BACKMUX_CELL_BG_DEFAULT | BACKMUX_CELL_BG_INDEXED)) |
                             (was.flags & (BACKMUX_CELL_BG_DEFAULT | BACKMUX_CELL_BG_INDEXED)));
        c->bg_idx = was.bg_idx;
        for (int i = 0; i < 3; i++) c->bg[i] = was.bg[i];
    } else {
        c->flags &= (uint8_t)~BACKMUX_CELL_BG_DEFAULT;
        for (int i = 0; i < 3; i++) c->bg[i] = was.fg[i];
        if (was.flags & BACKMUX_CELL_FG_DEFAULT) c->flags |= BACKMUX_CELL_BG_DEFAULT;
    }
}

#define LIGHT_MIN (1.0f / 64.0f)

void fx_light(const struct fx *f, struct backmux_cell *c, struct fx_rgb light, float k, float kb) {
    if (!c || (k < LIGHT_MIN && kb < LIGHT_MIN)) return;
    resolve(f, c);
    struct fx_rgb fg = {c->fg[0], c->fg[1], c->fg[2]}, bg = {c->bg[0], c->bg[1], c->bg[2]};
    fx_set_fg(c, fx_add(fg, light, k));
    fx_set_bg(c, fx_add(bg, light, kb));
}

void fx_tint(const struct fx *f, struct backmux_cell *c, struct fx_rgb tint, float k, float kb) {
    if (!c || (k < LIGHT_MIN && kb < LIGHT_MIN)) return;
    resolve(f, c);
    struct fx_rgb fg = {c->fg[0], c->fg[1], c->fg[2]}, bg = {c->bg[0], c->bg[1], c->bg[2]};
    fx_set_fg(c, fx_lerp(fg, tint, k));
    fx_set_bg(c, fx_lerp(bg, tint, kb));
}

void fx_place(struct backmux_snapshot *out, int row, int col, const struct backmux_cell *c) {
    struct backmux_cell *d = fx_at(out, row, col);
    if (!d) return;
    *d = *c;
    if (c->width != 2) return;
    struct backmux_cell *right = fx_at(out, row, col + 1);
    if (!right) return;
    *right = *c; /* the right half: the same pen, no character of its own */
    right->ch = 0, right->marks = 0, right->width = 0;
}

static bool same_size(const struct backmux_snapshot *a, const struct backmux_snapshot *b) {
    return a && b && a->cells && a->rows == b->rows && a->cols == b->cols;
}

struct backmux_cell fx_under_cell(const struct backmux_snapshot *under, const struct backmux_snapshot *out, int row,
                                  int col) {
    if (!same_size(under, out)) return fx_blank();
    const struct backmux_cell *c = fx_get(under, row, col);
    return c ? *c : fx_blank();
}

void fx_fill_under(struct backmux_snapshot *out, const struct backmux_snapshot *under) {
    size_t n = (size_t)out->rows * out->cols;
    bool use = same_size(under, out);
    for (size_t i = 0; i < n; i++) out->cells[i] = use ? under->cells[i] : fx_blank();
}

/* A space in the cell's own colors: the half of a wide character that lost
 * its other half. Why its colors: the effect may have lit or tinted it. */
static void unwide(struct backmux_cell *c) {
    c->ch = ' ', c->marks = 0, c->width = 1;
    c->attrs &= (uint8_t)~(BACKMUX_ATTR_UNDERLINE | BACKMUX_ATTR_STRIKE);
}

void fx_repair_wide(struct backmux_snapshot *out) {
    for (int r = 0; r < out->rows; r++) {
        struct backmux_cell *row = &out->cells[(size_t)r * out->cols];
        for (int c = 0; c < out->cols; c++) {
            if (row[c].width == 2 && (c + 1 >= out->cols || row[c + 1].width != 0)) unwide(&row[c]);
            else if (row[c].width == 0 && (c == 0 || row[c - 1].width != 2)) unwide(&row[c]);
        }
    }
}
