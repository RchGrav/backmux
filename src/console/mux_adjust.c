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
    int n = mux_view_n(m), z = mux_view_zone(m), ox = m->vx % MUX_ZONE, oy = m->vy % MUX_ZONE;
    for (int k = 0; k < n; k++) {
        cw[k] = m->even ? WEIGHT : weight(m->colw[z][ox + k]);
        rw[k] = m->even ? WEIGHT : weight(m->roww[z][oy + k]);
    }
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

/* The line (1 to vn - 1) at a screen column or row, 0 for none. */
static int line_of(const int *starts, int n, int at) {
    for (int k = 1; k < n; k++)
        if (starts[k] - 1 == at) return k;
    return 0;
}

/* Which lines are under the pointer: a column line in the low byte, a row
 * line in the next, 0 for none. A line is there only where two panes meet. */
static int lines_at(const struct mux *m, int row, int col) {
    if (m->zoom || m->arows < 3 || m->tcols < 3) return 0;
    int n = mux_view_n(m), k = line_of(m->gcs, n, col), j = line_of(m->grs, n, row);
    int qr = quad_of(m->grs, n, row), qc = quad_of(m->gcs, n, col);
    struct pane *const *c = m->cell;
    bool across = k && (c[qr * n + k - 1] != c[qr * n + k] || (j && c[j * n + k - 1] != c[j * n + k]));
    bool down = j && (c[(j - 1) * n + qc] != c[j * n + qc] || (k && c[(j - 1) * n + k] != c[j * n + k]));
    return (across ? k : 0) | (down ? j << 8 : 0);
}

static short stored(long w) {
    return (short)(w == WEIGHT ? 0 : w < 1 ? 1 : w > WEIGHT_MAX ? WEIGHT_MAX : w);
}

/* Line k of the columns (or rows) to screen position at: the weight of
 * the two either side of it shared again, their sum the same, so that the
 * weights before the line put it there (mux_view.c, share) and no other
 * line moves. */
static void drag_line(struct mux *m, bool cols, int k, int at) {
    int n = mux_view_n(m), z = mux_view_zone(m), min = cols ? MUX_QUAD_MIN_COLS : MUX_QUAD_MIN_ROWS;
    int total = (cols ? m->tcols : m->arows) - (n - 1), extra = total - n * min, cw[MUX_ZONE], rw[MUX_ZONE];
    if (k < 1 || k >= n || extra <= 0) return;
    const int *s = cols ? m->gcs : m->grs, *w = cols ? cw : rw;
    short *keep = cols ? &m->colw[z][m->vx % MUX_ZONE] : &m->roww[z][m->vy % MUX_ZONE];
    int lo = s[k - 1] + min, hi = s[k + 1] - 2 - min; /* the line stays where both sides have their least */
    if (at > hi) at = hi;
    if (at < lo) at = lo;
    if (at == s[k] - 1) return;
    mux_adjust_weights(m, cw, rw);
    long sum = 0, before = 0, pair = w[k - 1] + w[k];
    for (int i = 0; i < n; i++) sum += w[i], before += i < k - 1 ? w[i] : 0;
    long reach = at - (k - 1) - (long)k * min; /* the extra cells before the line */
    long a = (2 * reach * sum + extra) / (2 * extra) - before;
    if (a < 1) a = 1;
    if (a > pair - 1) a = pair - 1;
    keep[k - 1] = stored(a);
    keep[k] = stored(pair - a);
}

/* Line k's two columns (or rows) evened out. */
static void even_line(struct mux *m, bool cols, int k) {
    int z = mux_view_zone(m);
    short *w = cols ? &m->colw[z][m->vx % MUX_ZONE] : &m->roww[z][m->vy % MUX_ZONE];
    int mean = (weight(w[k - 1]) + weight(w[k])) / 2;
    w[k - 1] = w[k] = stored(mean);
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
