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

/* Past the edge of the screen: the view moves one quad that way, half a
 * window, whether that quad holds a pane or not. At a zone's edge it goes
 * on into the next zone, onto the window across the border: two quads,
 * since the view never straddles two zones. The pane that comes into view
 * beside where you were becomes the active one. When none does, the
 * active pane stays if it is still in view, else the pane in view nearest
 * to it takes over. false at the map's edge. Why one quad, empty or not:
 * the screen moves as far as you ask, so it never jumps a gap, and an
 * empty part of the map is a place you can go. Why across zones: the
 * keyboard reaches every zone, as the mouse does. */
bool mux_shift(struct mux *m, char dir) {
    int dx = dir == 'C' ? 1 : dir == 'D' ? -1 : 0, dy = dir == 'B' ? 1 : dir == 'A' ? -1 : 0;
    int zx = m->vx / MUX_ZONE * MUX_ZONE, zy = m->vy / MUX_ZONE * MUX_ZONE; /* the zone's top-left quad */
    int nx = m->vx + dx, ny = m->vy + dy;
    bool cross = nx < zx || ny < zy || nx > zx + MUX_VIEW_MAX || ny > zy + MUX_VIEW_MAX;
    if (cross) nx += dx, ny += dy; /* onto the window across the border */
    if ((!dx && !dy) || nx < 0 || ny < 0 || nx > MUX_MAP - 2 || ny > MUX_MAP - 2) return false;
    struct pane *base[4];
    int stretched = mux_base_cells(m, base);
    int old_r = (base[0] == m->active || base[1] == m->active) ? 0 : 1;
    int old_c = (base[0] == m->active || base[2] == m->active) ? 0 : 1;
    mux_zoom_end_temporary(m);
    mux_slide_begin(m, nx, ny);
    m->vx = nx, m->vy = ny;
    mux_view_compute(m);
    struct pane *after[4];
    /* the slide draws whole windows, not a pane stretched over an empty one */
    if (stretched + mux_base_cells(m, after)) mux_slide_stop(m);
    /* the two cells that came into view, the one beside where you were
     * first; across from them, the two that were in view already. Into the
     * next zone every cell is new: the near side is beside where you were. */
    int lead[2], back = dx ? 1 : 2;
    if (dir == 'C') lead[0] = old_r * 2 + 1, lead[1] = !old_r * 2 + 1;
    else if (dir == 'D') lead[0] = old_r * 2, lead[1] = !old_r * 2;
    else if (dir == 'B') lead[0] = 2 + old_c, lead[1] = 2 + !old_c;
    else lead[0] = old_c, lead[1] = !old_c;
    if (cross) lead[0] ^= back, lead[1] ^= back;
    struct pane *best = after[lead[0]] ? after[lead[0]] : after[lead[1]];
    if (!best && in_cells(after, m->active)) best = m->active;
    if (!best) best = after[lead[0] ^ back] ? after[lead[0] ^ back] : after[lead[1] ^ back];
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
    if (bx < nx) nx = bx;
    if (bx > nx + 1) nx = bx - 1;
    if (by < ny) ny = by;
    if (by > ny + 1) ny = by - 1;
    /* inside the pane's zone: the view never straddles two */
    nx = nx < zx ? zx : nx > zx + MUX_VIEW_MAX ? zx + MUX_VIEW_MAX : nx;
    ny = ny < zy ? zy : ny > zy + MUX_VIEW_MAX ? zy + MUX_VIEW_MAX : ny;
    mux_view_clamp(&nx, &ny);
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
