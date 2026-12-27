/* console/fx_cells.c - reading, lighting, and placing cells. */
#include "fx_internal.h"

/* What a cell shows as RGB: its colors with the theme standing in for the
 * default colors, and reverse video and dim applied. */
static inline void shown(const struct fx *f, const struct backmux_cell *c, struct fx_rgb *fg, struct fx_rgb *bg) {
    *fg = fx_fg_of(f, c), *bg = fx_bg_of(f, c);
}

/* Give a cell the RGB colors fg and bg, with reverse video and dim undone:
 * the colors are what the cell showed, changed, so neither applies again. */
static inline void recolor(struct backmux_cell *c, struct fx_rgb fg, struct fx_rgb bg) {
    c->attrs &= (uint8_t)~(BACKMUX_ATTR_REVERSE | BACKMUX_ATTR_DIM);
    fx_set_fg(c, fg);
    fx_set_bg(c, bg);
}

static void copy_background(struct backmux_cell *c, struct backmux_cell was) {
    c->flags = (uint8_t)((c->flags & ~(BACKMUX_CELL_BG_DEFAULT | BACKMUX_CELL_BG_INDEXED)) |
                         (was.flags & (BACKMUX_CELL_BG_DEFAULT | BACKMUX_CELL_BG_INDEXED)));
    c->bg_idx = was.bg_idx;
    for (int i = 0; i < 3; i++) c->bg[i] = was.bg[i];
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
        copy_background(c, was);
    } else {
        c->flags &= (uint8_t)~BACKMUX_CELL_BG_DEFAULT;
        for (int i = 0; i < 3; i++) c->bg[i] = was.fg[i];
        if (was.flags & BACKMUX_CELL_FG_DEFAULT) c->flags |= BACKMUX_CELL_BG_DEFAULT;
    }
}

/* Whether a change of kb to the background leaves it as it was: then only
 * the text changes. Why: the theme only guesses the terminal's default
 * background, and a cell given the guess as RGB shows as a box of another
 * color when the guess is wrong. Reverse video swaps the colors, so there
 * both change. */
static inline bool text_only(const struct backmux_cell *c, float kb) {
    return kb < FX_LIGHT_MIN && !(c->attrs & BACKMUX_ATTR_REVERSE);
}

static inline void recolor_text(struct backmux_cell *c, struct fx_rgb fg) {
    c->attrs &= (uint8_t)~BACKMUX_ATTR_DIM; /* fg is what the cell showed, dim applied */
    fx_set_fg(c, fg);
}

void fx_light_cell(const struct fx *f, struct backmux_cell *c, struct fx_rgb light, float k, float kb) {
    if (k < FX_LIGHT_MIN && !(c->attrs & BACKMUX_ATTR_REVERSE)) {
        fx_set_bg(c, fx_add(fx_raw_bg(f, c), light, kb));
        return;
    }
    struct fx_rgb fg, bg;
    shown(f, c, &fg, &bg);
    if (text_only(c, kb)) recolor_text(c, fx_add(fg, light, k));
    else recolor(c, fx_add(fg, light, k), fx_add(bg, light, kb));
}

void fx_tint_cell(const struct fx *f, struct backmux_cell *c, struct fx_rgb tint, float k, float kb) {
    if (k < FX_LIGHT_MIN && !(c->attrs & BACKMUX_ATTR_REVERSE)) {
        fx_set_bg(c, fx_lerp(fx_raw_bg(f, c), tint, kb));
        return;
    }
    struct fx_rgb fg, bg;
    shown(f, c, &fg, &bg);
    if (text_only(c, kb)) recolor_text(c, fx_lerp(fg, tint, k));
    else recolor(c, fx_lerp(fg, tint, k), fx_lerp(bg, tint, kb));
}

static void ramp(struct fx_ramp *m, bool tint, struct fx_rgb color, float k, float kb) {
    if (m->made && m->tint == tint && m->k == k && m->kb == kb && m->color.r == color.r && m->color.g == color.g &&
        m->color.b == color.b)
        return;
    m->made = true, m->tint = tint, m->color = color, m->k = k, m->kb = kb;
    m->on = !(k < FX_LIGHT_MIN && kb < FX_LIGHT_MIN); /* the test fx_light and fx_tint make */
    for (int v = 0; m->on && v < 256; v++) {
        struct fx_rgb was = {(uint8_t)v, (uint8_t)v, (uint8_t)v};
        struct fx_rgb fg = tint ? fx_lerp(was, color, k) : fx_add(was, color, k);
        struct fx_rgb bg = tint ? fx_lerp(was, color, kb) : fx_add(was, color, kb);
        m->fg[0][v] = fg.r, m->fg[1][v] = fg.g, m->fg[2][v] = fg.b;
        m->bg[0][v] = bg.r, m->bg[1][v] = bg.g, m->bg[2][v] = bg.b;
    }
}

void fx_light_ramp(struct fx_ramp *m, struct fx_rgb light, float k, float kb) {
    ramp(m, false, light, k, kb);
}

void fx_tint_ramp(struct fx_ramp *m, struct fx_rgb tint, float k, float kb) {
    ramp(m, true, tint, k, kb);
}

static bool same_size(const struct backmux_snapshot *a, const struct backmux_snapshot *b) {
    return a && b && a->cells && a->rows == b->rows && a->cols == b->cols;
}

const struct backmux_cell *fx_under_cells(const struct backmux_snapshot *under, const struct backmux_snapshot *out) {
    return same_size(under, out) ? under->cells : NULL;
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
            if (row[c].width == 1) continue; /* nearly every cell */
            if (row[c].width == 2 && (c + 1 >= out->cols || row[c + 1].width != 0)) unwide(&row[c]);
            else if (row[c].width == 0 && (c == 0 || row[c - 1].width != 2)) unwide(&row[c]);
        }
    }
}

void fx_restore_pane(const struct backmux_snapshot *live, struct backmux_snapshot *out,
                     const uint8_t *border, int cursor_row, int cursor_col) {
    /* Applications can keep a reverse-video selection between drags.
     * Its visibility is independent of the mux's own selection. */
    for (size_t i = 0; i < (size_t)out->rows * out->cols; i++)
        if ((border && border[i]) || (live->cells[i].attrs & BACKMUX_ATTR_REVERSE))
            out->cells[i] = live->cells[i];
    if ((unsigned)cursor_row < out->rows && (unsigned)cursor_col < out->cols) {
        size_t i = (size_t)cursor_row * out->cols + cursor_col;
        /* The hardware cursor blinks over the composited background. */
        if (cursor_col && live->cells[i].width == 0) i--;
        int width = live->cells[i].width == 2 && i % out->cols + 1 < out->cols ? 2 : 1;
        for (int n = 0; n < width; n++, i++) {
            struct backmux_cell painted = out->cells[i];
            out->cells[i] = live->cells[i];
            if (!((painted.attrs | live->cells[i].attrs) & BACKMUX_ATTR_REVERSE))
                copy_background(&out->cells[i], painted);
        }
    }
}
