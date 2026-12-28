// Test-only bridge. Decode with Backmux's own parser and keep its layout private.
#include "backmux/screen.h"

struct backmux_snapshot *fixture_open(const unsigned char *bytes, size_t n,
                                      const struct backmux_cell **cells,
                                      uint16_t dims[4], uint64_t *seq, uint8_t modes[2]) {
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
    return s;
}

void fixture_close(struct backmux_snapshot *s) {
    backmux_snapshot_free(s);
    free(s);
}
