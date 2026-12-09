/* console/mux_adjust.c - the sizes of the columns and rows of quads.
 *
 * Each zone's 6 columns and 6 rows of quads have a weight, and those in
 * view share the screen by it (mux_view.c). A drag on a line between two
 * panes moves weight between the column (or row) on each side of it; the
 * others keep theirs. Two presses on a line in quick succession give its
 * two columns (or rows) even weights again. The prefix then = shows every
 * column and row at even size for the moment, and back. A layout keeps the
 * zone's weights as shown (mux_layouts.c).
 *
 * Why weights of the map and not places on the screen: a smaller view shows
 * the columns in it in proportion to each other, as the larger view did,
 * and a view one quad on keeps the sizes it had. */
#include "mux.h"

#define ADJUST_DOUBLE_MS 400 /* two presses on a line this close even it out */
#define WEIGHT 1000          /* the usual weight, stored as 0 */
#define WEIGHT_MAX 30000

static int weight(short w) {
    return w > 0 ? w : WEIGHT;
}

/* The weights of the columns and rows in view, from the left and the top. */
void mux_adjust_weights(const struct mux *m, int *cw, int *rw) {
    int z = mux_view_zone(m), ox = m->vx % MUX_ZONE, oy = m->vy % MUX_ZONE;
    for (int k = 0; k < mux_view_w(m); k++) cw[k] = m->even ? WEIGHT : weight(m->colw[z][ox + k]);
    for (int k = 0; k < mux_view_h(m); k++) rw[k] = m->even ? WEIGHT : weight(m->roww[z][oy + k]);
}

/* Whether zone z has a column or row of other than the usual weight. */
bool mux_adjust_any(const struct mux *m, int z) {
    for (int k = 0; k < MUX_ZONE; k++)
        if (m->colw[z][k] || m->roww[z][k]) return true;
    return false;
}

/* Whether the screen shows weighted sizes now. */
bool mux_adjust_on(const struct mux *m) {
    return !m->even && mux_adjust_any(m, mux_view_zone(m));
}

/* The prefix then =: even sizes, or the zone's weights again. */
void mux_adjust_toggle(struct mux *m) {
    if (!mux_adjust_any(m, mux_view_zone(m))) {
        m->even = false;
        mux_notice(m, "the sizes are even: drag a line between two panes to change them");
        return;
    }
    m->even = !m->even;
    mux_relayout(m);
    mux_notice(m, m->even ? "even sizes; Ctrl-Space = again for the sizes set" : "the sizes set");
}

/* The column (or row) of quads a screen cell is in; on a line, the one
 * before it. starts: where each begins (gcs or grs). */
static int quad_of(const int *starts, int n, int at) {
    int k = n - 1;
    while (k > 0 && at < starts[k]) k--;
    return k;
}

/* The line (1 to n - 1) at a screen column or row, 0 for none. */
static int line_of(const int *starts, int n, int at) {
    for (int k = 1; k < n; k++)
        if (starts[k] - 1 == at) return k;
    return 0;
}

/* Which lines are under the pointer: a column line in the low byte, a row
 * line in the next, 0 for none. A line is there only where two panes meet. */
static int lines_at(const struct mux *m, int row, int col) {
    if (m->zoom || m->arows < 3 || m->tcols < 3) return 0;
    int w = mux_view_w(m), h = mux_view_h(m), k = line_of(m->gcs, w, col), j = line_of(m->grs, h, row);
    int qr = quad_of(m->grs, h, row), qc = quad_of(m->gcs, w, col);
    struct pane *const *c = m->cell;
    bool across = k && (c[qr * w + k - 1] != c[qr * w + k] || (j && c[j * w + k - 1] != c[j * w + k]));
    bool down = j && (c[(j - 1) * w + qc] != c[j * w + qc] || (k && c[(j - 1) * w + k] != c[j * w + k]));
    return (across ? k : 0) | (down ? j << 8 : 0);
}

static short stored(long w) {
    return (short)(w == WEIGHT ? 0 : w < 1 ? 1 : w > WEIGHT_MAX ? WEIGHT_MAX : w);
}

/* The two segments either side of line k (mux_view_segments) given the
 * weights a and b: each column of a segment that holds a pane scaled to
 * it, so no other line moves. */
static void set_pair(struct mux *m, bool cols, int k, const int *seg, const long *sw, long a, long b) {
    int n = cols ? mux_view_w(m) : mux_view_h(m), z = mux_view_zone(m), cw[MUX_ZONE], rw[MUX_ZONE];
    bool col[MUX_ZONE], row[MUX_ZONE];
    short *keep = cols ? &m->colw[z][m->vx % MUX_ZONE] : &m->roww[z][m->vy % MUX_ZONE];
    mux_adjust_weights(m, cw, rw);
    mux_view_live(m, col, row);
    const int *w = cols ? cw : rw;
    const bool *live = cols ? col : row;
    for (int i = 0; i < n; i++) {
        bool left = seg[i] == seg[k - 1], right = seg[i] == seg[k];
        if ((left || right) && live[i]) keep[i] = stored(w[i] * (left ? a : b) / sw[seg[i]]);
    }
}

/* Line k of the columns (or rows) to screen position at: the weight of
 * the two segments either side of it shared again, their sum the same, so
 * that the weights before the line put it there (mux_view.c) and no other
 * line moves. */
