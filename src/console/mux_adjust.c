/* console/mux_adjust.c - the pure grid and dragging a divider
 * (docs/view-redesign.md, section 8).
 *
 * A drag on a divider between two parts of the screen (mux_band.c) moves
 * it: the ratios of the columns (or rows) on either side change, in the
 * view in sight only (mux_split.c). Two presses on a divider in quick
 * succession give its two sides even shares again. The prefix then =
 * toggles the pure grid: every quad the same size and every divider on a
 * quad boundary; the ratios are kept and come back with the next prefix
 * then =. A press on a divider while the pure grid shows brings the
 * ratios back first. */
#include "mux.h"

#define ADJUST_DOUBLE_MS 400 /* two presses on a divider this close even it out */

/* Whether the screen shows ratios that a drag set. */
bool mux_adjust_on(const struct mux *m) {
    return !m->grid && mux_split_kept(m);
}

/* The prefix then =: the pure grid, or the ratios again. */
void mux_adjust_toggle(struct mux *m) {
    m->grid = !m->grid;
    mux_relayout(m);
    mux_notice(m, m->grid ? "the pure grid; Ctrl-Space = again for the divider positions" : "the divider positions");
}

/* The dividers under the pointer: a column line's index + 1 in the low
 * byte, a row line's in the next; 0 for none. */
static int dividers_at(const struct mux *m, int row, int col) {
    if (m->zoom || m->arows < 3 || m->tcols < 3) return 0;
    int across = mux_band_divider_at(m, true, row, col), down = mux_band_divider_at(m, false, row, col);
    return (across + 1) | (down + 1) << 8;
}

/* The dividers in hit to (row, col); to (-1, -1) evens them out. */
static void move(struct mux *m, int hit, int row, int col) {
    if (hit & 0xff) mux_band_drag(m, (hit & 0xff) - 1, col);
    if (hit >> 8) {
        if (hit & 0xff) mux_relayout(m); /* the row line, from where the column line put things */
        mux_band_drag(m, (hit >> 8) - 1, row);
    }
}

/* A press on a divider starts a drag, and a second press soon after evens
 * it out. True when the event was the drag's. A press is never taken: on
 * a name bar it still selects the pane. */
bool mux_adjust_mouse(struct mux *m, int b, int row, int col, bool release) {
    bool motion = (b & 32) != 0, wheel = (b & 64) != 0;
    if (wheel) return false;
    if (release || (motion && (b & 3) != 0)) {
        bool was = m->adj_drag != 0;
        m->adj_drag = 0;
        return was && release;
    }
    if (!motion) {
        int hit = (b & 3) == 0 ? dividers_at(m, row, col) : 0;
        struct pane *p = mux_pane_at(m, row, col);
        /* a name box is for typing a new name, not for dragging */
        if (hit && p && row == p->brow && col >= p->box_col && col < p->box_col + p->box_w) hit = 0;
        if (hit && m->grid) {
            m->grid = false;
            mux_relayout(m);
            hit = dividers_at(m, row, col);
        }
        if (hit && hit == m->adj_last && m->now - m->adj_press_ms < ADJUST_DOUBLE_MS) {
            move(m, hit, -1, -1);
            hit = 0;
            mux_relayout(m);
        }
        m->adj_drag = m->adj_last = hit;
        m->adj_press_ms = m->now;
        return false;
    }
    if (!m->adj_drag) return false;
    move(m, m->adj_drag, row, col);
    m->adj_last = 0; /* a drag is not the first press of two */
    mux_relayout(m);
    return true;
}
