/* console/mux_band.c - where each pane in view goes on the screen
 * (docs/view-redesign.md, section 8).
 *
 * The quads in view are cut along every line that no pane crosses: into
 * bands of rows first, then each band into columns, and so on down, so
 * each band has its own dividers. The parts of a cut share its space by
 * the ratios of the columns (or rows) they own (mux_split.c): a column
 * counts where a pane held a quad of it before any pane grew
 * (mux_view_place), and a column with no such quad in the band drops out,
 * its ratio kept for when a pane returns. So a window that grew keeps the
 * split it had. Each part has room for its panes: MUX_QUAD_MIN_COLS by
 * MUX_QUAD_MIN_ROWS each, and a line between two.
 *
 * Equal splits use the grid for pane boundaries and divide the expanded
 * area within each pane. A region that no line crosses whole but
 * that holds more than one pane (panes that wind around each other) is
 * laid out as a grid of its quads. */
#include "mux.h"

struct region { int x0, y0, x1, y1; }; /* quads in view; x1 and y1 one past */

struct band {
    struct mux *m;
    int w, h;
    int ratio[2][MUX_ZONE];          /* columns, rows */
    bool owned[MUX_VIEW_CELLS];      /* a pane held the quad before any grew */
    int grid[2][MUX_ZONE + 1];       /* the pure grid's quad starts, columns and rows */
};

static struct pane *at(const struct band *b, int x, int y) {
    return b->m->cell[y * b->w + x];
}

/* The cuts of r across (between columns) or down (between rows), as quad
 * boundaries into k; how many. */
static int cuts(const struct band *b, struct region r, bool across, int *k) {
    int n = 0, lo = across ? r.x0 : r.y0, hi = across ? r.x1 : r.y1;
    for (int c = lo + 1; c < hi; c++) {
        bool whole = true;
        for (int i = across ? r.y0 : r.x0; i < (across ? r.y1 : r.x1) && whole; i++) {
            struct pane *p = across ? at(b, c - 1, i) : at(b, i, c - 1), *q = across ? at(b, c, i) : at(b, i, c);
            whole = p != q || !p;
        }
        if (whole) k[n++] = c;
    }
    return n;
}

/* How r is cut: in bands of rows where it can be, else in columns; 0 cuts
 * for a region laid out whole. */
static int split_of(const struct band *b, struct region r, bool *across, int *k) {
    int n = cuts(b, r, false, k);
    *across = n == 0;
    if (!n) n = cuts(b, r, true, k);
    /* Allocate each window its share before deducting its internal
     * divider. The recursive pass splits only the space it received. */
    int origin = *across ? b->m->vx : b->m->vy;
    int windows = 0;
    for (int i = 0; i < n; i++)
        if ((origin + k[i]) % 2 == 0) k[windows++] = k[i];
    return windows ? windows : n;
}

static struct region part_of(struct region r, bool across, const int *k, int n, int i) {
    int lo = i ? k[i - 1] : across ? r.x0 : r.y0, hi = i < n ? k[i] : across ? r.x1 : r.y1;
    if (across) r.x0 = lo, r.x1 = hi;
    else r.y0 = lo, r.y1 = hi;
    return r;
}

/* Whether r holds one pane, or none, over all its quads. */
static bool single(const struct band *b, struct region r) {
    for (int y = r.y0; y < r.y1; y++)
        for (int x = r.x0; x < r.x1; x++)
            if (at(b, x, y) != at(b, r.x0, r.y0)) return false;
    return true;
}

/* The fewest cells r needs across (or down). */
static int least(const struct band *b, struct region r, bool across) {
    int k[MUX_ZONE], n, min = across ? MUX_QUAD_MIN_COLS : MUX_QUAD_MIN_ROWS;
    bool cut_across;
    if (single(b, r)) return min;
    n = split_of(b, r, &cut_across, k);
    if (!n) {
        int quads = across ? r.x1 - r.x0 : r.y1 - r.y0;
        return quads * min + quads - 1;
    }
    int sum = 0, most = 0;
    for (int i = 0; i <= n; i++) {
        int l = least(b, part_of(r, cut_across, k, n, i), across);
        sum += l + (i ? 1 : 0), most = l > most ? l : most;
    }
    return cut_across == across ? sum : most;
}

/* Whether column (or row) c holds, within r, a quad a pane held before
 * any grew. */
