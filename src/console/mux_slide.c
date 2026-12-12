/* The viewport travels across live views of the map. Compose each
 * visible tile once per frame without resizing its programs. Zoom and
 * pane glides use the composed start and end frames. */
#include "mux.h"
#include "motion.h"

bool mux_sliding(const struct mux *m) {
    return m->slide_from.cells != NULL || m->cam || m->edges.count;
}

void mux_slide_stop(struct mux *m) {
    free(m->slide_from.cells);
    free(m->slide_to.cells);
    memset(&m->slide_from, 0, sizeof(m->slide_from));
    memset(&m->slide_to, 0, sizeof(m->slide_to));
    m->cam = false;
    m->edges.count = 0;
    m->slide_pending = false;
    m->glide = NULL;
    m->zooming = 0;
    m->dirty = true;
}

/* Called before the view moves to (nx, ny): the frame it leaves. */
void mux_slide_begin(struct mux *m, int nx, int ny) {
    int dx = nx - m->vx, dy = ny - m->vy;
    if (mux_sliding(m)) mux_slide_stop(m); /* a move mid-slide: from where the last one lands */
    if (!g_slide || (!dx && !dy) || m->tcols < 20 || m->arows < 6) return; /* on a screen worth it */
    m->slide_dx = dx, m->slide_dy = dy;
    m->cam_fx = m->vx, m->cam_fy = m->vy, m->cam_tx = nx, m->cam_ty = ny;
    if (!m->zoom) { /* the view travels over the map: nothing to take now */
        m->cam = true;
        m->slide_pending = true;
        m->dirty = true;
        return;
    }
    struct comp_want want;
    mux_compose_panes(m, &want);
    if (comp_take_frame(m->comp, &m->slide_from) != 0) return;
    m->slide_pending = true;
    m->dirty = true;
}

/* Called before zoom is turned on or off: the frame it leaves, and the
 * active pane's place when that is where its edges start from. */
void mux_zoom_begin(struct mux *m) {
    struct pane *p = m->active;
    if (mux_sliding(m)) mux_slide_stop(m);
    if (!g_slide || !p || !p->visible || mux_pane_total(m) <= 1 || m->tcols < 20 || m->arows < 6) return;
    struct comp_want want;
    mux_compose_panes(m, &want);
    if (comp_take_frame(m->comp, &m->slide_from) != 0) return;
    m->slide_pending = true;
    m->slide_dx = m->slide_dy = 0;
    m->glide = p;
    m->zooming = m->zoom ? -1 : 1;
    m->glide_row = mux_info_on(m) ? p->brow : p->row;
    m->glide_col = p->col;
    m->glide_h = p->row + p->rows - m->glide_row;
    m->glide_w = p->cols;
    m->dirty = true;
}

/* Called before pane p is moved while the view stays: where it is now. */
void mux_glide_begin(struct mux *m, struct pane *p) {
    if (mux_sliding(m)) mux_slide_stop(m);
    if (!g_slide || !p || !p->visible || m->tcols < 20 || m->arows < 6) return;
    struct comp_want want;
    mux_compose_panes(m, &want);
    if (comp_take_frame(m->comp, &m->slide_from) != 0) return;
    m->slide_pending = true;
    m->slide_dx = m->slide_dy = 0;
    m->glide = p;
    m->glide_row = mux_info_on(m) ? p->brow : p->row;
    m->glide_col = p->col;
    m->dirty = true;
}

static const struct backmux_cell *cell_at(const struct backmux_snapshot *s, int r, int c) {
    return &s->cells[(size_t)r * s->cols + (size_t)c];
}

static void blank_cell(struct backmux_cell *cell) {
    memset(cell, 0, sizeof(*cell));
    cell->ch = ' ', cell->width = 1, cell->flags = BACKMUX_CELL_FG_DEFAULT | BACKMUX_CELL_BG_DEFAULT;
}

static void edge_cell(struct backmux_cell *cell, uint32_t line) {
    blank_cell(cell);
    cell->ch = line;
}

/* Zoom at e (0 to 1) of the way: the pane's rectangle between its place
 * and the whole screen, showing the zoomed pane from its top-left corner;
 * around it, the screen with every pane. */
