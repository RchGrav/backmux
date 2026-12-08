/* console/mux_view_fill.c - a view larger than 2 by 2 filled by its panes
 * (docs/map-spec.md, section 5, rule 6).
 *
 * A column or row of quads in view that no pane holds drops out: it gets
 * no width and no line (mux_view_live, mux_view_grid). The panes then grow
 * into the free quads left, each staying a rectangle: with V ([|]) up and
 * down first, so panes stand side by side; with H ([-]) left and right
 * first, so they lie one above another. The view has its own H or V,
 * view_wide, one for each zone, which a layout keeps. A quad of a column
 * or row that dropped out goes to the pane beside it, so no line is drawn
 * there.
 *
 * The screen is then shared by segments (mux_view_segments): the columns
 * (or rows) between two lines that a pane ends on. A segment's share is
 * by the quads its panes had before they grew, so two panes beside one
 * another that grew across three columns get half each.
 *
 * Why: empty windows in view took the screen from the panes, and a person
 * who zooms out to see more panes wants them at full size; the window's
 * [|] or [-] already says which way a window's panes fill it, and the view
 * is filled the same way (the person's design, 2026-12-08). */
#include "mux.h"

void mux_view_live(const struct mux *m, bool *col, bool *row) {
    int n = mux_view_n(m);
    bool any = false;
    for (int k = 0; k < n; k++) col[k] = row[k] = n <= 2 || m->arr == ARR_PACK;
    if (n <= 2 || m->arr == ARR_PACK) return;
    for (int c = 0; c < n * n; c++)
        if (mux_view_place(m, m->vx + c % n, m->vy + c / n)) col[c % n] = row[c / n] = any = true;
    for (int k = 0; k < n && !any; k++) col[k] = row[k] = true;
}

/* The next live index from k in step dir (-1 or 1), -1 for none. */
static int next_live(const bool *live, int n, int k, int dir) {
    for (k += dir; k >= 0 && k < n; k += dir)
        if (live[k]) return k;
    return -1;
}

/* Each pane grown by one live column (across) or row into free quads
 * beside its rectangle, where the whole side is free. True when one grew. */
static bool grow_once(struct pane **cell, int n, const bool *col, const bool *row, bool across) {
    bool grew = false;
    for (int c = 0; c < n * n; c++) {
        struct pane *p = cell[c];
        bool first = p != NULL;
        for (int d = 0; d < c && first; d++) first = cell[d] != p;
        if (!first) continue;
        int c0 = n, c1 = -1, r0 = n, r1 = -1;
        for (int e = 0; e < n * n; e++)
            if (cell[e] == p) {
                if (e % n < c0) c0 = e % n;
                if (e % n > c1) c1 = e % n;
                if (e / n < r0) r0 = e / n;
                if (e / n > r1) r1 = e / n;
            }
        for (int dir = -1; dir <= 1; dir += 2) {
            int at = across ? next_live(col, n, dir < 0 ? c0 : c1, dir) : next_live(row, n, dir < 0 ? r0 : r1, dir);
            if (at < 0) continue;
            int lo = across ? r0 : c0, hi = across ? r1 : c1;
            const bool *side = across ? row : col;
            bool free = true;
            for (int i = lo; i <= hi && free; i++)
                if (side[i]) free = cell[across ? i * n + at : at * n + i] == NULL;
            if (!free) continue;
            for (int i = lo; i <= hi; i++)
                if (side[i]) cell[across ? i * n + at : at * n + i] = p;
            if (across) c0 = at < c0 ? at : c0, c1 = at > c1 ? at : c1;
            else r0 = at < r0 ? at : r0, r1 = at > r1 ? at : r1;
            grew = true;
        }
    }
    return grew;
}

/* The free live quads given to panes, the way H (across first) or V says. */
static void grow(struct pane **cell, int n, const bool *col, const bool *row, bool across) {
    for (bool more = true; more;) {
        more = false;
        while (grow_once(cell, n, col, row, across)) more = true;
        while (grow_once(cell, n, col, row, !across)) more = true;
    }
}

static bool view_wide(const struct mux *m) {
    return m->view_wide[mux_view_zone(m)];
}

int mux_view_fill(const struct mux *m, struct pane **cell) {
    int n = mux_view_n(m), given = 0;
    bool col[MUX_ZONE], row[MUX_ZONE], was[MUX_VIEW_CELLS];
    if (n <= 2 || m->arr == ARR_PACK) return 0;
    mux_view_live(m, col, row);
    for (int c = 0; c < n * n; c++) was[c] = cell[c] != NULL;
    grow(cell, n, col, row, view_wide(m));
    /* a column, then a row, that dropped out: the pane beside it */
    for (int y = 0; y < n; y++)
        for (int x = 0; x < n; x++)
            if (!col[x]) {
                int from = next_live(col, n, x, -1);
                if (from < 0) from = next_live(col, n, x, 1);
                cell[y * n + x] = from < 0 ? NULL : cell[y * n + from];
            }
    for (int y = 0; y < n; y++)
        if (!row[y]) {
            int from = next_live(row, n, y, -1);
            if (from < 0) from = next_live(row, n, y, 1);
            for (int x = 0; x < n; x++) cell[y * n + x] = from < 0 ? NULL : cell[from * n + x];
        }
    for (int c = 0; c < n * n; c++) given += !was[c] && cell[c];
    return given;
}

bool mux_view_hv_matters(const struct mux *m) {
    int n = mux_view_n(m);
    if (n <= 2 || m->arr == ARR_PACK) return false;
    struct pane *a[MUX_VIEW_CELLS], *b[MUX_VIEW_CELLS];
    bool col[MUX_ZONE], row[MUX_ZONE];
    mux_view_live(m, col, row);
    for (int c = 0; c < n * n; c++) a[c] = b[c] = mux_view_place(m, m->vx + c % n, m->vy + c / n);
    grow(a, n, col, row, true);
    grow(b, n, col, row, false);
    return memcmp(a, b, sizeof(a[0]) * (size_t)(n * n)) != 0;
}

int mux_view_segments(const struct mux *m, bool cols, const int *w, int *seg, long *sw) {
    int n = mux_view_n(m), count = 0;
    if (n <= 2 || m->arr == ARR_PACK) {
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

bool mux_view_hv_view(const struct mux *m) {
    return mux_view_n(m) > 2 && m->arr != ARR_PACK;
}