static bool live(const struct band *b, struct region r, int c, bool across) {
    for (int i = across ? r.y0 : r.x0; i < (across ? r.y1 : r.x1); i++)
        if (across ? b->owned[i * b->w + c] && at(b, c, i) : b->owned[c * b->w + i] && at(b, i, c)) return true;
    return false;
}

/* Part p's weight in its cut of r: the ratios of the columns (or rows) it
 * owns in r; all its own where it owns none (an empty part). The grid:
 * its quads. */
static long weight(const struct band *b, struct region r, struct region p, bool across) {
    long own = 0, all = 0;
    int lo = across ? p.x0 : p.y0, hi = across ? p.x1 : p.y1;
    if (b->m->grid) return (long)(hi - lo) * 1000;
    for (int c = lo; c < hi; c++) {
        all += b->ratio[!across][c];
        own += live(b, r, c, across) ? b->ratio[!across][c] : 0;
    }
    return own ? own : all;
}

/* Give each part its whole cells first. Award the remaining cells by
 * fractional share, breaking ties by larger weight and then later pane. */
static void apportion(const long *weight, int count, long sum, int cells, int *sizes) {
    long rem[MUX_ZONE + 1];
    int left = cells;
    for (int i = 0; i < count; i++) {
        sizes[i] = (int)(cells * weight[i] / sum);
        rem[i] = cells * weight[i] % sum;
        left -= sizes[i];
    }
    while (left-- > 0) {
        int best = 0;
        for (int i = 1; i < count; i++)
            if (rem[i] > rem[best] || (rem[i] == rem[best] && weight[i] >= weight[best])) best = i;
        sizes[best]++;
        rem[best] = -1;
    }
}

/* When the internal divider leaves an odd cell for two equal panes,
 * give it to the last window if all three would otherwise tie except
 * for that cell. Keep the saved proportions independent of rounding. */
static void last_window_extra(const struct band *b, struct region r, bool across,
                              const int *k, int n, int *sizes) {
    if (!n || !single(b, part_of(r, across, k, n, n))) return;
    for (int i = n - 1; i >= 0; i--) {
        if (sizes[i] != 2 * (sizes[n] + 1)) continue;
        struct region p = part_of(r, across, k, n, i);
        int inner[MUX_ZONE];
        bool axis;
        if (split_of(b, p, &axis, inner) != 1 || axis != across) continue;
        struct region a = part_of(p, across, inner, 1, 0);
        struct region c = part_of(p, across, inner, 1, 1);
        if (weight(b, p, a, across) != weight(b, p, c, across)) continue;
        sizes[i]--;
        sizes[n]++;
        return;
    }
}

/* A pane can span extra columns or rows after expansion. Its internal
 * divider bisects that whole span, independent of which edge grew. */
static int equal_divider(const struct band *b, struct region r, bool across, int cut, int s0, int s1) {
    int origin = across ? b->m->vx : b->m->vy;
    int span = across ? r.x1 - r.x0 : r.y1 - r.y0;
    if (span > 2 && (origin + cut) % 2) return s0 + (s1 - s0 - 1) / 2;
    return b->grid[!across][cut] - 1;
}

/* Each part occupies [from, to), with one cell between parts. */
static void share(const struct band *b, struct region r, bool across, const int *k, int n, int s0, int s1, int *from,
                  int *to) {
    long w[MUX_ZONE + 1] = {0}, sum = 0;
    int sizes[MUX_ZONE + 1];
    int mn[MUX_ZONE + 1], need = 0, avail = s1 - s0 - n;
    for (int i = 0; i <= n; i++) {
        struct region p = part_of(r, across, k, n, i);
        w[i] = weight(b, r, p, across), sum += w[i];
        mn[i] = least(b, p, across), need += mn[i];
    }
    apportion(w, n + 1, sum, avail, sizes);
    if (!b->m->grid && avail >= need) {
        last_window_extra(b, r, across, k, n, sizes);
        for (int i = 0; i <= n; i++) {
            if (sizes[i] >= mn[i]) continue;
            apportion(w, n + 1, sum, avail - need, sizes);
            for (int j = 0; j <= n; j++) sizes[j] += mn[j];
            break;
        }
    }
    for (int i = 0; i <= n; i++) {
        from[i] = i ? to[i - 1] + 1 : s0;
        to[i] = i == n ? s1 : b->m->grid ? equal_divider(b, r, across, k[i], s0, s1) : from[i] + sizes[i];
    }
}

