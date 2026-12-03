/* console/mux_nav.c - selecting the adjacent pane, moving the view past
 * the screen's edge, and moving a pane. */
#include "mux.h"

static bool in_cells(struct pane *const cell[4], const struct pane *p) {
    return p && (cell[0] == p || cell[1] == p || cell[2] == p || cell[3] == p);
}

/* The pane on screen next to the active one that way ('A' up, 'B' down, 'C'
 * right, 'D' left), NULL if none. Read from the view without zoom, so the
 * arrows reach a zoomed pane's neighbors and zoom follows the selection. */
struct pane *mux_neighbor(const struct mux *m, char dir) {
    const struct pane *f = m->active;
    if (!f || !f->visible || m->tcols < 3 || m->arows < 3) return NULL;
    struct pane *cell[4];
    mux_base_cells(m, cell);
    for (int i = 0; i < 2; i++) {
        if (dir == 'C' && cell[i * 2] == f && cell[i * 2 + 1] && cell[i * 2 + 1] != f) return cell[i * 2 + 1];
        if (dir == 'D' && cell[i * 2 + 1] == f && cell[i * 2] && cell[i * 2] != f) return cell[i * 2];
        if (dir == 'B' && cell[i] == f && cell[2 + i] && cell[2 + i] != f) return cell[2 + i];
        if (dir == 'A' && cell[2 + i] == f && cell[i] && cell[i] != f) return cell[i];
    }
    return NULL;
}

/* A pane that would come into view there: not one in the current unzoomed
 * view already. */
static bool incoming(const struct mux *m, struct pane *const base[4], int qx, int qy) {
    const struct pane *p = mux_view_place(m, qx, qy);
    return p && !in_cells(base, p);
}

static bool column_has(const struct mux *m, struct pane *const base[4], int qx) {
    return incoming(m, base, qx, m->vy) || incoming(m, base, qx, m->vy + 1);
}

static bool row_has(const struct mux *m, struct pane *const base[4], int qy) {
    return incoming(m, base, m->vx, qy) || incoming(m, base, m->vx + 1, qy);
}

/* Past the edge of the screen: the view moves half a window that way (past
 * quadrants with nothing in them), and the pane that comes into view next
 * to where you were becomes the active one. false at the grid's edge. */
bool mux_shift(struct mux *m, char dir) {
    struct pane *base[4];
    mux_base_cells(m, base);
    int nx = m->vx, ny = m->vy;
    bool found = false;
    if (dir == 'C')
        for (nx = m->vx + 1; nx <= MUX_VIEW_MAX && !found; nx++) found = column_has(m, base, nx + 1);
    else if (dir == 'D')
        for (nx = m->vx - 1; nx >= 0 && !found; nx--) found = column_has(m, base, nx);
    else if (dir == 'B')
        for (ny = m->vy + 1; ny <= MUX_VIEW_MAX && !found; ny++) found = row_has(m, base, ny + 1);
    else if (dir == 'A')
        for (ny = m->vy - 1; ny >= 0 && !found; ny--) found = row_has(m, base, ny);
    if (!found) return false;
    if (dir == 'C') nx--;
    if (dir == 'D') nx++;
    if (dir == 'B') ny--;
    if (dir == 'A') ny++;
    if (dir == 'C' || dir == 'D') ny = m->vy;
    else nx = m->vx;
    int old_r = (base[0] == m->active || base[1] == m->active) ? 0 : 1;
    int old_c = (base[0] == m->active || base[2] == m->active) ? 0 : 1;
    mux_slide_begin(m, nx, ny);
    m->vx = nx, m->vy = ny;
    mux_view_compute(m);
    struct pane *after[4];
    mux_base_cells(m, after);
    struct pane *best = NULL;
    if (dir == 'C') best = after[old_r * 2 + 1] ? after[old_r * 2 + 1] : after[(!old_r) * 2 + 1];
    else if (dir == 'D') best = after[old_r * 2] ? after[old_r * 2] : after[(!old_r) * 2];
    else if (dir == 'B') best = after[2 + old_c] ? after[2 + old_c] : after[2 + !old_c];
    else if (dir == 'A') best = after[old_c] ? after[old_c] : after[!old_c];
    if (best) mux_set_focus(m, best);
    else mux_relayout(m);
    return true;
}

/* Whether panes can be moved now: only in the base layout, because Sort,
 * Spread, and Quadrants compute each pane's place and would not keep a
 * moved pane where it was put. Says so when they cannot. */
bool mux_move_allowed(struct mux *m) {
    if (!m->sort && m->arr == ARR_BASE) return true;
    mux_notice(m, "Move needs the base layout. Turn off %s first.", m->sort ? "Sort" : m->arr == ARR_SPREAD ? "Spread" : "Quadrants");
    return false;
}

/* Move the active pane one place that way. A pane in the way trades homes
 * with it (mux_base_step). The view follows the pane. Zoom stays as it is. */
bool mux_move_pane(struct mux *m, char dir) {
    struct pane *f = m->active;
    int s = mux_base_slot(m, f);
    if (s < 0) return mux_notice(m, "no pane here to move"), false;
    if (!mux_move_allowed(m)) return false;
    int dx = dir == 'C' ? 1 : dir == 'D' ? -1 : 0, dy = dir == 'B' ? 1 : dir == 'A' ? -1 : 0;
    int bx = s % MUX_MAP + dx, by = s / MUX_MAP + dy;
    if (bx < 0 || by < 0 || bx >= MUX_MAP || by >= MUX_MAP) {
        mux_notice(m, "the map ends there");
        return false;
    }
    int nx = m->vx, ny = m->vy;
    if (bx < nx) nx = bx;
    if (bx > nx + 1) nx = bx - 1;
    if (by < ny) ny = by;
    if (by > ny + 1) ny = by - 1;
    if (nx < 0) nx = 0;
    if (ny < 0) ny = 0;
    if (nx > MUX_VIEW_MAX) nx = MUX_VIEW_MAX;
    if (ny > MUX_VIEW_MAX) ny = MUX_VIEW_MAX;
    if (nx != m->vx || ny != m->vy) mux_slide_begin(m, nx, ny);
    else if (!m->zoom) mux_glide_begin(m, f); /* zoomed, the pane fills the screen before and after */
    (void)mux_base_step(m, f, dx, dy);
    m->vx = nx, m->vy = ny;
    mux_relayout(m);
    mux_set_focus(m, f);
    return true;
}
