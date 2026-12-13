/* console/mux_view.c - the view's size, the quads it shows, and where each
 * column and row of them falls on the screen (docs/view-redesign.md,
 * section 4).
 *
 * The view shows vw by vh quads, each 1 to 6: 2 by 2 (one window's worth)
 * is the usual view, and the zoom bar (mux_zoom_panel.c) sets each axis. A
 * terminal too small for the size chosen shows fewer on that axis, each
 * quad at least VIEW_MIN_COLS by VIEW_MIN_ROWS cells, and the size chosen
 * comes back when the terminal grows. Why a limit: past it a pane is too
 * small to use.
 *
 * Where each pane in view goes on the screen is mux_band.c's. */
#include "mux.h"

#define VIEW_MIN_COLS 20
#define VIEW_MIN_ROWS 6

static int axis(int n) {
    return n >= 1 && n <= MUX_ZONE ? n : 2;
}

int mux_view_w(const struct mux *m) {
    return axis(m->vw);
}

int mux_view_h(const struct mux *m) {
    return axis(m->vh);
}

/* The largest view the terminal has room for, 1 by 1 at least. */
void mux_view_fit(const struct mux *m, int *w, int *h) {
    int rows = m->trows - (mux_bar_on(m) ? 1 : 0);
    for (*w = MUX_ZONE; *w > 1 && *w * (VIEW_MIN_COLS + 1) - 1 > m->tcols;) --*w;
    for (*h = MUX_ZONE; *h > 1 && *h * (VIEW_MIN_ROWS + 1) - 1 > rows;) --*h;
}

/* The size chosen, and the size shown: the chosen one where it fits. */
void mux_view_wanted(const struct mux *m, int *w, int *h) {
    *w = axis(m->vw_want), *h = axis(m->vh_want);
}

void mux_view_size_fit(struct mux *m) {
    int fw, fh, ww, wh;
    mux_view_fit(m, &fw, &fh);
    mux_view_wanted(m, &ww, &wh);
    m->vw = ww < fw ? ww : fw, m->vh = wh < fh ? wh : fh;
    mux_view_clamp(m, &m->vx, &m->vy);
}

/* Choose the view's size: the screen keeps its top-left place where the
 * size allows, and the active pane stays in view. */
void mux_view_size_set(struct mux *m, int w, int h) {
    w = w < 1 ? 1 : w > MUX_ZONE ? MUX_ZONE : w;
    h = h < 1 ? 1 : h > MUX_ZONE ? MUX_ZONE : h;
    int ww, wh;
    mux_view_wanted(m, &ww, &wh);
    if (w == ww && h == wh && w == mux_view_w(m) && h == mux_view_h(m)) return;
    struct mux_part old[MUX_VIEW_CELLS];
    /* A second handle drag can arrive before the previous move ends. */
    int n = m->edges.count ? m->edges.shown_count : m->nparts;
    memcpy(old, m->edges.count ? m->edges.shown : m->part, sizeof(old));
    m->vw_want = w, m->vh_want = h;
    mux_view_size_fit(m);
    if (m->active && m->active->visible) mux_set_focus(m, m->active);
    else {
        mux_relayout(m);
        mux_focus_in_view(m);
    }
    mux_animate_layout(m, old, n, LAYOUT_RESIZE);
    if (w > mux_view_w(m) || h > mux_view_h(m))
        mux_notice(m, "room for %d\xc3\x97%d at most", mux_view_w(m), mux_view_h(m));
}

/* A view's top-left quad, kept on the map and inside the zone that quad is
 * in: the view's size short of the zone's right and bottom edges. */
void mux_view_clamp(const struct mux *m, int *vx, int *vy) {
    int *v[2] = {vx, vy}, far[2] = {MUX_ZONE - mux_view_w(m), MUX_ZONE - mux_view_h(m)};
    for (int k = 0; k < 2; k++) {
        if (*v[k] < 0) *v[k] = 0;
        if (*v[k] > MUX_MAP - 1) *v[k] = MUX_MAP - 1;
        int edge = *v[k] / MUX_ZONE * MUX_ZONE;
        if (*v[k] > edge + far[k]) *v[k] = edge + far[k];
    }
}

/* The pane drawn on each quad of the view (row * vw + column). In a 2 by 2
 * view half way into an empty window, a quad over it goes to the pane
 * beside it on screen, as a free quad goes to its neighbour within a
 * window: across the line into the empty window first (above or below it
 * when the screen is half a window down or up, beside it when half a window
 * across), then the other way, then diagonally. A larger view is filled by
 * the fill rule (mux_view_fill.c). Returns how many quads went to a pane
 * beside them. */
int mux_base_cells(const struct mux *m, struct pane **cell) {
    int w = mux_view_w(m), given = 0;
    for (int c = 0; c < w * mux_view_h(m); c++) cell[c] = mux_view_place(m, m->vx + c % w, m->vy + c / w);
    /* Empty windows stay empty until the view lands. */
    if (m->dry) return 0;
    if (w != 2 || mux_view_h(m) != 2) return mux_view_fill(m, cell);
    struct pane *own[4];
    memcpy(own, cell, sizeof(own));
    bool across = (m->vx & 1) && !(m->vy & 1); /* the line into the empty window is upright */
    for (int c = 0; c < 4; c++) {
        if (own[c]) continue;
        struct pane *above_below = own[c ^ 2], *beside = own[c ^ 1];
        cell[c] = across ? (beside ? beside : above_below) : (above_below ? above_below : beside);
        if (!cell[c]) cell[c] = own[c ^ 3];
        given += cell[c] != NULL;
    }
    return given;
}

bool mux_cells_have(const struct mux *m, struct pane *const *cell, const struct pane *p) {
    for (int c = 0; p && c < mux_view_w(m) * mux_view_h(m); c++)
        if (cell[c] == p) return true;
    return false;
}
