#include "backmux/config.h"
#include "backmux/recording.h"

/* One code point from UTF-8 at s (n bytes left); *used is how many it took. */
static uint32_t utf8_take(const unsigned char *s, size_t n, size_t *used) {
    size_t len = s[0] < 0x80 ? 1 : (s[0] & 0xE0) == 0xC0 ? 2 : (s[0] & 0xF0) == 0xE0 ? 3 : 4;
    if (len > n) {
        *used = n;
        return 0xfffd;
    }
    uint32_t cp = len == 1 ? s[0] : s[0] & (0xFF >> (len + 1));
    for (size_t i = 1; i < len; i++) cp = (cp << 6) | (s[i] & 0x3F);
    *used = len;
    return cp;
}

static void color_to(const th_color *c, bool fg, struct backmux_cell *out) {
    uint8_t *rgb = fg ? out->fg : out->bg;
    if (c->kind == TH_COLOR_DEFAULT) {
        out->flags |= fg ? BACKMUX_CELL_FG_DEFAULT : BACKMUX_CELL_BG_DEFAULT;
    } else if (c->kind == TH_COLOR_INDEXED) {
        /* drawn with this terminal's palette, as the live pane is */
        out->flags |= fg ? BACKMUX_CELL_FG_INDEXED : BACKMUX_CELL_BG_INDEXED;
        if (fg) out->fg_idx = (uint8_t)c->value;
        else out->bg_idx = (uint8_t)c->value;
    } else {
        rgb[0] = (uint8_t)(c->value >> 16);
        rgb[1] = (uint8_t)(c->value >> 8);
        rgb[2] = (uint8_t)c->value;
    }
}

/* libth's cell as the compositor's: the reverse of record.c's set_cell. */
static void cell_to(const th_cell *c, struct backmux_cell *out) {
    memset(out, 0, sizeof(*out));
    out->width = c->role == TH_ROLE_CONTINUATION ? 0 : c->role == TH_ROLE_LEADING ? c->width : 1;
    if (c->role == TH_ROLE_LEADING) {
        uint32_t chars[BACKMUX_CELL_MAX_CHARS];
        size_t at = 0, n = 0;
        while (n < BACKMUX_CELL_MAX_CHARS && at < c->utf8_len) {
            size_t used = 1;
            chars[n++] = utf8_take((const unsigned char *)c->utf8 + at, c->utf8_len - at, &used);
            at += used;
        }
        if (n > 0) {
            out->ch = chars[0];
            out->marks = backmux_marks_of(chars + 1, n - 1);
        }
    }
    uint32_t f = c->style.flags;
    if (f & TH_FLAG_BOLD) out->attrs |= BACKMUX_ATTR_BOLD;
    if (f & TH_FLAG_FAINT) out->attrs |= BACKMUX_ATTR_DIM;
    if (f & TH_FLAG_ITALIC) out->attrs |= BACKMUX_ATTR_ITALIC;
    if (f & TH_FLAG_BLINK) out->attrs |= BACKMUX_ATTR_BLINK;
    if (f & TH_FLAG_REVERSE) out->attrs |= BACKMUX_ATTR_REVERSE;
    if (f & TH_FLAG_CONCEAL) out->attrs |= BACKMUX_ATTR_CONCEAL;
    if (f & TH_FLAG_STRIKE) out->attrs |= BACKMUX_ATTR_STRIKE;
    if (c->style.underline) out->attrs |= BACKMUX_ATTR_UNDERLINE;
    color_to(&c->style.fg, true, out);
    color_to(&c->style.bg, false, out);
}

/* Worker rendering borrows an existing page and preserves row-zero
 * continuation, which is outside the row metadata of this page. */
bool backmux_recording_cells(const th_state *s, bool continued, uint32_t rows, uint32_t cols, void *out) {
    uint32_t w, h;
    uint8_t buf;
    if (!rows || !cols || th_state_get_dims(s, &w, &h) != TH_OK ||
        th_state_get_active_buffer(s, &buf) != TH_OK) return false;
    struct backmux_cell *cells = out;
    const struct backmux_cell blank = {.width = 1, .flags = BACKMUX_CELL_FG_DEFAULT | BACKMUX_CELL_BG_DEFAULT};
    for (uint32_t r = 0; r < rows; r++) {
        struct backmux_cell *dst = cells + (size_t)r * cols;
        for (uint32_t c = 0; c < cols; c++) {
            th_cell cell;
            if (r < h && c < w && th_state_get_cell(s, buf, r, c, &cell) == TH_OK) cell_to(&cell, &dst[c]);
            else dst[c] = blank;
        }
        if (w > cols && dst[cols - 1].width == 2) dst[cols - 1] = blank;
        th_row_meta meta;
        if (r) continued = r < h && th_state_get_row_meta(s, buf, r - 1, &meta) == TH_OK &&
                           meta.ending == TH_ROW_SOFT_WRAP;
        if (continued) dst[0].flags |= BACKMUX_CELL_WRAPPED;
    }
    return true;
}

bool backmux_recording_snapshot(const th_state *s, struct backmux_snapshot *out) {
    uint32_t cols = 0, rows = 0;
    uint8_t buf = 0;
    if (th_state_get_dims(s, &cols, &rows) != TH_OK || th_state_get_active_buffer(s, &buf) != TH_OK || !cols || !rows || cols > BACKMUX_TERM_MAX_DIM || rows > BACKMUX_TERM_MAX_DIM) return false;
    struct backmux_cell *cells = calloc((size_t)rows * cols, sizeof(*cells));
    if (!cells) return false;
    if (!backmux_recording_cells(s, false, rows, cols, cells)) {
        free(cells);
        return false;
    }
    free(out->cells);
    memset(out, 0, sizeof(*out));
    out->rows = (uint16_t)rows;
    out->cols = (uint16_t)cols;
    out->cells = cells;
    out->modes.alt_screen = buf == 1;
    return true;
}