static void zoom_frame(struct mux *m, struct backmux_snapshot *frame, double e) {
    const struct pane *g = m->glide;
    int rows = frame->rows, cols = frame->cols;
    bool in = m->zooming > 0;
    const struct backmux_snapshot *whole = in ? &m->slide_to : &m->slide_from, *all = in ? &m->slide_from : &m->slide_to;
    /* the pane's place: recorded when zooming in, where it is now when out */
    int pr = in ? m->glide_row : (mux_info_on(m) ? g->brow : g->row), pc = in ? m->glide_col : g->col;
    int ph = in ? m->glide_h : g->row + g->rows - pr, pw = in ? m->glide_w : g->cols;
    double k = in ? e : 1.0 - e; /* how much of the screen it has */
    int r0 = pr - (int)(pr * k), c0 = pc - (int)(pc * k);
    int h = ph + (int)((rows - ph) * k), w = pw + (int)((cols - pw) * k);
    for (int r = 0; r < rows; r++)
        for (int c = 0; c < cols; c++) {
            bool inside = r >= r0 && r < r0 + h && c >= c0 && c < c0 + w;
            frame->cells[(size_t)r * cols + (size_t)c] = inside ? *cell_at(whole, r - r0, c - c0) : *cell_at(all, r, c);
        }
    /* its edges, where they are not the screen's: the lines that travel */
    for (int r = r0; r < r0 + h && r < rows; r++) {
        if (c0 > 0) edge_cell(&frame->cells[(size_t)r * cols + (size_t)(c0 - 1)], 0x2502);
        if (c0 + w < cols) edge_cell(&frame->cells[(size_t)r * cols + (size_t)(c0 + w)], 0x2502);
    }
    for (int c = c0; c < c0 + w && c < cols && r0 + h < rows; c++)
        edge_cell(&frame->cells[(size_t)(r0 + h) * cols + (size_t)c], 0x2500);
}

/* Draw a live section of the map without sending resize events. */
static bool window_tile(struct mux *m, int wx, int wy, struct backmux_snapshot *tile) {
    struct geometry {
        bool visible;
        int row, col, rows, cols, brow, box_col, box_w, mark_col, close_col;
    } was[MUX_SLOTS];
    struct pane *cell[MUX_VIEW_CELLS];
    struct mux_part part[MUX_VIEW_CELLS];
    struct mux_divider div[MUX_VIEW_CELLS];
    int vx = m->vx, vy = m->vy, nparts = m->nparts, ndiv = m->ndiv;
    bool zoom = m->zoom;
    memcpy(cell, m->cell, sizeof(cell));
    memcpy(part, m->part, sizeof(part));
    memcpy(div, m->div, sizeof(div));
    for (int i = 0; i < MUX_SLOTS; i++) {
        const struct pane *p = m->base[i];
        if (p) was[i] = (struct geometry){p->visible, p->row, p->col, p->rows, p->cols, p->brow,
                                          p->box_col, p->box_w, p->mark_col, p->close_col};
    }
    m->dry = true;
    m->vx = wx, m->vy = wy, m->zoom = false;
    mux_relayout(m);
    struct comp_want want;
    mux_compose_panes(m, &want);
    bool taken = comp_take_frame(m->comp, tile) == 0;
    m->vx = vx, m->vy = vy, m->zoom = zoom, m->nparts = nparts, m->ndiv = ndiv;
    memcpy(m->part, part, sizeof(part));
    memcpy(m->div, div, sizeof(div));
    memcpy(m->cell, cell, sizeof(cell));
    for (int i = 0; i < MUX_SLOTS; i++) {
        struct pane *p = m->base[i];
        if (!p) continue;
        p->visible = was[i].visible, p->row = was[i].row, p->col = was[i].col;
        p->rows = was[i].rows, p->cols = was[i].cols, p->brow = was[i].brow;
        p->box_col = was[i].box_col, p->box_w = was[i].box_w;
        p->mark_col = was[i].mark_col, p->close_col = was[i].close_col;
    }
    m->dry = false;
    return taken;
}

/* Use one coordinate system for both timing and drawing. Each zone
 * spans six quads, including when the view size does not divide six. */
static int origin(int quad, int cells, int span) {
    return (quad * cells + span / 2) / span;
}

struct strip { int quad, start, length; };

static struct strip strip_at(int position, int cells, int span) {
    int q = 0;
    while (q + 1 < MUX_MAP && origin(q + 1, cells, span) <= position) q++;
    int zone = q / MUX_ZONE * MUX_ZONE;
    int base = zone + (q - zone) / span * span;
    if (base + span > zone + MUX_ZONE) base = zone + MUX_ZONE - span;
    int start = position - origin(base, cells, span);
    return (struct strip){base, start, cells - start};
}

