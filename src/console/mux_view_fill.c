/* console/mux_view_fill.c - a view larger than 2 by 2 filled by its panes
 * (docs/view-redesign.md, section 7).
 *
 * Three steps give every quad in view to a pane:
 *
 *   1. Residents fill their own window, as its [|] or [-] says
 *      (mux_place_owner). Only quads of windows with no resident are free.
 *   2. Panes that have not grown - that cover no quad in view but their
 *      home - go next, in label order. Each grows over every free quad it
 *      lines up with: first in its window's direction ([|] up and down,
 *      [-] left and right), then the other way.
 *   3. Then turns, starting again at window 1: each window with panes in
 *      view grows as one block by one row or column of quads per turn, its
 *      direction first, until no free quad is left. The panes on the
 *      growing edge stretch over the new quads.
 *
 * The screen is then shared by segments (mux_view_segments): the columns
 * (or rows) between two lines that a pane ends on. A segment's share is by
 * the quads its panes had after step 1, so a window that grew keeps the
 * split between its panes.
 *
 * Why this order: a pane's place decides who claims free space, so both
 * results are reachable by moving a pane, with no view-wide setting; at 5A
 * a lone pane claims the empty window beside it, at 5B it already grew
 * into 5A and window 1 takes the space instead (the person's design,
 * 2026-12-08). */
#include "mux.h"

/* The columns and rows in view that hold a pane after step 1: they carry
 * the weights a segment is shared by (mux_view_segments, mux_adjust.c). */
void mux_view_live(const struct mux *m, bool *col, bool *row) {
    int n = mux_view_n(m);
    bool any = false;
    for (int k = 0; k < n; k++) col[k] = row[k] = n <= 2;
    if (n <= 2) return;
    for (int c = 0; c < n * n; c++)
        if (mux_view_place(m, m->vx + c % n, m->vy + c / n)) col[c % n] = row[c / n] = any = true;
    for (int k = 0; k < n && !any; k++) col[k] = row[k] = true;
}

/* A unit that grows: one pane (step 2) or one window's panes (step 3). */
struct unit {
    const struct mux *m;
    struct pane *pane; /* step 2 */
    int window;        /* step 3: zone * 9 + window */
};

static bool in_unit(const struct unit *u, const struct pane *p) {
    if (!p) return false;
    return u->pane ? p == u->pane : mux_slot_window(mux_base_slot(u->m, p)) == u->window;
}

/* The unit grown by one column (across) or row on side dir (-1 or 1), into
 * free quads along its whole edge. True when it grew. */
static bool grow_side(const struct unit *u, struct pane **cell, int n, bool across, int dir) {
    int c0 = n, c1 = -1, r0 = n, r1 = -1;
    for (int c = 0; c < n * n; c++)
        if (in_unit(u, cell[c])) {
            int x = c % n, y = c / n;
            c0 = x < c0 ? x : c0, c1 = x > c1 ? x : c1;
            r0 = y < r0 ? y : r0, r1 = y > r1 ? y : r1;
        }
    if (c1 < 0) return false;
    int edge = across ? (dir < 0 ? c0 : c1) : (dir < 0 ? r0 : r1), at = edge + dir;
    if (at < 0 || at >= n) return false;
    int lo = across ? r0 : c0, hi = across ? r1 : c1;
#define AT(k, i) (across ? (i) * n + (k) : (k) * n + (i))
    for (int i = lo; i <= hi; i++)
        if (cell[AT(at, i)] || !in_unit(u, cell[AT(edge, i)])) return false;
    for (int i = lo; i <= hi; i++) cell[AT(at, i)] = cell[AT(edge, i)];
#undef AT
    return true;
}

/* One row or column, the window's direction first. */
static bool grow_step(const struct unit *u, struct pane **cell, int n, bool across) {
    for (int k = 0; k < 4; k++)
        if (grow_side(u, cell, n, k < 2 ? across : !across, k % 2 ? 1 : -1)) return true;
    return false;
}

