/* console/mux_nav.c - selecting the adjacent pane, moving the view past
 * the screen's edge, and moving a pane. */
#include "mux.h"

/* The pane on screen next to the active one that way ('A' up, 'B' down, 'C'
 * right, 'D' left), NULL if none. Read from the view without zoom, so the
 * arrows reach a zoomed pane's neighbors and zoom follows the selection. */
struct pane *mux_neighbor(const struct mux *m, char dir) {
    const struct pane *f = m->active;
    if (!f || !f->visible || m->tcols < 3 || m->arows < 3) return NULL;
    struct pane *cell[MUX_VIEW_CELLS];
    mux_base_cells(m, cell);
    int n = mux_view_n(m);
    for (int i = 0; i < n; i++) /* row (or column) i, from the top (or the left) */
        for (int k = 0; k + 1 < n; k++) {
            struct pane *l = cell[i * n + k], *r = cell[i * n + k + 1], *u = cell[k * n + i], *d = cell[(k + 1) * n + i];
            if (dir == 'C' && l == f && r && r != f) return r;
            if (dir == 'D' && r == f && l && l != f) return l;
            if (dir == 'B' && u == f && d && d != f) return d;
            if (dir == 'A' && d == f && u && u != f) return u;
        }
    return NULL;
}

/* Past the edge of the screen: the view moves one quad that way, half a
 * window, whether that quad holds a pane or not. At a zone's edge it goes
 * on into the next zone, onto the window across the border, since the view
 * never straddles two zones. The pane that comes into view beside where
 * you were becomes the active one. When none does, the active pane stays
 * if it is still in view, else the pane in view nearest to it takes over. false at the map's edge. Why one quad, empty or not:
 * the screen moves as far as you ask, so it never jumps a gap, and an
 * empty part of the map is a place you can go. Why across zones: the
 * keyboard reaches every zone, as the mouse does. */
bool mux_shift(struct mux *m, char dir) {
    int dx = dir == 'C' ? 1 : dir == 'D' ? -1 : 0, dy = dir == 'B' ? 1 : dir == 'A' ? -1 : 0;
    int n = mux_view_n(m), far = MUX_ZONE - n;
    int zx = m->vx / MUX_ZONE * MUX_ZONE, zy = m->vy / MUX_ZONE * MUX_ZONE; /* the zone's top-left quad */
    int nx = m->vx + dx, ny = m->vy + dy;
    bool cross = nx < zx || ny < zy || nx > zx + far || ny > zy + far;
    if (nx > zx + far) nx = zx + MUX_ZONE; /* onto the window across the border */
    if (nx < zx) nx = zx - MUX_ZONE + far;
    if (ny > zy + far) ny = zy + MUX_ZONE;
    if (ny < zy) ny = zy - MUX_ZONE + far;
    if ((!dx && !dy) || nx < 0 || ny < 0 || nx > MUX_MAP - n || ny > MUX_MAP - n) return false;
    struct pane *base[MUX_VIEW_CELLS], *after[MUX_VIEW_CELLS];
    int stretched = mux_base_cells(m, base), ar = 0, ac = 0;
    for (int c = 0; c < n * n; c++)
        if (base[c] == m->active) {
            ar = c / n, ac = c % n;
            break;
        }
    mux_zoom_end_temporary(m);
    mux_slide_begin(m, nx, ny);
    m->vx = nx, m->vy = ny;
    mux_view_compute(m);
    /* the slide draws whole windows, not a pane stretched over an empty one */
    if (stretched + mux_base_cells(m, after)) mux_slide_stop(m);
    /* the line of quads that came into view, the one beside where you were
     * first, then out from it; then, if the active pane is still in view,
     * that one; else the lines behind. Into the next zone every quad is
     * new: the near side is beside where you were. */
    bool across = dx != 0;
    int lead = dx > 0 || dy > 0 ? n - 1 : 0, step = lead ? -1 : 1, along = across ? ar : ac;
    if (cross) lead = n - 1 - lead, step = -step;
    struct pane *best = NULL;
    for (int depth = 0; depth < n && !best; depth++) {
        if (depth == 1 && mux_cells_have(m, after, m->active)) best = m->active;
        for (int d = 0; d < 2 * n && !best; d++) {
            int at = along + (d % 2 ? -(d + 1) / 2 : d / 2), line = lead + step * depth;
            if (at >= 0 && at < n) best = after[across ? at * n + line : line * n + at];
        }
    }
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

/* Move the active pane one quad that way, across a zone's border too. A
 * pane in the way trades homes with it (mux_base_step). The view follows
 * the pane, into its zone when it crosses. Zoom stays as it is. */
bool mux_move_pane(struct mux *m, char dir) {
    struct pane *f = m->active;
    int s = mux_base_slot(m, f);
    if (s < 0) return mux_notice(m, "no pane here to move"), false;
    if (!mux_move_allowed(m)) return false;
    int dx = dir == 'C' ? 1 : dir == 'D' ? -1 : 0, dy = dir == 'B' ? 1 : dir == 'A' ? -1 : 0;
    int ax = s % MUX_MAP, ay = s / MUX_MAP, bx = ax + dx, by = ay + dy;
    if (bx < 0 || by < 0 || bx >= MUX_MAP || by >= MUX_MAP) {
        mux_notice(m, "the map ends there");
        return false;
    }
    int nx = m->vx, ny = m->vy, zx = bx / MUX_ZONE * MUX_ZONE, zy = by / MUX_ZONE * MUX_ZONE;
    int last = mux_view_n(m) - 1, far = MUX_ZONE - 1 - last;
    if (bx < nx) nx = bx;
    if (bx > nx + last) nx = bx - last;
    if (by < ny) ny = by;
    if (by > ny + last) ny = by - last;
    /* inside the pane's zone: the view never straddles two */
    nx = nx < zx ? zx : nx > zx + far ? zx + far : nx;
    ny = ny < zy ? zy : ny > zy + far ? zy + far : ny;
    mux_view_clamp(m, &nx, &ny);
    if (nx != m->vx || ny != m->vy) mux_slide_begin(m, nx, ny);
    else if (!m->zoom) mux_glide_begin(m, f); /* zoomed, the pane fills the screen before and after */
    (void)mux_base_step(m, f, dx, dy);
    m->vx = nx, m->vy = ny;
    mux_relayout(m);
    mux_set_focus(m, f);
    return true;
}

/* A split (the prefix then |, - or /): a new terminal in the quad beside
 * the active pane's home (dx), above or below it (dy), or diagonal (both),
 * in the same window. The quad must be free. No temporary zoom: a split is
 * made to see both panes. */
void mux_split(struct mux *m, int dx, int dy) {
    int s = mux_base_slot(m, m->active);
    if (s < 0) {
        mux_notice(m, "no pane here to split");
        return;
    }
    if (m->sort || m->arr != ARR_BASE) { /* those views put panes elsewhere: the new quad would not be beside it */
        mux_notice(m, "Split needs the base layout. Turn off %s first.", m->sort ? "Sort" : m->arr == ARR_SPREAD ? "Spread" : "Quadrants");
        return;
    }
    int to = (s / MUX_MAP ^ dy) * MUX_MAP + (s % MUX_MAP ^ dx);
    if (m->base[to]) {
        char at[BACKMUX_LABEL_MAX];
        mux_quad_label(to, at);
        mux_notice(m, "%s is taken", at);
        return;
    }
    if (mux_pane_total(m) >= MUX_MAX_PANES) {
        mux_notice(m, MUX_PANES_FULL);
        return;
    }
    mux_new_terminal(m, to);
}
