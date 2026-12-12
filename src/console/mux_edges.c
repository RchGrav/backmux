/* Layout transitions resize programs at their moving edges. */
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

enum phase { EQUALIZE, CONTRACT, CROSS, EXPAND, RESTORE };

/* Keep the edge nearest the other rectangle when reducing a pane to
 * the smaller size. A pane crossing the screen keeps that size. */
static struct mux_part smaller(struct mux_part a, struct mux_part b) {
    int w = lesser(a.c1 - a.c0, b.c1 - b.c0);
    int h = lesser(a.r1 - a.r0, b.r1 - b.r0);
    if (a.c1 <= b.c1) a.c0 = a.c1 - w;
    else a.c1 = a.c0 + w;
    if (a.r1 <= b.r1) a.r0 = a.r1 - h;
    else a.r1 = a.r0 + h;
    return a;
}

static void plan(struct mux_transition *t, int i, struct mux_part a, struct mux_part b,
                 const struct mux *m, enum mux_layout_motion kind) {
    int rows = m->trows;
    struct mux_part first = a, second = a;
    if (kind == LAYOUT_ROTATE || kind == LAYOUT_ARRIVE) {
        /* A pane can keep exactly the part common to both layouts.
         * This also handles a single free quad changing owners. */
        first = second = intersection(a, b);
        if (first.r0 >= first.r1 || first.c0 >= first.c1) kind = LAYOUT_MOVE;
    }
    if (kind == LAYOUT_MOVE) {
        /* The name bar occupies the first row at the screen edge and
         * the divider elsewhere. Translate the program's content rows. */
        if (mux_info_on(m)) {
            if (!a.r0 && a.r1 > 1) a.r0++;
            if (!b.r0 && b.r1 > 1) b.r0++;
        }
        first = smaller(a, b);
        second = smaller(b, a);
    }
    t->before[i] = a;
    t->after[i] = b;
    t->small[i] = first;
    t->moved[i] = second;
    t->ms[CONTRACT] = fmax(t->ms[CONTRACT], duration(a, first, rows));
    t->ms[CROSS] = fmax(t->ms[CROSS], duration(first, second, rows));
    t->ms[EXPAND] = fmax(t->ms[EXPAND], duration(second, b, rows));
}

static bool moving(const struct mux_transition *t) {
    return t->ms[CONTRACT] + t->ms[CROSS] + t->ms[EXPAND] > 0;
}

/* Give every pane its last frame in this phase before advancing. */
static double progress(struct mux_transition *t, int64_t now) {
    while (t->phase < RESTORE && t->ms[t->phase] == 0) t->phase++;
    double ms = t->ms[t->phase];
    if (ms <= 0 || now - t->start >= ms) return 1;
    return motion_ease((double)(now - t->start) / ms);
}

static struct mux_part matching(const struct mux_part *parts, int n, struct mux_part part) {
    for (int i = 0; i < n; i++)
        if (part.pane && parts[i].pane == part.pane) return parts[i];
    return part;
}

/* A negative window toggles the grid. A rotation first contracts every
 * pane to the area it keeps, so no pane expands over another. */
void mux_change_edges(struct mux *m, int window) {
    if (mux_sliding(m)) mux_slide_stop(m);
    int n = m->nparts;
    struct mux_part old[MUX_VIEW_CELLS];
    memcpy(old, m->part, sizeof(old));
    if (window < 0) {
        m->grid = !m->grid;
        mux_relayout(m);
        mux_animate_layout(m, old, n, LAYOUT_RESIZE);
        return;
    }
    /* Measure equal splits on both sides of the rotation without writing
     * temporary divider ratios to the layout or the sharing bus. */
    bool custom = g_slide && !m->grid && !m->zoom;
    struct mux_part before[MUX_VIEW_CELLS], after[MUX_VIEW_CELLS];
    int nb = 0, na = 0;
    if (custom) {
        m->grid = true;
        mux_band_lay_out(m, m->arows, m->tcols);
        nb = m->nparts;
        memcpy(before, m->part, sizeof(before));
    }
    m->wide[window] = !m->wide[window];
    mux_relayout(m);
    if (custom) {
        na = m->nparts;
        memcpy(after, m->part, sizeof(after));
        m->grid = false;
        mux_relayout(m);
    }
    mux_animate_layout(m, old, n, LAYOUT_ROTATE);
    if (!custom || !m->edges.count) return;
    struct mux_transition *t = &m->edges.motion;
    *t = (struct mux_transition){.start = m->now};
    for (int i = 0; i < m->edges.count; i++) {
        struct mux_part a = m->edges.from[i], b = m->edges.to[i];
        struct mux_part x = matching(before, nb, a), y = matching(after, na, b);
        t->ms[EQUALIZE] = fmax(t->ms[EQUALIZE], duration(a, x, m->trows));
        plan(t, i, x, y, m, LAYOUT_ROTATE);
        t->ms[RESTORE] = fmax(t->ms[RESTORE], duration(y, b, m->trows));
    }
}

