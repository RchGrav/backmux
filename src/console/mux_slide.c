/* console/mux_slide.c - the screen moving to what it shows next.
 *
 * The slide: when the view moves (Alt-arrows past the edge, a window key,
 * selecting a pane elsewhere), it travels over the map for about 250 ms
 * instead of jumping, and the windows on the way pass by. Only where the
 * view is going changes: on the way every pane is drawn as it is in its
 * own window - its shape there follows from what shares the window and
 * from the taller-or-wider preference - at the size its program has, cut
 * or padded. Nothing is resized until the view lands, where panes take the
 * room they have (mux_relayout). Why: a jump reads as everything changing
 * at once; the travel shows which way it went and what was passed.
 *
 * Zoomed, one pane fills the screen before and after: the frame left and
 * the frame arrived at slide past each other instead.
 *
 * The glide: a pane moved while the view stays is drawn at each point
 * between where it was and where it is now. Why: a pane that jumped would
 * read as two panes changing, not one moving.
 *
 * Zoom: the pane's edges travel between its place and the whole screen.
 *
 * All are optional (config slide off, or Slide on the bar) and none holds
 * up a key: one pressed mid-way ends it at once and goes where it was
 * meant to, and held keys move at full speed, since each new move starts
 * from where the last one landed.
 *
 * How: each window on the way is laid out and composed once, without
 * telling any program (m->dry), and each frame is cut from those. */
#include "mux.h"

#define SLIDE_MS 250

/* How long a slide lasts. A test build (-DBACKMUX_TESTING) takes it from
 * BACKMUX_TEST_SLIDE_MS, so the suite can see a frame between two views on a
 * busy machine instead of sampling a short window it may miss. */
static int slide_ms(void) {
#ifdef BACKMUX_TESTING
    const char *t = getenv("BACKMUX_TEST_SLIDE_MS");
    if (t && atoi(t) > 0) return atoi(t);
#endif
    return SLIDE_MS;
}

bool mux_sliding(const struct mux *m) {
    return m->slide_from.cells != NULL || m->cam;
}

