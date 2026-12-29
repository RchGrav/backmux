// Test-only bridge. Decode with Backmux's own parser and keep its layout private.
#include "backmux/screen.h"

struct backmux_snapshot *fixture_open(const unsigned char *bytes, size_t n,
                                      const struct backmux_cell **cells,
                                      uint16_t dims[4], uint64_t *seq, uint8_t modes[8]) {
    struct backmux_snapshot *s = calloc(1, sizeof(*s));
    if (!s || backmux_snapshot_parse(bytes, n, s)) {
        free(s);
        return NULL;
    }
    *cells = s->cells;
    dims[0] = s->rows;
    dims[1] = s->cols;
    dims[2] = s->cursor_row;
    dims[3] = s->cursor_col;
    *seq = s->meta.output_seq;
    modes[0] = s->modes.alt_screen;
    modes[1] = s->modes.cursor_visible;
    modes[2] = s->modes.app_cursor_keys;
    modes[3] = s->modes.app_keypad;
    modes[4] = s->modes.bracketed_paste;
    modes[5] = s->modes.focus_report;
    modes[6] = s->modes.mouse;
    modes[7] = s->modes.mouse_sgr;
    return s;
}

void fixture_close(struct backmux_snapshot *s) {
    backmux_snapshot_free(s);
    free(s);
}

// Compare displayed cells. A painted space and an untouched blank have the
// same terminal appearance. HSNAP3 omits hyperlink targets and cursor shape.
int fixture_compare(const struct backmux_snapshot *ref, const char *bytes, size_t n) {
    struct backmux_screen *scr = backmux_screen_new(ref->rows, ref->cols);
    if (!scr) return -1;
    backmux_screen_feed(scr, bytes, n);
    struct backmux_snapshot got;
    int status = backmux_screen_snapshot(scr, &got);
    backmux_screen_free(scr);
    if (status) return -1;
    int errors = 0;
    if (ref->rows != got.rows || ref->cols != got.cols) {
        backmux_snapshot_free(&got);
        return -1;
    }
    for (int i = 0; i < ref->rows * ref->cols; i++) {
        struct backmux_cell a = ref->cells[i], b = got.cells[i];
        if (!a.ch) a.ch = ' ';
        if (!b.ch) b.ch = ' ';
        if (a.ch != b.ch || a.marks != b.marks || a.width != b.width || a.attrs != b.attrs ||
            ((a.flags ^ b.flags) & 15) || memcmp(a.fg, b.fg, 3) || memcmp(a.bg, b.bg, 3) ||
            ((a.flags & BACKMUX_CELL_FG_INDEXED) && a.fg_idx != b.fg_idx) ||
            ((a.flags & BACKMUX_CELL_BG_INDEXED) && a.bg_idx != b.bg_idx)) {
            if (errors++ < 2)
                fprintf(stderr, "cell %d,%d U+%x/%x attrs %u/%u flags %u/%u\n",
                        i / ref->cols, i % ref->cols, a.ch, b.ch, a.attrs, b.attrs, a.flags, b.flags);
        }
    }
    if (ref->modes.cursor_visible != got.modes.cursor_visible ||
        (ref->modes.cursor_visible &&
         (ref->cursor_row != got.cursor_row || ref->cursor_col != got.cursor_col))) errors++;
    backmux_snapshot_free(&got);
    return errors;
}
