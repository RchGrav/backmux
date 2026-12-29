/* Nearby views interpolate pane positions. Distant views also draw
 * intermediate windows. Zoom draws the live pane over the other panes. */
#include "mux.h"
#include "compose_internal.h"
#include "motion.h"

bool mux_sliding(const struct mux *m) {
    return m->slide_from.cells != NULL || m->cam || m->edges.count;
}

void mux_slide_stop(struct mux *m) {
    free(m->slide_from.cells);
    free(m->slide_to.cells);
    memset(&m->slide_from, 0, sizeof(m->slide_from));
    memset(&m->slide_to, 0, sizeof(m->slide_to));
    if (m->cam) mux_travel_finish(m);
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
    /* Zones have independent layouts and may change terminal owners. */
    if (nx / MUX_ZONE != m->vx / MUX_ZONE || ny / MUX_ZONE != m->vy / MUX_ZONE) {
        mux_slide_stop(m);
        return;
    }
    if (m->cam && m->travel.ready && !mux_is_zoomed(m) && (dx || dy)) {
        /* Retarget from the last displayed rectangles, including a reversal. */
        memcpy(m->travel.from, m->travel.shown, sizeof(m->travel.from));
        m->travel.ready = false;
        m->cam_fx = m->vx, m->cam_fy = m->vy, m->cam_tx = nx, m->cam_ty = ny;
        m->slide_pending = m->dirty = true;
        return;
    }
    if (mux_sliding(m)) mux_slide_stop(m);
    if (!g_slide || (!dx && !dy) || m->tcols < 20 || m->arows < 6) return; /* on a screen worth it */
    m->slide_dx = dx, m->slide_dy = dy;
    m->cam_fx = m->vx, m->cam_fy = m->vy, m->cam_tx = nx, m->cam_ty = ny;
    if (!mux_is_zoomed(m)) {
        mux_travel_begin(m);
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
    m->zooming = mux_is_zoomed(m) ? -1 : 1;
    m->glide_row = p->row;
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

static void zoom_frame(struct mux *m, struct comp_want *want, double e) {
    struct pane *p = m->glide;
    struct mux_part from = {.r0 = m->glide_row, .c0 = m->glide_col};
    struct mux_part to = {p->row, p->col, p->row + p->rows, p->col + p->cols, p};
    struct mux_part part = mux_translate(from, to, e);
    mux_draw_travel(m, &part, 1, want);
}

/* Draw a live section of the map without sending resize events. */
static bool window_tile(struct mux *m, int wx, int wy, struct backmux_snapshot *tile,
                        struct backmux_lines *seam, int offset) {
    struct geometry {
        bool visible;
        int row, col, rows, cols, brow, box_col, box_w, mark_col, close_col;
    } was[MUX_SLOTS];
    struct pane *cell[MUX_VIEW_CELLS];
    struct mux_part part[MUX_VIEW_CELLS];
    struct mux_divider div[MUX_VIEW_CELLS];
    int vx = m->vx, vy = m->vy, nparts = m->nparts, ndiv = m->ndiv;
    memcpy(cell, m->cell, sizeof(cell));
    memcpy(part, m->part, sizeof(part));
    memcpy(div, m->div, sizeof(div));
    for (int i = 0; i < MUX_SLOTS; i++) {
        const struct pane *p = m->base[i];
        if (p) was[i] = (struct geometry){p->visible, p->row, p->col, p->rows, p->cols, p->brow,
                                          p->box_col, p->box_w, p->mark_col, p->close_col};
    }
    m->dry = true;
    m->vx = wx, m->vy = wy;
    mux_relayout(m);
    struct comp_want want;
    mux_compose_panes(m, &want);
    /* Only one shared column can enter the view. Resolve its junctions
     * from both tiles while their pane rectangles are available. */
    for (int i = 0; i < m->nparts; i++) {
        const struct mux_part *a = &m->part[i];
        if (!a->pane) continue;
        int top = !a->r0 && mux_info_on(m) ? 0 : a->r0 - 1;
        int weight = a->pane == m->active ? BACKMUX_LINE_HEAVY : BACKMUX_LINE_LIGHT;
        backmux_lines_rect(seam, offset + a->c0 - 1, top, a->c1 - a->c0 + 2, a->r1 - top + 1, weight);
    }
    bool taken = comp_take_frame(m->comp, tile) == 0;
    m->vx = vx, m->vy = vy, m->nparts = nparts, m->ndiv = ndiv;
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

/* The column between two full-width views belongs to their shared border. */
static struct backmux_cell border_cell(uint32_t ch) {
    return (struct backmux_cell){
        .ch = ch, .width = 1, .flags = BACKMUX_CELL_FG_INDEXED | BACKMUX_CELL_BG_DEFAULT, .fg_idx = ST_SEP.fg,
    };
}

static bool travel_frame(struct mux *m, struct backmux_snapshot *frame, double e) {
    int rows = frame->rows, cols = frame->cols;
    int w = mux_view_w(m), h = mux_view_h(m);
    int fx = origin(m->cam_fx, cols + 1, w), fy = origin(m->cam_fy, rows, h);
    int x0 = fx + (int)round((origin(m->cam_tx, cols + 1, w) - fx) * e);
    int y0 = fy + (int)round((origin(m->cam_ty, rows, h) - fy) * e);
    for (int r = 0; r < rows;) {
        struct strip y = strip_at(y0 + r, rows, h);
        if (y.length <= 0) return false;
        struct backmux_lines seam;
        backmux_lines_init(&seam, (uint8_t *)(frame->cells + (size_t)rows * cols), 1, rows);
        int border = -1;
        for (int c = 0; c < cols;) {
            struct strip x = strip_at(x0 + c, cols + 1, w);
            if (x.length <= 0) return false;
            struct backmux_snapshot tile;
            if (!window_tile(m, x.quad, y.quad, &tile, &seam, c ? 1 : -cols)) return false;
            if (tile.rows < rows || tile.cols < cols) {
                free(tile.cells);
                return false;
            }
            int width = x.length < cols - c ? x.length : cols - c;
            int content = width;
            if (width == x.length) border = c + --content;
            for (int j = 0; content && j < y.length && r + j < rows; j++)
                memcpy(frame->cells + (size_t)(r+j) * cols + c, cell_at(&tile, y.start+j, x.start),
                       (size_t)content * sizeof(*frame->cells));
            free(tile.cells);
            c += width;
        }
        if (border >= 0)
            for (int j = 0; j < y.length && r + j < rows; j++) {
                uint32_t ch = backmux_lines_piece(&seam, 0, y.start + j);
                frame->cells[(size_t)(r+j) * cols + border] = border_cell(ch ? ch : ' ');
            }
        r += y.length;
    }
    return true;
}

static double travel_ms(const struct mux *m) {
    int w = mux_view_w(m), h = mux_view_h(m);
    int dx = origin(m->cam_tx, m->tcols + 1, w) - origin(m->cam_fx, m->tcols + 1, w);
    int dy = origin(m->cam_ty, m->arows, h) - origin(m->cam_fy, m->arows, h);
    if (m->glide) {
        const struct pane *p = m->glide;
        dx = p->col - m->glide_col;
        dy = p->row - m->glide_row;
    }
    return fmax(1, motion_travel_ms(dx, dy, m->trows, m->glide != NULL));
}

/* One frame of the slide into the compositor, then chat, the bar and the
 * rest over it. false when there is no slide (or it just ended). */
bool mux_slide_frame(struct mux *m, struct comp_want *want) {
    if (!mux_sliding(m)) return false;
    if (m->edges.count) return mux_edge_frame(m, want);
    if (m->zooming && (!m->glide || mux_base_slot(m, m->glide) < 0 || !m->glide->visible)) {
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
        mux_slide_stop(m);
        return false;
    }
    if (m->zooming) {
        if (m->slide_from.rows != m->trows || m->slide_from.cols != m->tcols) {
            mux_slide_stop(m);
            return false;
        }
        zoom_frame(m, want, motion_ease(t));
        return true;
    }
    if (m->cam && mux_travel_frame(m, motion_ease(t), want)) return true;
    int rows = m->cam || m->arows < m->slide_from.rows ? m->arows : m->slide_from.rows, cols = m->cam ? m->tcols : m->slide_from.cols;
    /* how far the content travels on each axis: half the screen for one
     * place, a whole screen for more */
    int dx = m->slide_dx, dy = m->slide_dy;
    int tx = !dx ? 0 : (dx > 0 ? 1 : -1) * (abs(dx) >= 2 ? cols + 1 : (cols + 1) / 2);
    int ty = !dy ? 0 : (dy > 0 ? 1 : -1) * (abs(dy) >= 2 ? rows : (rows + 1) / 2);
    int sx = (int)(motion_ease(t) * tx + (tx < 0 ? -0.5 : 0.5)), sy = (int)(motion_ease(t) * ty + (ty < 0 ? -0.5 : 0.5));
    struct backmux_snapshot frame = {.rows = (uint16_t)rows, .cols = (uint16_t)cols};
    /* The final byte per row stores the shared border between tiles. */
    frame.cells = malloc((size_t)rows * ((size_t)cols * sizeof(*frame.cells) + 1));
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
    }
    /* the slide: the frame left is at the origin and the frame arrived at
     * is (tx, ty) from it; the screen looks at (sx, sy). Where neither is,
     * the map has nothing to show. */
    for (int r = 0; r < rows && !m->cam; r++)
        for (int c = 0; c < cols; c++) {
            int x = c + sx, y = r + sy;
            struct backmux_cell *out = &frame.cells[(size_t)r * cols + (size_t)c];
            if (x - tx >= 0 && x - tx < cols && y - ty >= 0 && y - ty < rows) *out = *cell_at(&m->slide_to, y - ty, x - tx);
            else if (tx && (x - tx == -1 || x - tx == cols) && y >= ty && y < ty + rows) {
                bool top = y == ty && mux_info_on(m);
                int arm = top ? BACKMUX_LINE_HEAVY : 0;
                *out = border_cell(backmux_line_piece(top ? 0 : BACKMUX_LINE_HEAVY, BACKMUX_LINE_HEAVY,
                                                      tx < 0 ? arm : 0, tx > 0 ? arm : 0));
            } else if (x >= 0 && x < cols && y >= 0 && y < rows) *out = *cell_at(&m->slide_from, y, x);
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
    m->comp->transient = true; /* raster travel tile, unlike an empty workspace */
    comp_blit(m->comp, &frame, 0, 0, rows, cols);
    free(frame.cells);
    want->cursor_visible = false; /* no cursor while the screen moves */
    mux_finish_frame(m, want);
    m->dirty = true; /* the next frame of it */
    return true;
}
