/* console/mux_adjust.c - dragging the screen's two lines with the mouse.
 *
 * The adjustment is of the screen as it is now, not of the layout: it is
 * not saved, no view or layout knows of it, and it ends when the screen
 * shows other panes (the view moved, a pane moved, opened or closed, a
 * view was turned on or off, a layout was loaded). Why not kept: a pane's
 * size follows from the places it holds, and an adjustment that outlived
 * the screen it was made on would have no window to belong to. Selecting
 * another pane on the same screen keeps it. */
#include "mux.h"

#define ADJUST_MIN_COLS 4 /* the least a side is left with */
#define ADJUST_MIN_ROWS 2
#define ADJUST_DOUBLE_MS 400 /* two presses on a line this close put it back in the middle */

/* The lines dragged from the middle, where the screen has room for them. */
void mux_adjust_lines(const struct mux *m, int rows, int cols, int *x, int *y) {
    if (m->adj_x > 0 && cols > 2 * ADJUST_MIN_COLS + 1) {
        *x = m->adj_x;
        if (*x < ADJUST_MIN_COLS) *x = ADJUST_MIN_COLS;
        if (*x > cols - 1 - ADJUST_MIN_COLS) *x = cols - 1 - ADJUST_MIN_COLS;
    }
    if (m->adj_y > 0 && rows > 2 * ADJUST_MIN_ROWS + 1) {
        *y = m->adj_y;
        if (*y < ADJUST_MIN_ROWS) *y = ADJUST_MIN_ROWS;
        if (*y > rows - 1 - ADJUST_MIN_ROWS) *y = rows - 1 - ADJUST_MIN_ROWS;
    }
}

/* Called with the panes the screen is about to show, before zoom takes
 * them: other panes than the adjustment was made for end it. */
void mux_adjust_keep(struct mux *m) {
    if (memcmp(m->adj_cell, m->cell, sizeof(m->adj_cell)) == 0) return;
    memcpy(m->adj_cell, m->cell, sizeof(m->adj_cell));
    m->adj_x = m->adj_y = 0;
    m->adj_drag = 0;
}

/* Which lines are under the pointer: 1 the one between left and right, 2
 * the one between top and bottom, 3 where they cross. A line is there only
 * where two panes meet. */
static int lines_at(const struct mux *m, int row, int col) {
    if (m->zoom || m->arows < 3 || m->tcols < 3) return 0;
    int split = col <= m->gx ? m->gyl : m->gyr, hit = 0;
    bool upper = row <= split, left = col <= m->gx;
    if (col == m->gx && m->cell[upper ? 0 : 2] != m->cell[upper ? 1 : 3]) hit |= 1;
    if (row == split && m->cell[left ? 0 : 1] != m->cell[left ? 2 : 3]) hit |= 2;
    if (col == m->gx && row == split && m->cell[0] != m->cell[2] && m->cell[1] != m->cell[3]) hit |= 2;
    return hit;
}

/* A press on a line starts a drag, and a second press soon after puts the
 * line back in the middle. True when the event was the drag's. A press is
 * never taken: on a name bar it still selects the pane. */
bool mux_adjust_mouse(struct mux *m, int b, int row, int col, bool release) {
    bool motion = (b & 32) != 0, wheel = (b & 64) != 0;
    if (wheel) return false;
    if (release || (motion && (b & 3) != 0)) {
        bool was = m->adj_drag != 0;
        m->adj_drag = 0;
        return was && release;
    }
    if (!motion) {
        int hit = (b & 3) == 0 ? lines_at(m, row, col) : 0;
        struct pane *p = mux_pane_at(m, row, col);
        /* a name box is for typing a new name, not for dragging */
        if (hit && p && row == p->brow && col >= p->box_col && col < p->box_col + p->box_w) hit = 0;
        if (hit && hit == m->adj_last && m->now - m->adj_press_ms < ADJUST_DOUBLE_MS) {
            if (hit & 1) m->adj_x = 0;
            if (hit & 2) m->adj_y = 0;
            hit = 0;
            mux_relayout(m);
        }
        m->adj_drag = m->adj_last = hit;
        m->adj_press_ms = m->now;
        return false;
    }
    if (!m->adj_drag) return false;
    int x = m->adj_x, y = m->adj_y;
    if (m->adj_drag & 1) m->adj_x = col > 0 ? col : 1;
    if (m->adj_drag & 2) m->adj_y = row > 0 ? row : 1;
    m->adj_last = 0; /* a drag is not the first press of two */
    if (x != m->adj_x || y != m->adj_y) mux_relayout(m);
    return true;
}