/* The view's quads from the base, with each window's H or V from wide. */
static int fill(const struct mux *m, const bool *wide, struct pane **cell) {
    int n = mux_view_n(m), zone = mux_view_zone(m), given = 0;
    bool was[MUX_VIEW_CELLS];
    for (int c = 0; c < n * n; c++) {
        cell[c] = mux_place_owner(wide, m->base, m->vx + c % n, m->vy + c / n);
        was[c] = cell[c] != NULL;
    }
    if (n <= 2) return 0;
    /* step 2: who has not grown, found before anyone grows */
    struct pane *fresh[MUX_VIEW_CELLS];
    int nfresh = 0;
    for (int r = zone * 36; r < zone * 36 + 36; r++) {
        int s = mux_rank_slot(r);
        struct pane *p = m->base[s];
        bool home = false, other = false;
        for (int c = 0; p && c < n * n; c++)
            if (cell[c] == p) {
                if (mux_base_slot(m, p) == (m->vy + c / n) * MUX_MAP + m->vx + c % n) home = true;
                else other = true;
            }
        if (home && !other) fresh[nfresh++] = p;
    }
    for (int i = 0; i < nfresh; i++) {
        struct unit u = {m, fresh[i], -1};
        bool across = wide[mux_slot_window(mux_base_slot(m, fresh[i]))];
        for (int k = 0; k < 4; k++)
            while (grow_side(&u, cell, n, k < 2 ? across : !across, k % 2 ? 1 : -1)) {}
    }
    /* step 3: turns, window by window */
    for (bool more = true; more;) {
        more = false;
        for (int w = zone * 9; w < zone * 9 + 9; w++) {
            struct unit u = {m, NULL, w};
            if (grow_step(&u, cell, n, wide[w])) more = true;
        }
    }
    for (int c = 0; c < n * n; c++) given += !was[c] && cell[c];
    return given;
}

int mux_view_fill(const struct mux *m, struct pane **cell) {
    return fill(m, m->wide, cell);
}

/* Whether a click on window w's H or V (zone * 9 + window) changes the
 * screen or its windows: within the window, when a free quad has a pane
 * beside it and a pane above or below it; in a view past 2 by 2, also when
 * the view would be filled otherwise. Why ask: the [|] or [-] shows only
 * where a click on it does something. */
bool mux_window_hv_matters(const struct mux *m, int w) {
    if (w < 0 || w >= MUX_WINDOWS) return false;
    for (int q = 0; q < 4; q++) {
        int s = mux_rank_slot(w * 4 + q), x = s % MUX_MAP, y = s / MUX_MAP;
        if (!m->base[s] && m->base[y * MUX_MAP + (x ^ 1)] && m->base[(y ^ 1) * MUX_MAP + x]) return true;
    }
    int n = mux_view_n(m);
    if (n <= 2 || w / 9 != mux_view_zone(m) || !mux_window_residents(m->base, w)) return false;
    bool flipped[MUX_WINDOWS];
    struct pane *a[MUX_VIEW_CELLS], *b[MUX_VIEW_CELLS];
    memcpy(flipped, m->wide, sizeof(flipped));
    flipped[w] = !flipped[w];
    fill(m, m->wide, a);
    fill(m, flipped, b);
    return memcmp(a, b, sizeof(a[0]) * (size_t)(n * n)) != 0;
}

int mux_view_segments(const struct mux *m, bool cols, const int *w, int *seg, long *sw) {
    int n = mux_view_n(m), count = 0;
    if (n <= 2) {
        for (int k = 0; k < n; k++) seg[k] = k, sw[k] = w[k];
        return n;
    }
    bool col[MUX_ZONE], row[MUX_ZONE];
    mux_view_live(m, col, row);
    const bool *live = cols ? col : row;
#define AT(band, k) (cols ? (band) * n + (k) : (k) * n + (band))
    for (int k = 0; k < n; k++) {
        bool line = false;
        for (int b = 0; b < n && k > 0 && !line; b++) line = m->cell[AT(b, k - 1)] != m->cell[AT(b, k)];
        if (k > 0 && line) count++;
        seg[k] = count;
    }
    count++;
    for (int s = 0; s < count; s++) {
        sw[s] = 0;
        for (int b = 0; b < n; b++) { /* the band where its panes had most */
            long had = 0;
            for (int k = 0; k < n; k++)
                if (seg[k] == s && live[k] && mux_view_place(m, m->vx + AT(b, k) % n, m->vy + AT(b, k) / n)) had += w[k];
            if (had > sw[s]) sw[s] = had;
        }
        if (!sw[s]) sw[s] = 1;
    }
#undef AT
    return count;
}
