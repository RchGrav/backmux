/* Adapt libvterm's whole-row movement and eviction callbacks. */
#include "screen_impl.h"

static void color_rgb(const VTermScreen *vs, VTermColor c, uint8_t out[3]) {
    vterm_screen_convert_color_to_rgb(vs, &c);
    out[0] = c.rgb.red;
    out[1] = c.rgb.green;
    out[2] = c.rgb.blue;
}

void backmux_screen_cell_of(const struct backmux_screen *s, const VTermScreenCell *vc, struct backmux_cell *hc) {
    memset(hc, 0, sizeof(*hc));
    if (vc->chars[0] == (uint32_t)-1) {
        hc->width = 0;
    } else {
        hc->width = (uint8_t)vc->width;
        for (int i = 0; i < BACKMUX_CELL_CHARS && i < VTERM_MAX_CHARS_PER_CELL && vc->chars[i]; i++) hc->ch[i] = vc->chars[i];
    }
    if (vc->attrs.bold) hc->attrs |= BACKMUX_ATTR_BOLD;
    if (vc->attrs.italic) hc->attrs |= BACKMUX_ATTR_ITALIC;
    if (vc->attrs.underline) hc->attrs |= BACKMUX_ATTR_UNDERLINE;
    if (vc->attrs.reverse) hc->attrs |= BACKMUX_ATTR_REVERSE;
    if (vc->attrs.strike) hc->attrs |= BACKMUX_ATTR_STRIKE;
    if (vc->attrs.blink) hc->attrs |= BACKMUX_ATTR_BLINK;
    if (vc->attrs.conceal) hc->attrs |= BACKMUX_ATTR_CONCEAL;
    if (vc->attrs.dim) hc->attrs |= BACKMUX_ATTR_DIM;
    if (VTERM_COLOR_IS_DEFAULT_FG(&vc->fg)) hc->flags |= BACKMUX_CELL_FG_DEFAULT;
    else if (VTERM_COLOR_IS_INDEXED(&vc->fg)) {
        hc->flags |= BACKMUX_CELL_FG_INDEXED;
        hc->fg_idx = vc->fg.indexed.idx;
    }
    if (VTERM_COLOR_IS_DEFAULT_BG(&vc->bg)) hc->flags |= BACKMUX_CELL_BG_DEFAULT;
    else if (VTERM_COLOR_IS_INDEXED(&vc->bg)) {
        hc->flags |= BACKMUX_CELL_BG_INDEXED;
        hc->bg_idx = vc->bg.indexed.idx;
    }
    color_rgb(s->vs, vc->fg, hc->fg);
    color_rgb(s->vs, vc->bg, hc->bg);
}

/* Convert the evicted primary-screen row before libvterm moves the rows. */
static int pushline_cb(int cols, const VTermScreenCell *cells, void *user) {
    struct backmux_screen *s = user;
    if (!s->hooks || !s->hooks->pushline || cols <= 0) return 0;
    if (cols > s->pushcap) {
        struct backmux_cell *p = realloc(s->pushrow, (size_t)cols * sizeof(*p));
        if (!p) return 0;
        s->pushrow = p;
        s->pushcap = cols;
    }
    for (int c = 0; c < cols; c++) backmux_screen_cell_of(s, &cells[c], &s->pushrow[c]);
    s->hooks->pushline(s->hooks_ctx, cols, s->pushrow);
    return 1;
}

/* Rows moved, whole (a scroll, an insert or delete of lines). A move of
 * part of a row is a change of its cells and is seen as one. */
static int moverect_cb(VTermRect dest, VTermRect src, void *user) {
    struct backmux_screen *s = user;
    int rows = 0, cols = 0;
    vterm_get_size(s->vt, &rows, &cols);
    if (s->hooks && s->hooks->moverows && dest.start_col == 0 && dest.end_col == cols)
        s->hooks->moverows(s->hooks_ctx, dest.start_row, src.start_row, dest.end_row - dest.start_row);
    return 0; /* libvterm goes on to mark the rows changed */
}

/* The two callbacks go to libvterm only while someone follows the rows. Why:
 * with a push-line callback set, libvterm copies every cell of each row
 * that scrolls off before calling it, and a screen nobody records (the
 * workspace's copy of each pane) would pay that for nothing. */
void backmux_screen_set_hooks(struct backmux_screen *s, const struct backmux_screen_hooks *hooks, void *ctx) {
    s->hooks_callbacks = backmux_screen_callbacks;
    s->hooks_callbacks.sb_pushline = hooks && hooks->pushline ? pushline_cb : NULL;
    s->hooks_callbacks.moverect = hooks && hooks->moverows ? moverect_cb : NULL;
    s->hooks = hooks;
    s->hooks_ctx = ctx;
    vterm_screen_set_callbacks(s->vs, hooks ? &s->hooks_callbacks : &backmux_screen_callbacks, s);
}

/* The colours the terminal draws with: what a recording names as its theme. */
void backmux_screen_palette(const struct backmux_screen *s, uint8_t fg[3], uint8_t bg[3], uint8_t palette[256][3]) {
    VTermColor f, b;
    vterm_state_get_default_colors(s->state, &f, &b);
    color_rgb(s->vs, f, fg);
    color_rgb(s->vs, b, bg);
    for (int i = 0; i < 256; i++) {
        VTermColor c;
        vterm_state_get_palette_color(s->state, i, &c);
        color_rgb(s->vs, c, palette[i]);
    }
}
