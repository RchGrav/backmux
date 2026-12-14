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

/* A terminal resize changes which quads fit, without selecting a different
 * pane. Keep a quad owned by the zoomed pane in the fitted view. Restore
 * the original origin as space returns, unless the user moved the view. */
void mux_fit_zoom_on_resize(struct mux *m) {
    if (!m->zoom || !m->active || !m->active->visible) return;
    int home = mux_base_slot(m, m->active);
    if (home < 0 || mux_slot_rank(home) / 36 != mux_view_zone(m)) return;
    int origin = m->vy * MUX_MAP + m->vx;
    if (!m->zoom_fit.valid || origin != m->zoom_fit.fitted)
        m->zoom_fit.saved = origin;
    m->vx = m->zoom_fit.saved % MUX_MAP;
    m->vy = m->zoom_fit.saved / MUX_MAP;
    mux_view_size_fit(m);
    struct pane *cell[MUX_VIEW_CELLS];
    mux_base_cells(m, cell);
    if (!mux_cells_have(m, cell, m->active)) {
        int x = home % MUX_MAP, y = home / MUX_MAP;
        if (x < m->vx) m->vx = x;
        if (x >= m->vx + m->vw) m->vx = x - m->vw + 1;
        if (y < m->vy) m->vy = y;
        if (y >= m->vy + m->vh) m->vy = y - m->vh + 1;
    }
    m->zoom_fit.fitted = m->vy * MUX_MAP + m->vx;
    m->zoom_fit.valid = m->zoom_fit.saved != m->zoom_fit.fitted;
}

/* Fit the requested size before positioning the window so the opposite
 * corner stays fixed even when the terminal limits the drag. */
static void resize_window(struct mux *m, int w, int h, bool drag, bool left, bool top) {
    w = w < 1 ? 1 : w > MUX_ZONE ? MUX_ZONE : w;
    h = h < 1 ? 1 : h > MUX_ZONE ? MUX_ZONE : h;
    int ww, wh;
    mux_view_wanted(m, &ww, &wh);
    if (w == ww && h == wh && w == mux_view_w(m) && h == mux_view_h(m)) return;
    struct mux_part old[MUX_VIEW_CELLS];
    /* A second handle drag can arrive before the previous move ends. */
    int n = m->edges.count ? m->edges.count : m->nparts;
    memcpy(old, m->edges.count ? m->edges.shown : m->part, sizeof(old));
    int right = m->vx + mux_view_w(m), bottom = m->vy + mux_view_h(m);
    m->vw_want = w, m->vh_want = h;
    mux_view_size_fit(m);
    if (left) m->vx = right - mux_view_w(m);
    if (top) m->vy = bottom - mux_view_h(m);
    if (!drag && m->active && m->active->visible) mux_set_focus(m, m->active);
    else {
        mux_relayout(m);
        mux_focus_in_view(m);
    }
    mux_animate_layout(m, old, n);
    if (w > mux_view_w(m) || h > mux_view_h(m))
        mux_notice(m, "room for %d\xc3\x97%d at most", mux_view_w(m), mux_view_h(m));
}

void mux_view_size_set(struct mux *m, int w, int h) {
    resize_window(m, w, h, false, false, false);
}

void mux_view_resize_corner(struct mux *m, int w, int h, bool left, bool top) {
    resize_window(m, w, h, true, left, top);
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

/* A motion preview shows the original cells until the window lands. */
int mux_base_cells(const struct mux *m, struct pane **cell) {
    if (!m->dry) return mux_view_fill(m, cell);
    int w = mux_view_w(m);
    for (int c = 0; c < w * mux_view_h(m); c++) cell[c] = mux_view_place(m, m->vx + c % w, m->vy + c / w);
    return 0;
}

bool mux_cells_have(const struct mux *m, struct pane *const *cell, const struct pane *p) {
    for (int c = 0; p && c < mux_view_w(m) * mux_view_h(m); c++)
        if (cell[c] == p) return true;
    return false;
}
