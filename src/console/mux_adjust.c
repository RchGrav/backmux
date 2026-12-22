/* console/mux_adjust.c - the pure grid and dragging a divider
 * (docs/view-redesign.md, section 8).
 *
 * A drag on a divider between two parts of the screen (mux_band.c) moves
 * it: the ratios of the columns (or rows) on either side change, in the
 * view in sight only (mux_split.c). Two presses on a divider in quick
 * succession give its two sides even shares again. The prefix then =
 * toggles equal splits. Dragging a divider restores the custom ratios
 * before applying the drag. */
#include "mux.h"

#define ADJUST_DOUBLE_MS 400 /* two presses on a divider this close even it out */

/* The prefix then =: the pure grid, or the ratios again. */
void mux_adjust_toggle(struct mux *m) {
    mux_change_edges(m, -1);
    mux_notice(m, m->grid ? "Equal splits" : "Custom splits");
}

/* The dividers under the pointer: a column line's index + 1 in the low
 * byte, a row line's in the next; 0 for none. */
static int dividers_at(const struct mux *m, int row, int col) {
    if (mux_is_zoomed(m) || m->arows < 3 || m->tcols < 3) return 0;
    int across = mux_band_divider_at(m, true, row, col), down = mux_band_divider_at(m, false, row, col);
    return (across + 1) | (down + 1) << 8;
}

/* The dividers in hit to (row, col); to (-1, -1) evens them out. */
static void move(struct mux *m, int hit, int row, int col) {
    /* Restore on motion so the original press stays on the name bar.
     * The divider index follows the same quad cuts in both layouts. */
    if (m->grid) {
        m->grid = false;
        mux_relayout(m);
    }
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
        if (was) m->dirty = true;
        m->adj_drag = 0;
        return was && release;
    }
    if (!motion) {
        int hit = (b & 3) == 0 ? dividers_at(m, row, col) : 0;
        struct pane *p = mux_pane_at(m, row, col);
        /* Name boxes, orientation controls, and close buttons keep their own clicks. */
        if (hit && p && row == p->brow) {
            bool in_box = col >= p->box_col && col < p->box_col + p->box_w;
            bool in_mark = p->mark_col >= 0 && col >= p->mark_col && col < p->mark_col + 3;
            bool in_close = p->close_col >= 0 && col >= p->close_col - 1 && col <= p->close_col + 1;
            if (in_box || in_mark || in_close) hit = 0;
        }
        if (hit) mux_split_ratios(m, m->adj_ratio[0], m->adj_ratio[1]);
        if (hit && hit == m->adj_last && m->now - m->adj_press_ms < ADJUST_DOUBLE_MS) {
            move(m, hit, -1, -1);
            mux_move_layout(m);
            m->adj_drag = -1; /* consume the rest of this click so it never lands in the expanded pane */
            m->adj_last = 0;
            m->adj_press_ms = m->now;
            return true;
        }
        m->adj_drag = m->adj_last = hit;
        m->adj_press_ms = m->now;
        return false;
    }
    if (!m->adj_drag) return false;
    if (m->adj_drag < 0) return true;
    move(m, m->adj_drag, row, col);
    m->adj_last = 0; /* a drag is not the first press of two */
    mux_relayout(m);
    return true;
}
