/* Layout changes move panes at their destination sizes. */
#include "mux.h"
#include "motion.h"

void mux_change_edges(struct mux *m, int window) {
    if (window < 0) m->grid = !m->grid;
    else if (mux_slot_number(m) && window / 9 == mux_view_zone(m)) {
        uint8_t *wide = &m->layouts.view[window / 9].wide[window % 9];
        *wide = !*wide;
    } else m->wide[window] = !m->wide[window];
    mux_move_layout(m);
}

void mux_move_layout(struct mux *m) {
    struct mux_part old[MUX_VIEW_CELLS];
    int n = m->edges.count ? m->edges.count : m->nparts;
    memcpy(old, m->edges.count ? m->edges.shown : m->part, sizeof(old));
    mux_relayout(m);
    mux_animate_layout(m, old, n);
}

/* Match panes by identity. Newly visible panes start at their destination. */
void mux_animate_layout(struct mux *m, const struct mux_part *old, int n) {
    if (mux_sliding(m)) mux_slide_stop(m);
    if (!g_slide || mux_is_zoomed(m) || !n || m->trows < 6 || m->tcols < 20) return;
    double duration = 0;
    for (int i = 0; i < m->nparts; i++) {
        struct mux_part b = m->part[i], a = b;
        for (int j = 0; b.pane && j < n; j++)
            if (old[j].pane == b.pane) {
                a = old[j];
                break;
            }
        m->edges.from[i] = m->edges.shown[i] = a;
        m->edges.to[i] = b;
        duration = fmax(duration, motion_travel_ms(b.c0 - a.c0, b.r0 - a.r0, m->trows, true));
    }
    if (duration <= 0) return;
    m->edges.count = m->nparts;
    m->edges.start = m->now;
    m->edges.duration = duration;
}

bool mux_edge_frame(struct mux *m, struct comp_want *want) {
    double t = (double)(m->now - m->edges.start) / m->edges.duration;
    if (t >= 1 || m->nparts != m->edges.count || mux_is_zoomed(m)) goto done;
    for (int i = 0; i < m->nparts; i++) {
        struct mux_part a = m->part[i], b = m->edges.to[i];
        if (a.pane != b.pane || a.r0 != b.r0 || a.r1 != b.r1 || a.c0 != b.c0 || a.c1 != b.c1) goto done;
        m->edges.shown[i] = mux_translate(m->edges.from[i], b, motion_ease(t));
    }
    mux_draw_travel(m, m->edges.shown, m->edges.count, want);
    return true;
done:
    m->edges.count = 0;
    return false;
}
