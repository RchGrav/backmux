/* Divider motion changes the terminal size. View travel only changes
 * which part of the map the compositor shows. */
#include "mux.h"
#include "motion.h"

static int greater(int a, int b) { return a > b ? a : b; }
static int lesser(int a, int b) { return a < b ? a : b; }

static struct mux_part intersection(struct mux_part a, struct mux_part b) {
    return (struct mux_part){greater(a.r0, b.r0), greater(a.c0, b.c0),
                             lesser(a.r1, b.r1), lesser(a.c1, b.c1), a.pane};
}

static double duration(struct mux_part a, struct mux_part b, int height) {
    int dx = greater(abs(a.c0 - b.c0), abs(a.c1 - b.c1));
    int dy = greater(abs(a.r0 - b.r0), abs(a.r1 - b.r1));
    return motion_travel_ms(dx, dy, height, true);
}

/* A negative window toggles the grid. A rotation first contracts every
 * pane to the area it keeps, so no pane expands over another. */
void mux_change_edges(struct mux *m, int window) {
    if (mux_sliding(m)) mux_slide_stop(m);
    int n = m->nparts;
    struct mux_part old[MUX_VIEW_CELLS];
    memcpy(old, m->part, sizeof(old));
    if (window < 0) m->grid = !m->grid;
    else m->wide[window] = !m->wide[window];
    mux_relayout(m);
    mux_animate_layout(m, old, n, window >= 0);
}

/* Collapse newly exposed or departing parts toward the edge they touch. */
static struct mux_part folded(const struct mux *m, struct mux_part a) {
    int dx = a.c0 + a.c1 - m->tcols, dy = a.r0 + a.r1 - m->arows;
    if (abs(dx) * m->arows >= abs(dy) * m->tcols) {
        if (dx > 0) a.c0 = a.c1;
        else a.c1 = a.c0;
    } else if (dy > 0) a.r0 = a.r1;
    else a.r1 = a.r0;
    return a;
}

void mux_animate_layout(struct mux *m, const struct mux_part *old, int n, bool rotate) {
    if (mux_sliding(m)) mux_slide_stop(m);
    if (!g_slide || m->zoom || !n || m->trows < 6 || m->tcols < 20) return;
    bool used[MUX_VIEW_CELLS] = {false};
    double shrink = 0, grow = 0;
    int count = m->nparts;
    for (int i = 0; i < m->nparts; i++) {
        struct mux_part b = m->part[i];
        int j = 0;
        while (j < n && (used[j] || old[j].pane != b.pane)) j++;
        struct mux_part a = j < n ? old[j] : folded(m, b);
        if (j < n) used[j] = true;
        struct mux_part mid = rotate ? intersection(a, b) : a;
        if (rotate && (mid.r1 <= mid.r0 || mid.c1 <= mid.c0)) return;
        m->edges.from[i] = a;
        m->edges.to[i] = b;
        shrink = fmax(shrink, duration(a, mid, m->trows));
        grow = fmax(grow, duration(mid, b, m->trows));
    }
    for (int j = 0; j < n && count < MUX_VIEW_CELLS; j++) {
        if (used[j] || !old[j].pane) continue;
        m->edges.from[count] = old[j];
        m->edges.to[count] = folded(m, old[j]);
        grow = fmax(grow, duration(old[j], m->edges.to[count], m->trows));
        count++;
    }
    if (shrink + grow <= 0) return;
    m->edges.shown_count = n;
    memcpy(m->edges.shown, old, (size_t)n * sizeof(*old));
    m->edges.landing = false;
    m->edges.count = count;
    m->edges.target = m->nparts;
    m->edges.rows = m->arows;
    m->edges.cols = m->tcols;
    m->edges.start = m->now;
    m->edges.shrink = shrink;
    m->edges.grow = grow;
}

/* The camera has stopped. Start with the actual terminal sizes, including
 * any cells clipped by the viewport on the way in. */
void mux_arrive(struct mux *m) {
    struct mux_part old[MUX_VIEW_CELLS];
    for (int i = 0; i < m->nparts; i++) {
        struct mux_part part = m->part[i];
        if (part.pane) {
            int rows, cols;
            backmux_screen_size(part.pane->scr, &rows, &cols);
            part.r1 = part.pane->row + rows;
            part.c1 = part.pane->col + cols;
        }
        old[i] = part;
    }
    mux_animate_layout(m, old, m->nparts, true);
    m->edges.landing = m->edges.count > 0;
}

static int step(int a, int b, double e) {
    return (int)(a + (b - a) * e + 0.5);
}

bool mux_edge_frame(struct mux *m, struct comp_want *want) {
    double elapsed = (double)(m->now - m->edges.start);
    double shrink = m->edges.shrink, grow = m->edges.grow;
    if (elapsed >= shrink + grow || m->arows != m->edges.rows || m->tcols != m->edges.cols ||
        m->nparts != m->edges.target || m->zoom) goto done;
    for (int i = 0; i < m->nparts; i++) {
        struct mux_part a = m->part[i], b = m->edges.to[i];
        if (a.pane != b.pane || a.r0 != b.r0 || a.r1 != b.r1 || a.c0 != b.c0 || a.c1 != b.c1) goto done;
    }
    for (int i = m->nparts; i < m->edges.count; i++)
        if (mux_base_slot(m, m->edges.from[i].pane) < 0) goto done;
    bool closing = elapsed < shrink;
    double e = motion_ease(closing ? elapsed / shrink : (elapsed - shrink) / grow);
    int visible = 0;
    for (int i = 0; i < m->edges.count; i++) {
        struct mux_part a = m->edges.from[i], b = m->edges.to[i];
        if (closing) b = intersection(a, b);
        else if (shrink > 0) a = intersection(a, b);
        struct mux_part part = (struct mux_part){step(a.r0, b.r0, e), step(a.c0, b.c0, e),
                                       step(a.r1, b.r1, e), step(a.c1, b.c1, e), a.pane};
        if (part.pane) part.pane->visible = false;
        if (!m->edges.landing &&
            (part.c1 - part.c0 < MUX_QUAD_MIN_COLS || part.r1 - part.r0 < MUX_QUAD_MIN_ROWS)) continue;
        m->part[visible++] = part;
    }
    m->edges.shown_count = visible;
    memcpy(m->edges.shown, m->part, (size_t)visible * sizeof(*m->part));
    m->nparts = visible;
    mux_place_parts(m);
    /* Departing panes are clipped. Only the destination receives resizes. */
    for (int i = m->edges.target; i < m->edges.count; i++) m->edges.from[i].pane->visible = false;
    mux_panes_fit(m);
    /* A shrinking terminal can still extend into a neighbor's area. */
    if (m->edges.landing && closing) {
        for (int i = 0; i < m->nparts; i++)
            m->part[i] = intersection(m->part[i], m->edges.to[i]);
        mux_place_parts(m);
    }
    mux_compose_panes(m, want);
    mux_finish_frame(m, want);
    /* Keep the destination layout for commands and hit testing. */
    m->nparts = m->edges.target;
    memcpy(m->part, m->edges.to, (size_t)m->nparts * sizeof(m->part[0]));
    mux_place_parts(m);
    m->dirty = true;
    return true;
done:
    m->edges.count = 0;
    return false;
}
