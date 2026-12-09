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
 * Each column of quads in view gets a share of the screen's width by its
 * weight, and each row a share of its height (mux_adjust.c). */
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
    m->vw_want = w, m->vh_want = h;
    mux_view_size_fit(m);
    if (m->active) mux_set_focus(m, m->active);
    else mux_relayout(m);
    if (w > mux_view_w(m) || h > mux_view_h(m))
        mux_notice(m, "room for %d\xc3\x97%d at most", mux_view_w(m), mux_view_h(m)); /* short: a narrow name bar shows it */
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

/* TOTAL cells shared by K parts by weight: each gets MIN, and the rest goes
 * by weight. Each line's place comes from the weights before it, rounded
 * (half down), so moving weight between two parts moves only the line
 * between them (mux_adjust.c). Where there is not room for MIN each, the
 * parts share evenly. */
static void share(int total, const int *w, int k, int min, int *out) {
    long sum = 0, cum = 0;
    for (int i = 0; i < k; i++) sum += w[i] > 0 ? w[i] : 0;
    bool flat = total < k * min || sum <= 0;
    if (flat) min = total / k, sum = k;
    long extra = total - k * min, at = 0;
    for (int i = 0; i < k; i++) {
        cum += flat ? 1 : w[i] > 0 ? w[i] : 0;
        long next = i == k - 1 ? extra : (2 * extra * cum + sum - 1) / (2 * sum);
        out[i] = min + (int)(next - at);
        at = next;
    }
}

/* Where each column (or row) of quads in view starts, from the screen's
 * TOTAL cells: each segment (mux_view_segments) its share and a line
 * before each but the first; within a segment the first column that holds
 * a pane has it all, the others none. starts[n] is one past the edge. */
static void lay_out(const struct mux *m, bool cols, int total, const int *w, int min, int *starts) {
    int n = cols ? mux_view_w(m) : mux_view_h(m), seg[MUX_ZONE], wide[MUX_ZONE], ws[MUX_ZONE];
    long sw[MUX_ZONE];
    bool col[MUX_ZONE], row[MUX_ZONE];
    int parts = mux_view_segments(m, cols, w, seg, sw);
    for (int s = 0; s < parts; s++) ws[s] = sw[s] > 1000000 ? 1000000 : (int)sw[s];
    share(total - (parts - 1), ws, parts, min, wide);
    mux_view_live(m, col, row);
    const bool *live = cols ? col : row;
    bool given[MUX_ZONE] = {false};
    starts[0] = 0;
    for (int k = 0; k < n; k++) {
        int s = seg[k], first = !given[s] && (live[k] || k == n - 1 || seg[k + 1] != s);
        if (first) given[s] = true;
        starts[k + 1] = starts[k] + (first ? wide[s] : 0) + (k == n - 1 || seg[k + 1] != s);
    }
}

/* Where each column and row of quads in view starts on a screen of ROWS by
 * COLS: a line before each segment but the first, and gcs[vw], grs[vh]
 * one past the screen's edge. */
void mux_view_grid(struct mux *m, int rows, int cols) {
    int cw[MUX_ZONE], rw[MUX_ZONE];
    mux_adjust_weights(m, cw, rw);
    lay_out(m, true, cols, cw, MUX_QUAD_MIN_COLS, m->gcs);
    lay_out(m, false, rows, rw, MUX_QUAD_MIN_ROWS, m->grs);
}

/* The quads a pane covers in view, as a rectangle: columns c0 to c1 and
 * rows r0 to r1. False when it is not in view. */
bool mux_cells_span(const struct mux *m, const struct pane *p, int *c0, int *c1, int *r0, int *r1) {
    int w = mux_view_w(m), h = mux_view_h(m);
    *c0 = w, *r0 = h, *c1 = *r1 = -1;
    for (int c = 0; c < w * h; c++) {
        if (m->cell[c] != p) continue;
        int x = c % w, y = c / w;
        if (x < *c0) *c0 = x;
        if (x > *c1) *c1 = x;
        if (y < *r0) *r0 = y;
        if (y > *r1) *r1 = y;
    }
    return *c1 >= 0;
}
