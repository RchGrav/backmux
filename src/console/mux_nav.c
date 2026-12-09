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
    int w = mux_view_w(m), h = mux_view_h(m);
    for (int y = 0; y < h; y++) /* beside each other, row by row */
        for (int x = 0; x + 1 < w; x++) {
            struct pane *l = cell[y * w + x], *r = cell[y * w + x + 1];
            if (dir == 'C' && l == f && r && r != f) return r;
            if (dir == 'D' && r == f && l && l != f) return l;
        }
    for (int x = 0; x < w; x++) /* above and below, column by column */
        for (int y = 0; y + 1 < h; y++) {
            struct pane *u = cell[y * w + x], *d = cell[(y + 1) * w + x];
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
    int w = mux_view_w(m), h = mux_view_h(m), farx = MUX_ZONE - w, fary = MUX_ZONE - h;
    int zx = m->vx / MUX_ZONE * MUX_ZONE, zy = m->vy / MUX_ZONE * MUX_ZONE; /* the zone's top-left quad */
    int nx = m->vx + dx, ny = m->vy + dy;
    bool cross = nx < zx || ny < zy || nx > zx + farx || ny > zy + fary;
    if (nx > zx + farx) nx = zx + MUX_ZONE; /* onto the window across the border */
    if (nx < zx) nx = zx - MUX_ZONE + farx;
    if (ny > zy + fary) ny = zy + MUX_ZONE;
    if (ny < zy) ny = zy - MUX_ZONE + fary;
    if ((!dx && !dy) || nx < 0 || ny < 0 || nx > MUX_MAP - w || ny > MUX_MAP - h) return false;
    struct pane *base[MUX_VIEW_CELLS], *after[MUX_VIEW_CELLS];
    int stretched = mux_base_cells(m, base), ar = 0, ac = 0;
    for (int c = 0; c < w * h; c++)
        if (base[c] == m->active) {
            ar = c / w, ac = c % w;
            break;
        }
    mux_slide_begin(m, nx, ny);
    m->vx = nx, m->vy = ny;
    mux_base_refresh(m);
    /* the slide draws whole windows, not a pane stretched over an empty one */
    if (stretched + mux_base_cells(m, after)) mux_slide_stop(m);
    /* the line of quads that came into view, the one beside where you were
     * first, then out from it; then, if the active pane is still in view,
     * that one; else the lines behind. Into the next zone every quad is
     * new: the near side is beside where you were. */
    bool across = dx != 0;
    int lines = across ? w : h, span = across ? h : w; /* the lines of quads, and the quads along each */
    int lead = dx > 0 || dy > 0 ? lines - 1 : 0, step = lead ? -1 : 1, along = across ? ar : ac;
    if (cross) lead = lines - 1 - lead, step = -step;
    struct pane *best = NULL;
    for (int depth = 0; depth < lines && !best; depth++) {
        if (depth == 1 && mux_cells_have(m, after, m->active)) best = m->active;
        for (int d = 0; d < 2 * span && !best; d++) {
            int at = along + (d % 2 ? -(d + 1) / 2 : d / 2), line = lead + step * depth;
            if (at >= 0 && at < span) best = after[across ? at * w + line : line * w + at];
        }
    }
    if (best) mux_set_focus(m, best);
    else mux_relayout(m);
    return true;
}

/* Move the active pane one quad that way, across a zone's border too. A
 * pane in the way trades homes with it (mux_base_step). The view follows
 * the pane, into its zone when it crosses. Zoom stays as it is. */
bool mux_move_pane(struct mux *m, char dir) {
    struct pane *f = m->active;
    int s = mux_base_slot(m, f);
    if (s < 0) return mux_notice(m, "no pane here to move"), false;
    int dx = dir == 'C' ? 1 : dir == 'D' ? -1 : 0, dy = dir == 'B' ? 1 : dir == 'A' ? -1 : 0;
    int ax = s % MUX_MAP, ay = s / MUX_MAP, bx = ax + dx, by = ay + dy;
    if (bx < 0 || by < 0 || bx >= MUX_MAP || by >= MUX_MAP) {
        mux_notice(m, "the map ends there");
        return false;
    }
    int nx = m->vx, ny = m->vy, zx = bx / MUX_ZONE * MUX_ZONE, zy = by / MUX_ZONE * MUX_ZONE;
    int lastx = mux_view_w(m) - 1, lasty = mux_view_h(m) - 1, farx = MUX_ZONE - 1 - lastx, fary = MUX_ZONE - 1 - lasty;
    if (bx < nx) nx = bx;
    if (bx > nx + lastx) nx = bx - lastx;
    if (by < ny) ny = by;
    if (by > ny + lasty) ny = by - lasty;
    /* inside the pane's zone: the view never straddles two */
    nx = nx < zx ? zx : nx > zx + farx ? zx + farx : nx;
    ny = ny < zy ? zy : ny > zy + fary ? zy + fary : ny;
    mux_view_clamp(m, &nx, &ny);
    if (nx != m->vx || ny != m->vy) mux_slide_begin(m, nx, ny);
    else if (!m->zoom) mux_glide_begin(m, f); /* zoomed, the pane fills the screen before and after */
    (void)mux_base_step(m, f, dx, dy);
    m->vx = nx, m->vy = ny;
    mux_relayout(m);
    mux_set_focus(m, f);
    return true;
}