static void add_part(struct mux *m, int r0, int c0, int r1, int c1, struct pane *p) {
    if (m->nparts < MUX_VIEW_CELLS) m->part[m->nparts++] = (struct mux_part){r0, c0, r1, c1, p};
}

/* A region laid out whole: one pane or an empty part; else a grid of its
 * quads, each pane over the quads it has. */
static void whole(struct band *b, struct region r, int r0, int c0, int r1, int c1) {
    if (single(b, r)) {
        add_part(b->m, r0, c0, r1, c1, at(b, r.x0, r.y0));
        return;
    }
    int nx = r.x1 - r.x0, ny = r.y1 - r.y0, xs[MUX_ZONE + 1], ys[MUX_ZONE + 1];
    for (int i = 0; i <= nx; i++) xs[i] = c0 + (c1 - c0 + 1) * i / nx; /* one past each, its line */
    for (int i = 0; i <= ny; i++) ys[i] = r0 + (r1 - r0 + 1) * i / ny;
    bool done[MUX_VIEW_CELLS] = {false};
    for (int y = r.y0; y < r.y1; y++)
        for (int x = r.x0; x < r.x1; x++) {
            struct pane *p = at(b, x, y);
            if (done[y * b->w + x]) continue;
            int x1 = x, y1 = y;
            while (p && x1 + 1 < r.x1 && at(b, x1 + 1, y) == p) x1++;
            while (p && y1 + 1 < r.y1 && at(b, x, y1 + 1) == p) y1++;
            for (int j = y; j <= y1; j++)
                for (int i = x; i <= x1; i++) done[j * b->w + i] = true;
            add_part(b->m, ys[y - r.y0], xs[x - r.x0], ys[y1 + 1 - r.y0] - 1, xs[x1 + 1 - r.x0] - 1, p);
        }
}

static void lay(struct band *b, struct region r, int r0, int c0, int r1, int c1) {
    int k[MUX_ZONE], from[MUX_ZONE + 1], to[MUX_ZONE + 1];
    bool across;
    int n = single(b, r) ? 0 : split_of(b, r, &across, k);
    if (!n) {
        whole(b, r, r0, c0, r1, c1);
        return;
    }
    share(b, r, across, k, n, across ? c0 : r0, across ? c1 : r1, from, to);
    struct mux *m = b->m;
    for (int i = 0; i <= n; i++) {
        if (i < n && m->ndiv < MUX_VIEW_CELLS)
            m->div[m->ndiv++] = (struct mux_divider){across, to[i], across ? r0 : c0, across ? r1 : c1,
                                                     r.x0, r.y0, r.x1, r.y1, k[i], across ? c0 : r0, across ? c1 : r1};
        if (across) lay(b, part_of(r, true, k, n, i), r0, from[i], r1, to[i]);
        else lay(b, part_of(r, false, k, n, i), from[i], c0, to[i], c1);
    }
}

/* The grid's quad starts on a screen of TOTAL cells: N quads at even size,
 * a line before each but the first; starts[N] one past the edge. */
static void grid_starts(int total, int n, int *starts) {
    /* Round cumulative boundaries so extra cells do not collect in
     * the last pane when each pane spans two subquads. */
    for (int k = 0; k < n; k++) starts[k] = (total + 1) * k / n;
    starts[n] = total + 1;
}

static void band_init(struct band *b, struct mux *m, int rows, int cols) {
    b->m = m, b->w = mux_view_w(m), b->h = mux_view_h(m);
    mux_split_ratios(m, b->ratio[0], b->ratio[1]);
    for (int c = 0; c < b->w * b->h; c++) b->owned[c] = mux_place_owner(mux_display_wide(m), mux_display_map(m), m->vx + c % b->w, m->vy + c / b->w) != NULL;
    grid_starts(cols, b->w, b->grid[0]);
    /* Every name bar below the first occupies a divider. Reserve the
     * top bar before sharing content rows, including during a drag. */
    int top = rows > 1 && mux_info_on(m);
    grid_starts(rows - top, b->h, b->grid[1]);
    for (int i = 0; i <= b->h; i++) b->grid[1][i] += top;
}

/* The screen of ROWS by COLS laid out from the quads in view (m->cell):
 * its parts and dividers (m->part, m->div). */