static void drag_line(struct mux *m, bool cols, int k, int at) {
    int n = cols ? mux_view_w(m) : mux_view_h(m), min = cols ? MUX_QUAD_MIN_COLS : MUX_QUAD_MIN_ROWS, cw[MUX_ZONE], rw[MUX_ZONE], seg[MUX_ZONE];
    long sw[MUX_ZONE];
    if (k < 1 || k >= n) return;
    mux_adjust_weights(m, cw, rw);
    int parts = mux_view_segments(m, cols, cols ? cw : rw, seg, sw), t = seg[k];
    int total = (cols ? m->tcols : m->arows) - (parts - 1), extra = total - parts * min;
    if (t < 1 || extra <= 0) return;
    const int *s = cols ? m->gcs : m->grs;
    int a0 = 0, b1 = n; /* the first column of the left segment, one past the right one */
    while (seg[a0] != t - 1) a0++;
    while (seg[b1 - 1] != t) b1--;
    int lo = s[a0] + min, hi = s[b1] - 2 - min; /* the line stays where both sides have their least */
    if (at > hi) at = hi;
    if (at < lo) at = lo;
    if (at == s[k] - 1) return;
    long sum = 0, before = 0, pair = sw[t - 1] + sw[t];
    for (int i = 0; i < parts; i++) sum += sw[i], before += i < t - 1 ? sw[i] : 0;
    long reach = at - (t - 1) - (long)t * min; /* the extra cells before the line */
    long a = (2 * reach * sum + extra) / (2 * extra) - before;
    if (a < 1) a = 1;
    if (a > pair - 1) a = pair - 1;
    set_pair(m, cols, k, seg, sw, a, pair - a);
}

/* Line k's two segments evened out. */
static void even_line(struct mux *m, bool cols, int k) {
    int cw[MUX_ZONE], rw[MUX_ZONE], seg[MUX_ZONE];
    long sw[MUX_ZONE];
    mux_adjust_weights(m, cw, rw);
    mux_view_segments(m, cols, cols ? cw : rw, seg, sw);
    long mean = (sw[seg[k - 1]] + sw[seg[k]]) / 2;
    set_pair(m, cols, k, seg, sw, mean, mean);
}

/* Window w's (zone * 9 + window) two columns, two rows, or both, at even
 * weights, their sum the same: no line outside the window moves. */
void mux_adjust_even_window(struct mux *m, int w, bool cols, bool rows) {
    if (w < 0 || w >= MUX_WINDOWS) return;
    int z = w / MUX_MAX_WINDOWS, x = w % MUX_MAX_WINDOWS % 3 * 2, y = w % MUX_MAX_WINDOWS / 3 * 2;
    short *c = &m->colw[z][x], *r = &m->roww[z][y];
    if (cols) c[0] = c[1] = stored((weight(c[0]) + weight(c[1])) / 2);
    if (rows) r[0] = r[1] = stored((weight(r[0]) + weight(r[1])) / 2);
}

/* A press on a line starts a drag, and a second press soon after evens it
 * out. True when the event was the drag's. A press is never taken: on a
 * name bar it still selects the pane. Dragging while the sizes show even
 * (the prefix then =) starts again from even sizes. */
bool mux_adjust_mouse(struct mux *m, int b, int row, int col, bool release) {
    bool motion = (b & 32) != 0, wheel = (b & 64) != 0;
    if (wheel) return false;
    if (release || (motion && (b & 3) != 0)) {
        bool was = m->adj_drag != 0;
        m->adj_drag = 0;
        return was && release;
    }
    if (!motion) {
        int hit = (b & 3) == 0 ? lines_at(m, row, col) : 0;
        struct pane *p = mux_pane_at(m, row, col);
        /* a name box is for typing a new name, not for dragging */
        if (hit && p && row == p->brow && col >= p->box_col && col < p->box_col + p->box_w) hit = 0;
        if (hit && m->even) {
            memset(m->colw[mux_view_zone(m)], 0, sizeof(m->colw[0]));
            memset(m->roww[mux_view_zone(m)], 0, sizeof(m->roww[0]));
            m->even = false;
        }
        if (hit && hit == m->adj_last && m->now - m->adj_press_ms < ADJUST_DOUBLE_MS) {
            if (hit & 0xff) even_line(m, true, hit & 0xff);
            if (hit >> 8) even_line(m, false, hit >> 8);
            hit = 0;
            mux_relayout(m);
        }
        m->adj_drag = m->adj_last = hit;
        m->adj_press_ms = m->now;
        return false;
    }
    if (!m->adj_drag) return false;
    if (m->adj_drag & 0xff) drag_line(m, true, m->adj_drag & 0xff, col);
    if (m->adj_drag >> 8) drag_line(m, false, m->adj_drag >> 8, row);
    m->adj_last = 0; /* a drag is not the first press of two */
    mux_relayout(m);
    return true;
}

/* The zone's weights for its layout file: "columns" and "rows" lines,
 * none while they are the usual or the screen shows even sizes. */
void mux_adjust_write(const struct mux *m, int z, FILE *file) {
    if (m->even || !mux_adjust_any(m, z)) return;
    const short *w[2] = {m->colw[z], m->roww[z]};
    for (int i = 0; i < 2; i++) {
        fprintf(file, "%s", i ? "rows" : "columns");
        for (int k = 0; k < MUX_ZONE; k++) fprintf(file, " %d", weight(w[i][k]));
        fprintf(file, "\n");
    }
}

/* A "columns" or "rows" line into w (columns, then rows); false when the
 * line is neither. */
bool mux_adjust_read(const char *line, short w[2][MUX_ZONE]) {
    int i = !strncmp(line, "columns ", 8) ? 0 : !strncmp(line, "rows ", 5) ? 1 : -1;
    if (i < 0) return false;
    const char *at = line + (i ? 5 : 8);
    for (int k = 0; k < MUX_ZONE; k++) {
        char *end;
        long v = strtol(at, &end, 10);
        if (end == at) break;
        w[i][k] = (short)(v < 1 || v > WEIGHT_MAX || v == WEIGHT ? 0 : v);
        at = end;
    }
    return true;
}
