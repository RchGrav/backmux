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