static bool travel_frame(struct mux *m, struct backmux_snapshot *frame, double e) {
    int rows = frame->rows, cols = frame->cols;
    int w = mux_view_w(m), h = mux_view_h(m);
    int fx = origin(m->cam_fx, cols, w), fy = origin(m->cam_fy, rows, h);
    int x0 = fx + (int)round((origin(m->cam_tx, cols, w) - fx) * e);
    int y0 = fy + (int)round((origin(m->cam_ty, rows, h) - fy) * e);
    for (int r = 0; r < rows;) {
        struct strip y = strip_at(y0 + r, rows, h);
        if (y.length <= 0) return false;
        for (int c = 0; c < cols;) {
            struct strip x = strip_at(x0 + c, cols, w);
            if (x.length <= 0) return false;
            struct backmux_snapshot tile;
            if (!window_tile(m, x.quad, y.quad, &tile)) return false;
            if (tile.rows < rows || tile.cols < cols) {
                free(tile.cells);
                return false;
            }
            int width = x.length < cols - c ? x.length : cols - c;
            for (int j = 0; j < y.length && r + j < rows; j++)
                memcpy(frame->cells + (size_t)(r+j) * cols + c, cell_at(&tile, y.start+j, x.start),
                       (size_t)width * sizeof(*frame->cells));
            free(tile.cells);
            c += width;
        }
        r += y.length;
    }
    return true;
}

static double travel_ms(const struct mux *m) {
    int w = mux_view_w(m), h = mux_view_h(m);
    int dx = origin(m->cam_tx, m->tcols, w) - origin(m->cam_fx, m->tcols, w);
    int dy = origin(m->cam_ty, m->arows, h) - origin(m->cam_fy, m->arows, h);
    if (m->glide) {
        const struct pane *p = m->glide;
        int row = mux_info_on(m) ? p->brow : p->row;
        dx = p->col - m->glide_col;
        dy = row - m->glide_row;
        if (m->zooming) {
            dx = (int)fmax(abs(dx), abs(p->col + p->cols - m->glide_col - m->glide_w));
            dy = (int)fmax(abs(dy), abs(p->row + p->rows - m->glide_row - m->glide_h));
        }
    }
    return fmax(1, motion_travel_ms(dx, dy, m->trows, m->glide != NULL));
}

/* One frame of the slide into the compositor, then chat, the bar and the
 * rest over it. false when there is no slide (or it just ended). */