void mux_band_lay_out(struct mux *m, int rows, int cols) {
    struct band b;
    band_init(&b, m, rows, cols);
    m->nparts = m->ndiv = 0;
    int top = b.grid[1][0];
    lay(&b, (struct region){0, 0, b.w, b.h}, top, 0, rows, cols);
    /* Include the top bar in the pane rectangles used by the compositor. */
    if (top) {
        for (int i = 0; i < m->nparts; i++)
            if (m->part[i].r0 == top) m->part[i].r0 = 0;
        for (int i = 0; i < m->ndiv; i++)
            if (m->div[i].across && m->div[i].from == top) m->div[i].from = 0;
    }
}

/* Divider d moved to screen column (or row) to: the ratios of the columns
 * (or rows) its two sides own change, their sum the same, so that it
 * lands there and preserves internal proportions; or evened out when
 * to is -1. Kept for the view in sight. */
void mux_band_drag(struct mux *m, int d, int to) {
    if (d < 0 || d >= m->ndiv || m->grid) return;
    const struct mux_divider dv = m->div[d];
    struct band b;
    band_init(&b, m, m->arows, m->tcols);
    /* Scale from the initial ratios throughout a drag. Repeatedly
     * scaling rounded values shifts the dividers inside each window. */
    if (m->adj_drag) {
        int axis = !dv.across;
        for (int c = 0; c < (dv.across ? b.w : b.h); c++) {
            if (!m->adj_ratio[axis][c]) return;
            b.ratio[axis][c] = m->adj_ratio[axis][c];
        }
    }
    struct region r = {dv.x0, dv.y0, dv.x1, dv.y1};
    int k[MUX_ZONE], n = 0, from[MUX_ZONE + 1], ends[MUX_ZONE + 1], i = 0;
    bool across;
    n = split_of(&b, r, &across, k);
    while (i < n && k[i] != dv.cut) i++;
    if (i == n || across != dv.across) return;
    share(&b, r, across, k, n, dv.s0, dv.s1, from, ends);
    long side[2] = {0}, sum = 0, before = 0;
    int minimum[2] = {0};
    for (int j = 0; j <= n; j++) {
        struct region p = part_of(r, across, k, n, j);
        long w = weight(&b, r, p, across);
        sum += w;
        if (j < i) before += w;
        else if (j <= i + 1) {
            side[j > i] += w;
            minimum[j > i] += least(&b, p, across);
        }
    }
    long pair = side[0] + side[1], a = pair / 2;
    if (to >= 0) {
        int lo = from[i] + minimum[0];
        int hi = ends[i + 1] - minimum[1] - 1;
        to = to > hi ? hi : to < lo ? lo : to;
        long avail = dv.s1 - dv.s0 - n;
        if (avail <= 0) return;
        a = ((long)(to - dv.s0 - i) * sum * 2 + avail) / (2 * avail) - before;
    }
    a = a < 1 ? 1 : a > pair - 1 ? pair - 1 : a;
    long v[MUX_ZONE];
    int axis = !across;
    for (int c = 0; c < (across ? b.w : b.h); c++) v[c] = (long)b.ratio[axis][c] * 1000;
    for (int j = i; j <= i + 1; j++) {
        struct region p = part_of(r, across, k, n, j);
        int lo = across ? p.x0 : p.y0, hi = across ? p.x1 : p.y1;
        bool owns = false;
        for (int c = lo; c < hi; c++) owns = owns || live(&b, r, c, across);
        for (int c = lo; c < hi; c++)
            if (!owns || live(&b, r, c, across)) v[c] = v[c] * (j > i ? pair - a : a) / side[j > i];
    }
    mux_split_set(m, across, v);
}

/* The divider through screen cell (row, col) across (a column line) or
 * down; -1 for none. At a four-way cross, two colinear band dividers meet
 * across a one-cell perpendicular divider gap and still count as hit. */
int mux_band_divider_at(const struct mux *m, bool across, int row, int col) {
    int line = across ? col : row, pos = across ? row : col;
    for (int d = 0; d < m->ndiv; d++) {
        const struct mux_divider *v = &m->div[d];
        if (v->across == across && v->at == line && pos >= v->from && pos < v->to)
            return d;
    }
    for (int d = 0; d < m->ndiv; d++) {
        const struct mux_divider *v = &m->div[d];
        if (v->across != across || v->at != line || v->to != pos) continue;
        for (int u = 0; u < m->ndiv; u++) {
            const struct mux_divider *w = &m->div[u];
            if (w->across == across && w->at == line && w->from == pos + 1) return d;
        }
    }
    return -1;
}
