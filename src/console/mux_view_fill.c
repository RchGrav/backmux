/* console/mux_view_fill.c - a view other than 2 by 2 filled by its panes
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
 * The screen is then shared by the ratios of the columns and rows the
 * panes held after step 1 (mux_band.c), so a window that grew keeps the
 * split between its panes.
 *
 * Why this order: a pane's place decides who claims free space, so both
 * results are reachable by moving a pane, with no view-wide setting; at 5A
 * a lone pane claims the empty window beside it, at 5B it already grew
 * into 5A and window 1 takes the space instead (the person's design,
 * 2026-12-08). */
#include "mux.h"

static bool two_by_two(const struct mux *m) {
    return mux_view_w(m) == 2 && mux_view_h(m) == 2;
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
static bool grow_side(const struct unit *u, struct pane **cell, int w, int h, bool across, int dir) {
    int c0 = w, c1 = -1, r0 = h, r1 = -1;
    for (int c = 0; c < w * h; c++)
        if (in_unit(u, cell[c])) {
            int x = c % w, y = c / w;
            c0 = x < c0 ? x : c0, c1 = x > c1 ? x : c1;
            r0 = y < r0 ? y : r0, r1 = y > r1 ? y : r1;
        }
    if (c1 < 0) return false;
    int edge = across ? (dir < 0 ? c0 : c1) : (dir < 0 ? r0 : r1), at = edge + dir;
    if (at < 0 || at >= (across ? w : h)) return false;
    int lo = across ? r0 : c0, hi = across ? r1 : c1;
#define AT(k, i) (across ? (i) * w + (k) : (k) * w + (i))
    for (int i = lo; i <= hi; i++)
        if (cell[AT(at, i)] || !in_unit(u, cell[AT(edge, i)])) return false;
    for (int i = lo; i <= hi; i++) cell[AT(at, i)] = cell[AT(edge, i)];
#undef AT
    return true;
}

/* One row or column, the window's direction first. */
static bool grow_step(const struct unit *u, struct pane **cell, int w, int h, bool across) {
    for (int k = 0; k < 4; k++)
        if (grow_side(u, cell, w, h, k < 2 ? across : !across, k % 2 ? 1 : -1)) return true;
    return false;
}

/* The view's quads from the base, with each window's H or V from wide. */
static int fill(const struct mux *m, const bool *wide, struct pane **cell) {
    int w = mux_view_w(m), h = mux_view_h(m), zone = mux_view_zone(m), given = 0;
    bool was[MUX_VIEW_CELLS];
    for (int c = 0; c < w * h; c++) {
        cell[c] = mux_place_owner(wide, m->base, m->vx + c % w, m->vy + c / w);
        was[c] = cell[c] != NULL;
    }
    if (two_by_two(m)) return 0;
    /* step 2: who has not grown, found before anyone grows */
    struct pane *fresh[MUX_VIEW_CELLS];
    int nfresh = 0;
    for (int r = zone * 36; r < zone * 36 + 36; r++) {
        int s = mux_rank_slot(r);
        struct pane *p = m->base[s];
        bool home = false, other = false;
        for (int c = 0; p && c < w * h; c++)
            if (cell[c] == p) {
                if (mux_base_slot(m, p) == (m->vy + c / w) * MUX_MAP + m->vx + c % w) home = true;
                else other = true;
            }
        if (home && !other) fresh[nfresh++] = p;
    }
    for (int i = 0; i < nfresh; i++) {
        struct unit u = {m, fresh[i], -1};
        bool across = wide[mux_slot_window(mux_base_slot(m, fresh[i]))];
        for (int k = 0; k < 4; k++)
            while (grow_side(&u, cell, w, h, k < 2 ? across : !across, k % 2 ? 1 : -1)) {}
    }
    /* step 3: turns, window by window */
    for (bool more = true; more;) {
        more = false;
        for (int win = zone * 9; win < zone * 9 + 9; win++) {
            struct unit u = {m, NULL, win};
            if (grow_step(&u, cell, w, h, wide[win])) more = true;
        }
    }
    for (int c = 0; c < w * h; c++) given += !was[c] && cell[c];
    return given;
}

int mux_view_fill(const struct mux *m, struct pane **cell) {
    return fill(m, m->wide, cell);
}

/* Whether a click on window w's H or V (zone * 9 + window) changes the
 * screen or its windows: within the window, when a free quad has a pane
 * beside it and a pane above or below it; in a view other than 2 by 2,
 * also when the view would be filled otherwise. Why ask: the [|] or [-] shows only
 * where a click on it does something. */
bool mux_window_hv_matters(const struct mux *m, int w) {
    if (w < 0 || w >= MUX_WINDOWS) return false;
    for (int q = 0; q < 4; q++) {
        int s = mux_rank_slot(w * 4 + q), x = s % MUX_MAP, y = s / MUX_MAP;
        if (!m->base[s] && m->base[y * MUX_MAP + (x ^ 1)] && m->base[(y ^ 1) * MUX_MAP + x]) return true;
    }
    if (two_by_two(m) || w / 9 != mux_view_zone(m) || !mux_window_residents(m->base, w)) return false;
    bool flipped[MUX_WINDOWS];
    struct pane *a[MUX_VIEW_CELLS], *b[MUX_VIEW_CELLS];
    memcpy(flipped, m->wide, sizeof(flipped));
    flipped[w] = !flipped[w];
    fill(m, m->wide, a);
    fill(m, flipped, b);
    return memcmp(a, b, sizeof(a[0]) * (size_t)(mux_view_w(m) * mux_view_h(m))) != 0;
}