void mux_slide_stop(struct mux *m) {
    free(m->slide_from.cells);
    free(m->slide_to.cells);
    memset(&m->slide_from, 0, sizeof(m->slide_from));
    memset(&m->slide_to, 0, sizeof(m->slide_to));
    for (int i = 0; i < m->cam_n; i++) free(m->cam_tile[i].snap.cells);
    m->cam_n = 0;
    m->cam = false;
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
    if (mux_view_w(m) != 2 || mux_view_h(m) != 2 || mux_adjust_on(m)) return; /* the slide draws each window at even size, the screen's whole */
    if (!m->zoom) { /* the view travels over the map: nothing to take now */
        m->cam = true;
        m->cam_fx = m->vx, m->cam_fy = m->vy, m->cam_tx = nx, m->cam_ty = ny;
        m->slide_pending = true;
        m->dirty = true;
        return;
    }
    struct comp_want want;
    mux_compose_panes(m, &want);
    if (comp_take_frame(m->comp, &m->slide_from) != 0) return;
    m->slide_pending = true;
    m->slide_dx = dx, m->slide_dy = dy;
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

static double ease_out(double t) {
    double u = 1.0 - t;
    return 1.0 - u * u * u;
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

/* Window (wx, wy) as it is on its own, composed without telling any
 * program: the view is put there, laid out dry, drawn, and everything put
 * back. NULL when it cannot be drawn. */
static const struct backmux_snapshot *window_tile(struct mux *m, int wx, int wy) {
    for (int i = 0; i < m->cam_n; i++)
        if (m->cam_tile[i].wx == wx && m->cam_tile[i].wy == wy) return &m->cam_tile[i].snap;
    if (m->cam_n == MUX_CAM_TILES) { /* the one drawn longest ago: the view has passed it */
        free(m->cam_tile[0].snap.cells);
        memmove(&m->cam_tile[0], &m->cam_tile[1], (MUX_CAM_TILES - 1) * sizeof(m->cam_tile[0]));
        m->cam_n--;
    }
    struct geometry { bool visible; int row, col, rows, cols, brow; } was[MUX_SLOTS];
    struct pane *cell[MUX_VIEW_CELLS];
    struct mux_part part[MUX_VIEW_CELLS];
    struct mux_divider div[MUX_VIEW_CELLS];
    int vx = m->vx, vy = m->vy, nparts = m->nparts, ndiv = m->ndiv;
    bool zoom = m->zoom, grid = m->grid;
    memcpy(cell, m->cell, sizeof(cell));
    memcpy(part, m->part, sizeof(part));
    memcpy(div, m->div, sizeof(div));
    for (int i = 0; i < MUX_SLOTS; i++) {
        const struct pane *p = m->base[i];
        if (p) was[i] = (struct geometry){p->visible, p->row, p->col, p->rows, p->cols, p->brow};
    }
    m->dry = true;
    m->vx = wx * 2, m->vy = wy * 2, m->zoom = false, m->grid = true;
    mux_relayout(m);
    struct comp_want want;
    mux_compose_panes(m, &want);
    struct mux_tile *tile = &m->cam_tile[m->cam_n];
    bool taken = comp_take_frame(m->comp, &tile->snap) == 0;
    m->vx = vx, m->vy = vy, m->zoom = zoom, m->grid = grid, m->nparts = nparts, m->ndiv = ndiv;
    memcpy(m->part, part, sizeof(part));
    memcpy(m->div, div, sizeof(div));
    memcpy(m->cell, cell, sizeof(cell));
    for (int i = 0; i < MUX_SLOTS; i++) {
        struct pane *p = m->base[i];
        if (!p) continue;
        p->visible = was[i].visible, p->row = was[i].row, p->col = was[i].col;
        p->rows = was[i].rows, p->cols = was[i].cols, p->brow = was[i].brow;
    }
    m->dry = false;
    if (!taken) return NULL;
    tile->wx = wx, tile->wy = wy;
    m->cam_n++;
    return &tile->snap;
}

/* Where place p of a row of places starts on the map, in cells: a window
 * is one screen (span cells), and its second place starts past the line. */
static int place_start(int p, int span) {
    return p / 2 * span + (p % 2 ? (span + 1) / 2 : 0);
}

/* The view at e (0 to 1) of the way from where it left to where it lands:
 * each cell from the window it is over. */
static bool travel_frame(struct mux *m, struct backmux_snapshot *frame, double e) {
    int rows = frame->rows, cols = frame->cols;
    int fx = place_start(m->cam_fx, cols), fy = place_start(m->cam_fy, rows);
    int x0 = fx + (int)((place_start(m->cam_tx, cols) - fx) * e), y0 = fy + (int)((place_start(m->cam_ty, rows) - fy) * e);
    const struct backmux_snapshot *tile[2][2];
    for (int j = 0; j < 2; j++)
        for (int i = 0; i < 2; i++) {
            /* on a window's own edge there is no second one to draw (nor, at the map's end, to ask for) */
            bool needed = (i == 0 || x0 % cols) && (j == 0 || y0 % rows);
            tile[j][i] = needed ? window_tile(m, x0 / cols + i, y0 / rows + j) : tile[0][0];
            if (!tile[j][i] || tile[j][i]->rows < rows || tile[j][i]->cols < cols) return false;
        }
    for (int r = 0; r < rows; r++)
        for (int c = 0; c < cols; c++) {
            int x = x0 + c, y = y0 + r;
            frame->cells[(size_t)r * cols + (size_t)c] = *cell_at(tile[y / rows - y0 / rows][x / cols - x0 / cols], y % rows, x % cols);
        }
    return true;
}

/* One frame of the slide into the compositor, then chat, the bar and the
 * rest over it. false when there is no slide (or it just ended). */
bool mux_slide_frame(struct mux *m, struct comp_want *want) {
    if (!mux_sliding(m)) return false;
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
    double t = (double)(m->now - m->slide_start) / slide_ms();
    if (t >= 1.0 || (!m->cam && (m->slide_from.rows != m->slide_to.rows || m->slide_from.cols != m->slide_to.cols))) {
        mux_slide_stop(m);
        return false;
    }
    int rows = m->cam || m->arows < m->slide_from.rows ? m->arows : m->slide_from.rows, cols = m->cam ? m->tcols : m->slide_from.cols;
    /* how far the content travels on each axis: half the screen for one
     * place, a whole screen for more */
    int dx = m->slide_dx, dy = m->slide_dy;
    int tx = !dx ? 0 : (dx > 0 ? 1 : -1) * (abs(dx) >= 2 ? cols : (cols + 1) / 2);
    int ty = !dy ? 0 : (dy > 0 ? 1 : -1) * (abs(dy) >= 2 ? rows : (rows + 1) / 2);
    int sx = (int)(ease_out(t) * tx + (tx < 0 ? -0.5 : 0.5)), sy = (int)(ease_out(t) * ty + (ty < 0 ? -0.5 : 0.5));
    struct pane *g = m->glide;
    if (g && (mux_base_slot(m, g) < 0 || !g->visible)) { /* it left, or went out of view */
        mux_slide_stop(m);
        return false;
    }
    struct backmux_snapshot frame = {.rows = (uint16_t)rows, .cols = (uint16_t)cols};
    frame.cells = malloc((size_t)rows * (size_t)cols * sizeof(*frame.cells));
    if (!frame.cells) {
        mux_slide_stop(m);
        return false;
    }
    if (m->cam) {
        if (!travel_frame(m, &frame, ease_out(t))) {
            free(frame.cells);
            mux_slide_stop(m);
            return false;
        }
    } else if (g && m->zooming) {
        zoom_frame(m, &frame, ease_out(t));
    } else if (g) {
        /* the glide: everything where it ends up, and the pane - as it is
         * at its new place, name bar and all - where it has got to */
        for (int r = 0; r < rows; r++)
            memcpy(&frame.cells[(size_t)r * cols], cell_at(&m->slide_to, r, 0), (size_t)cols * sizeof(*frame.cells));
        int r1 = mux_info_on(m) ? g->brow : g->row, c1 = g->col;
        int h = g->row + g->rows - r1, w = g->cols;
        double e = ease_out(t);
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
