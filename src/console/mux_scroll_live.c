/* The terminal keeps receiving output while the user reads history.
 * Only the rows below the history boundary follow the live primary grid. */
#include "mux_scroll_internal.h"

static bool mixed(const struct mux_scroll *s) {
    return s && s->ready && s->spatial && s->spatial_up + s->pushed < (uint64_t)s->rows &&
           th_play_scrollback_terminal(s->moves.play);
}

/* The top row can change and scroll out in one read. Preserve its final
 * cells in the visible frame before advancing the boundary. On navigation
 * the archive supplies the displaced rows and refresh reconciles the count. */
static void displaced(void *ctx, int cols, const struct backmux_cell *cells) {
    struct mux_scroll *s = ctx;
    uint64_t row = s->spatial_up + s->pushed++;
    if (s->drawn && !s->sp_sel && row < s->frame.rows && cols == s->frame.cols)
        memcpy(s->frame.cells + row * cols, cells, (size_t)cols * sizeof(*cells));
}

void mux_scroll_feed(struct mux *m, struct pane *p, const char *bytes, size_t len) {
    static const struct backmux_screen_hooks hooks = {.pushline = displaced};
    struct mux_scroll *s = m->scroll;
    if (!s || s->pane != p || !mixed(s)) {
        backmux_screen_feed(p->scr, bytes, len);
        return;
    }
    backmux_screen_set_hooks(p->scr, &hooks, s);
    backmux_screen_feed(p->scr, bytes, len);
    backmux_screen_set_hooks(p->scr, NULL, NULL);
    s->live_dirty = true;
}

void mux_scroll_update_live(struct mux_scroll *s) {
    s->live_dirty = false;
    if (!mixed(s)) return;
    struct backmux_snapshot live;
    if (backmux_screen_snapshot(s->pane->scr, &live) != 0) return;
    if (!live.modes.alt_screen && live.modes.mouse == BACKMUX_MOUSE_NONE &&
        live.rows == s->frame.rows && live.cols == s->frame.cols) {
        size_t top = s->spatial_up + s->pushed;
        size_t cells = (live.rows - top) * live.cols;
        memcpy(s->frame.cells + top * live.cols, live.cells, cells * sizeof(*live.cells));
    }
    backmux_snapshot_free(&live);
}

/* Rows in primary scrollback count from the oldest evicted row. The
 * pressed page can include live rows newer than the recording. Keep those
 * exact cells for both the highlight and the clipboard. */
void mux_scroll_begin_drag(struct mux_scroll *s, struct backmux_snapshot *frame, int row, int col) {
    s->dragging = s->sp_sel = true;
    s->sp_col = col;
    s->frozen_top = s->spatial_max - s->spatial_up;
    s->sp_anchor = s->frozen_top + row;
    if (frame->cells && frame->rows == s->rows && frame->cols == s->cols &&
        (frame != &s->frame || (s->drawn && s->drawn_spatial_up == s->spatial_up))) {
        s->frozen = *frame;
        *frame = (struct backmux_snapshot){0};
    }
}

bool mux_scroll_frame(struct mux_scroll *s, uint64_t top, struct backmux_snapshot *out) {
    if (s->frozen.cells && top == s->frozen_top) {
        size_t n = (size_t)s->cols * s->rows * sizeof(*out->cells);
        struct backmux_cell *cells = malloc(n);
        if (!cells) return false;
        memcpy(cells, s->frozen.cells, n);
        free(out->cells);
        *out = s->frozen;
        out->cells = cells;
        return true;
    }
    if (top > s->spatial_max ||
        th_play_scrollback_view(s->moves.play, s->spatial_max - top, s->rows, s->cols, s->view) != TH_OK ||
        !backmux_recording_snapshot(s->view, out)) return false;
    if (!s->frozen.cells) return true;
    uint64_t from = top > s->frozen_top ? top : s->frozen_top;
    uint64_t end = (top < s->frozen_top ? top : s->frozen_top) + s->rows;
    if (from < end) {
        memcpy(out->cells + (from - top) * s->cols, s->frozen.cells + (from - s->frozen_top) * s->cols,
               (end - from) * s->cols * sizeof(*out->cells));
    }
    return true;
}

void mux_scroll_highlight(struct mux_scroll *s) {
    uint64_t top = s->spatial_max - s->spatial_up;
    int r = 0, c = 0;
    if (s->sp_anchor >= top + s->rows) {
        r = s->rows - 1;
        c = s->cols - 1;
    } else if (s->sp_anchor >= top) {
        r = (int)(s->sp_anchor - top);
        c = s->sp_col;
    }
    mux_copy_highlight_range(&s->frame, r, c, s->select_row, s->select_col);
}