/* Called after the map changes, while the old pane rectangles still
 * describe the displayed frame. Only animate panes in the same view. */
void mux_move_layout(struct mux *m) {
    struct mux_part old[MUX_VIEW_CELLS];
    int n = m->nparts;
    memcpy(old, m->part, sizeof(old));
    mux_relayout(m);
    if (!g_slide || m->zoom || m->nparts != n) return;
    for (int i = 0; i < n; i++)
        if (old[i].pane && !old[i].pane->visible) return;
    mux_animate_layout(m, old, n, LAYOUT_MOVE);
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

void mux_animate_layout(struct mux *m, const struct mux_part *old, int n, enum mux_layout_motion kind) {
    if (mux_sliding(m)) mux_slide_stop(m);
    if (!g_slide || m->zoom || !n || m->trows < 6 || m->tcols < 20) return;
    bool used[MUX_VIEW_CELLS] = {false};
    struct mux_transition *t = &m->edges.motion;
    *t = (struct mux_transition){.start = m->now};
    int count = m->nparts;
    for (int i = 0; i < m->nparts; i++) {
        struct mux_part b = m->part[i];
        int j = 0;
        while (j < n && (used[j] || old[j].pane != b.pane)) j++;
        struct mux_part a = j < n ? old[j] : folded(m, b);
        if (j < n) used[j] = true;
        m->edges.from[i] = a;
        m->edges.to[i] = b;
        plan(t, i, a, b, m, kind);
    }
    for (int j = 0; j < n && count < MUX_VIEW_CELLS; j++) {
        if (used[j] || !old[j].pane) continue;
        m->edges.from[count] = old[j];
        m->edges.to[count] = folded(m, old[j]);
        plan(t, count, old[j], m->edges.to[count], m, LAYOUT_RESIZE);
        count++;
    }
    if (!moving(t)) return;
    m->edges.shown_count = n;
    memcpy(m->edges.shown, old, (size_t)n * sizeof(*old));
    m->edges.kind = kind;
    m->edges.count = count;
    m->edges.target = m->nparts;
    m->edges.rows = m->arows;
    m->edges.cols = m->tcols;
}

/* Measure the current view without extending panes over empty windows.
 * The normal layout and the measuring pass use the same split ratios. */
static int map_parts(struct mux *m, struct mux_part *parts) {
    struct pane *cell[MUX_VIEW_CELLS];
    struct mux_part original[MUX_VIEW_CELLS];
    struct mux_divider div[MUX_VIEW_CELLS];
    int n = m->nparts, d = m->ndiv;
    memcpy(cell, m->cell, sizeof(cell));
    memcpy(original, m->part, sizeof(original));
    memcpy(div, m->div, sizeof(div));
    m->dry = true;
    mux_base_cells(m, m->cell);
    mux_band_lay_out(m, m->arows, m->tcols);
    int count = m->nparts;
    memcpy(parts, m->part, sizeof(original));
    m->dry = false;
    memcpy(m->cell, cell, sizeof(cell));
    memcpy(m->part, original, sizeof(original));
    memcpy(m->div, div, sizeof(div));
    m->nparts = n;
    m->ndiv = d;
    return count;
}

void mux_depart(struct mux *m) {
    struct mux_part natural[MUX_VIEW_CELLS];
    int n = map_parts(m, natural);
    struct mux_transition *t = &m->departure.motion;
    *t = (struct mux_transition){.start = m->now};
    for (int i = 0; i < m->nparts; i++) {
        struct mux_part a = m->part[i], b = matching(natural, n, a);
        m->departure.from[i] = m->departure.shown[i] = a;
        m->departure.to[i] = b;
        plan(t, i, a, b, m, LAYOUT_MOVE);
    }
    m->departure.count = moving(t) ? m->nparts : 0;
    m->departure.rows = m->arows;
    m->departure.cols = m->tcols;
}

/* The camera has stopped. Start with the actual terminal sizes, including
 * any cells clipped by the viewport on the way in. */
void mux_arrive(struct mux *m) {
    struct mux_part old[MUX_VIEW_CELLS], natural[MUX_VIEW_CELLS];
    int n = map_parts(m, natural);
    for (int i = 0; i < m->nparts; i++) {
        struct mux_part part = matching(natural, n, m->part[i]);
        m->edges.clip[i] = part;
        if (part.pane) {
            int rows, cols;
            backmux_screen_size(part.pane->scr, &rows, &cols);
            part.r1 = part.r0 + rows + (mux_info_on(m) && !part.r0);
            part.c1 = part.c0 + cols;
        }
        old[i] = part;
    }
    mux_animate_layout(m, old, m->nparts, LAYOUT_ARRIVE);
}

static int step(int a, int b, double e) {
    return (int)(a + (b - a) * e + 0.5);
}

static struct mux_part interpolate(struct mux_part a, struct mux_part b, double e,
                                   const struct mux_transition *t, int i) {
    switch (t->phase) {
    case EQUALIZE: b = t->before[i]; break;
    case CONTRACT: a = t->before[i]; b = t->small[i]; break;
    case CROSS: a = t->small[i]; b = t->moved[i]; break;
    case EXPAND: a = t->moved[i]; b = t->after[i]; break;
    case RESTORE: a = t->after[i]; break;
    }
    return (struct mux_part){step(a.r0, b.r0, e), step(a.c0, b.c0, e),
                             step(a.r1, b.r1, e), step(a.c1, b.c1, e), a.pane};
}

/* The destination already owns p->visible. A shared pane keeps its
 * terminal dimensions until arrival, even when two views overlap. */
void mux_depart_tick(struct mux *m) {
    if (!m->departure.count) return;
    if (m->departure.rows != m->arows || m->departure.cols != m->tcols || !g_slide) {
        m->departure.count = 0;
        return;
    }
    struct mux_transition *t = &m->departure.motion;
    double e = progress(t, m->now);
    for (int i = 0; i < m->departure.count; i++) {
        struct mux_part a = m->departure.from[i], b = m->departure.to[i];
        struct pane *p = a.pane;
        if (!p) continue;
        if (mux_base_slot(m, p) < 0) {
            m->departure.count = 0;
            return;
        }
        struct mux_part part = interpolate(a, b, e, t, i);
        m->departure.shown[i] = part;
        if (p->visible || (a.r0 == b.r0 && a.c0 == b.c0 && a.r1 == b.r1 && a.c1 == b.c1)) continue;
        int rows, cols;
        backmux_screen_size(p->scr, &rows, &cols);
        int height = part.r1 - part.r0 - (!part.r0 && mux_info_on(m) && part.r1 > 1);
        int width = part.c1 - part.c0;
        if (height != rows || width != cols) mux_pane_resize(p, height, width);
    }
    if (e >= 1) {
        t->phase++;
        t->start = m->now;
    }
    if (t->phase > RESTORE) m->departure.count = 0;
    else m->dirty = true;
}

bool mux_edge_frame(struct mux *m, struct comp_want *want) {
    struct mux_transition *t = &m->edges.motion;
    if (t->phase > RESTORE || m->arows != m->edges.rows || m->tcols != m->edges.cols ||
        m->nparts != m->edges.target || m->zoom) goto done;
    for (int i = 0; i < m->nparts; i++) {
        struct mux_part a = m->part[i], b = m->edges.to[i];
        if (a.pane != b.pane || a.r0 != b.r0 || a.r1 != b.r1 || a.c0 != b.c0 || a.c1 != b.c1) goto done;
    }
    for (int i = m->nparts; i < m->edges.count; i++)
        if (mux_base_slot(m, m->edges.from[i].pane) < 0) goto done;
    double e = progress(t, m->now);
    bool closing = t->phase == CONTRACT;
    int visible = 0;
    for (int i = 0; i < m->edges.count; i++) {
        struct mux_part a = m->edges.from[i], b = m->edges.to[i];
        struct mux_part part = interpolate(a, b, e, t, i);
        if (part.pane) part.pane->visible = false;
        if (m->edges.kind != LAYOUT_ARRIVE &&
            (part.c1 - part.c0 < MUX_QUAD_MIN_COLS || part.r1 - part.r0 < MUX_QUAD_MIN_ROWS)) continue;
        m->part[visible++] = part;
    }
    if (e >= 1) {
        t->phase++;
        t->start = m->now;
    }
    m->edges.shown_count = visible;
    memcpy(m->edges.shown, m->part, (size_t)visible * sizeof(*m->part));
    m->nparts = visible;
    mux_place_parts(m);
    /* Departing panes are clipped. Only the destination receives resizes. */
    for (int i = m->edges.target; i < m->edges.count; i++) m->edges.from[i].pane->visible = false;
    mux_panes_fit(m);
    /* A shrinking terminal can still extend into a neighbor's area. */
    if (m->edges.kind == LAYOUT_ARRIVE && closing) {
        for (int i = 0; i < m->nparts; i++)
            m->part[i] = intersection(m->part[i], m->edges.clip[i]);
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
