/* Travel between overlapping views. Each pane has one rectangle, including
 * panes shared by both views. Its visible part is clipped by the compositor. */
#include "mux.h"
#include <math.h>

static int find(const struct mux_part *parts, int n, const struct pane *p) {
    for (int i = 0; i < n; i++) if (parts[i].pane == p) return i;
    return -1;
}

void mux_travel_begin(struct mux *m) {
    m->travel.count = 0;
    m->travel.ready = false;
    m->travel.cols = m->tcols;
    m->travel.rows = m->arows;
    for (int i = 0; i < m->nparts; i++)
        if (m->part[i].pane) m->travel.from[m->travel.count++] = m->part[i];
}

/* Measure an offscreen pane in its own window with that window's splits.
 * Restore every layout array before handing control back to the renderer. */
static struct mux_part outside(struct mux *m, struct mux_part a, int vx, int vy) {
    int home = mux_base_slot(m, a.pane);
    int x = (home % MUX_MAP) & ~1, y = (home / MUX_MAP) & ~1;
    int w = mux_view_w(m), h = mux_view_h(m);
    if (w == 1) x = home % MUX_MAP;
    if (h == 1) y = home / MUX_MAP;
    mux_view_clamp(m, &x, &y);
    int n = m->nparts, d = m->ndiv, ox = m->vx, oy = m->vy;
    struct mux_part parts[MUX_VIEW_CELLS];
    struct mux_divider div[MUX_VIEW_CELLS];
    struct pane *cells[MUX_VIEW_CELLS];
    memcpy(parts, m->part, sizeof(parts));
    memcpy(div, m->div, sizeof(div));
    memcpy(cells, m->cell, sizeof(cells));
    m->vx = x, m->vy = y;
    m->dry = true;
    mux_base_cells(m, m->cell);
    mux_band_lay_out(m, m->arows, m->tcols);
    int i = find(m->part, m->nparts, a.pane);
    if (i >= 0) a = m->part[i];
    m->dry = false;
    m->vx = ox, m->vy = oy, m->nparts = n, m->ndiv = d;
    memcpy(m->part, parts, sizeof(parts));
    memcpy(m->div, div, sizeof(div));
    memcpy(m->cell, cells, sizeof(cells));
    int dx = (int)round((double)(x - vx) * (m->tcols + 1) / w);
    int dy = (int)round((double)(y - vy) * (m->arows + !mux_info_on(m)) / h);
    if (y != vy && mux_info_on(m) && !a.r0) a.r0++;
    a.c0 += dx, a.c1 += dx;
    a.r0 += dy, a.r1 += dy;
    return a;
}

static void prepare(struct mux *m) {
    int n = m->travel.count;
    for (int i = 0; i < n; i++) {
        struct mux_part a = m->travel.from[i];
        int j = find(m->part, m->nparts, a.pane);
        if (j >= 0) m->travel.to[i] = m->part[j];
        else m->travel.to[i] = outside(m, a, m->cam_tx, m->cam_ty);
    }
    for (int j = 0; j < m->nparts && m->travel.count < 2 * MUX_VIEW_CELLS; j++) {
        struct mux_part b = m->part[j];
        if (!b.pane || find(m->travel.from, n, b.pane) >= 0) continue;
        int i = m->travel.count++;
        m->travel.from[i] = outside(m, b, m->cam_fx, m->cam_fy);
        m->travel.to[i] = b;
    }
    m->travel.ready = true;
}

static void fit(struct mux *m, struct mux_part a) {
    int w = a.c1 - a.c0, h = a.r1 - a.r0 - (!a.r0 && mux_info_on(m) && a.r1 > 1);
    if (w < 1 || h < 1) return;
    int rows, cols;
    backmux_screen_size(a.pane->scr, &rows, &cols);
    if (w != cols || h != rows) mux_pane_resize(a.pane, h, w);
}

void mux_travel_finish(struct mux *m) {
    if (m->travel.ready)
        for (int i = 0; i < m->travel.count; i++) {
            struct mux_part end = m->travel.to[i];
            if (mux_base_slot(m, end.pane) >= 0 && !end.pane->visible) fit(m, end);
        }
    m->travel.ready = false;
    m->travel.count = 0;
}

static int edge(int a, int b, double e) {
    return (int)floor(a + (b - a) * e + 0.5);
}

bool mux_travel_frame(struct mux *m, double e, struct comp_want *want) {
    if (m->travel.rows != m->arows || m->travel.cols != m->tcols) return false;
    for (int i = 0; i < m->travel.count; i++)
        if (mux_base_slot(m, m->travel.from[i].pane) < 0) return false;
    if (!m->travel.ready) prepare(m);
    for (int i = 0; i < m->travel.count; i++) {
        struct mux_part a = m->travel.from[i], b = m->travel.to[i];
        struct mux_part part = {edge(a.r0, b.r0, e), edge(a.c0, b.c0, e),
                                edge(a.r1, b.r1, e), edge(a.c1, b.c1, e), a.pane};
        m->travel.shown[i] = part;
        fit(m, part);
    }
    /* Longer trips also pass over windows outside both endpoint layouts. */
    if (abs(m->cam_tx - m->cam_fx) > mux_view_w(m) || abs(m->cam_ty - m->cam_fy) > mux_view_h(m))
        return false;
    mux_draw_travel(m, m->travel.shown, m->travel.count, want);
    return true;
}