bool mux_slide_frame(struct mux *m, struct comp_want *want) {
    if (!mux_sliding(m)) return false;
    if (m->edges.count) return mux_edge_frame(m, want);
    if (m->glide && (mux_base_slot(m, m->glide) < 0 || !m->glide->visible)) {
        mux_slide_stop(m);
        return false;
    }
    /* what the terminal is told while the screen moves: no cursor, the
     * mouse still reported (a click mid-slide still lands) */
    memset(want, 0, sizeof(*want));
    want->mouse = BACKMUX_MOUSE_DRAG;
    if (m->slide_pending && m->cam) { /* the view has its target: the travel starts */
        m->slide_pending = false;
        m->slide_start = m->now;
    }
    if (m->slide_pending) { /* the view has moved: the frame it arrives at */
        mux_compose_panes(m, want);
        if (comp_take_frame(m->comp, &m->slide_to) != 0) {
            mux_slide_stop(m);
            return false;
        }
        m->slide_pending = false;
        m->slide_start = m->now;
    }
    double t = (double)(m->now - m->slide_start) / travel_ms(m);
    if (t >= 1.0 || (!m->cam && (m->slide_from.rows != m->slide_to.rows || m->slide_from.cols != m->slide_to.cols))) {
        bool arriving = m->cam && t >= 1.0;
        mux_slide_stop(m);
        if (arriving) mux_arrive(m);
        return m->edges.count && mux_edge_frame(m, want);
    }
    int rows = m->cam || m->arows < m->slide_from.rows ? m->arows : m->slide_from.rows, cols = m->cam ? m->tcols : m->slide_from.cols;
    /* how far the content travels on each axis: half the screen for one
     * place, a whole screen for more */
    int dx = m->slide_dx, dy = m->slide_dy;
    int tx = !dx ? 0 : (dx > 0 ? 1 : -1) * (abs(dx) >= 2 ? cols : (cols + 1) / 2);
    int ty = !dy ? 0 : (dy > 0 ? 1 : -1) * (abs(dy) >= 2 ? rows : (rows + 1) / 2);
    int sx = (int)(motion_ease(t) * tx + (tx < 0 ? -0.5 : 0.5)), sy = (int)(motion_ease(t) * ty + (ty < 0 ? -0.5 : 0.5));
    struct pane *g = m->glide;
    struct backmux_snapshot frame = {.rows = (uint16_t)rows, .cols = (uint16_t)cols};
    frame.cells = malloc((size_t)rows * (size_t)cols * sizeof(*frame.cells));
    if (!frame.cells) {
        mux_slide_stop(m);
        return false;
    }
    if (m->cam) {
        if (!travel_frame(m, &frame, motion_ease(t))) {
            free(frame.cells);
            mux_slide_stop(m);
            return false;
        }
    } else if (g && m->zooming) {
        zoom_frame(m, &frame, motion_ease(t));
    } else if (g) {
        /* the glide: everything where it ends up, and the pane - as it is
         * at its new place, name bar and all - where it has got to */
        for (int r = 0; r < rows; r++)
            memcpy(&frame.cells[(size_t)r * cols], cell_at(&m->slide_to, r, 0), (size_t)cols * sizeof(*frame.cells));
        int r1 = mux_info_on(m) ? g->brow : g->row, c1 = g->col;
        int h = g->row + g->rows - r1, w = g->cols;
        double e = motion_ease(t);
        int r0 = m->glide_row + (int)((r1 - m->glide_row) * e), c0 = m->glide_col + (int)((c1 - m->glide_col) * e);
        for (int rr = 0; rr < h; rr++) /* its new place is empty until it arrives: one pane on screen, not two */
            for (int cc = 0; cc < w; cc++) {
                int br = r1 + rr, bc = c1 + cc;
                if (br < 0 || br >= rows || bc < 0 || bc >= cols) continue;
                struct backmux_cell *blank = &frame.cells[(size_t)br * cols + (size_t)bc];
                memset(blank, 0, sizeof(*blank));
                blank->ch = ' ', blank->width = 1, blank->flags = BACKMUX_CELL_FG_DEFAULT | BACKMUX_CELL_BG_DEFAULT;
            }
        for (int rr = 0; rr < h; rr++)
            for (int cc = 0; cc < w; cc++) {
                int sr = r1 + rr, sc = c1 + cc, dr = r0 + rr, dc = c0 + cc;
                if (sr < 0 || sr >= rows || sc < 0 || sc >= cols || dr < 0 || dr >= rows || dc < 0 || dc >= cols) continue;
                frame.cells[(size_t)dr * cols + (size_t)dc] = *cell_at(&m->slide_to, sr, sc);
            }
    }
    /* the slide: the frame left is at the origin and the frame arrived at
     * is (tx, ty) from it; the screen looks at (sx, sy). Where neither is,
     * the map has nothing to show. */
    for (int r = 0; r < rows && !g && !m->cam; r++)
        for (int c = 0; c < cols; c++) {
            int x = c + sx, y = r + sy;
            struct backmux_cell *out = &frame.cells[(size_t)r * cols + (size_t)c];
            if (x - tx >= 0 && x - tx < cols && y - ty >= 0 && y - ty < rows) *out = *cell_at(&m->slide_to, y - ty, x - tx);
            else if (x >= 0 && x < cols && y >= 0 && y < rows) *out = *cell_at(&m->slide_from, y, x);
            else blank_cell(out);
        }
    /* a wide character cut at the seam cannot be drawn: blanks there */
    for (int r = 0; r < rows; r++) {
        struct backmux_cell *row = &frame.cells[(size_t)r * cols];
        for (int c = 0; c < cols; c++) {
            bool orphan = row[c].width == 0 && (c == 0 || row[c - 1].width != 2);
            bool cut = row[c].width == 2 && (c + 1 >= cols || row[c + 1].width != 0);
            if (orphan || cut) {
                memset(&row[c], 0, sizeof(row[c]));
                row[c].ch = ' ';
                row[c].width = 1;
                row[c].flags = BACKMUX_CELL_FG_DEFAULT | BACKMUX_CELL_BG_DEFAULT;
            }
        }
    }
    comp_begin(m->comp, NULL);
    comp_blit(m->comp, &frame, 0, 0, rows, cols);
    free(frame.cells);
    want->cursor_visible = false; /* no cursor while the screen moves */
    mux_finish_frame(m, want);
    m->dirty = true; /* the next frame of it */
    return true;
}
