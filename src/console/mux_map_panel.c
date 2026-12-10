/* console/mux_map_panel.c - the windows panel, a floating window opened
 * from the left braille map on the bar (mux_panels.c; docs/map-spec.md,
 * section 10).
 *
 * The panel draws the zone in view as the screen shows it: its 3 by 3 windows,
 * each 2 by 2 quads of 2 rows by 7 columns, with a line wherever two panes
 * or two windows meet, and the view in heavy lines (while zoomed, the
 * zoomed pane). A window whose H or V
 * decides how it is divided has its [|] or [-] on its top border (a click
 * changes it). A click on a pane shows its window and makes it the active
 * pane; a click on an empty window shows that window. A pane dragged onto
 * a quad moves there, trading places with a pane already there; a window
 * dragged by its top border onto another window trades places with it.
 * Dragged into the terminal panel, or onto the zone map on the bar (which
 * opens the terminal panel), the pane or window goes on to the terminal panel's
 * magnifier (mux_zone_panel.c), which sends it to a quad of any zone. The
 * view's lower-right corner is a handle (◢) that sets the view's size, and
 * the keys' cursor and cut pane (mux_map_keys.c) are drawn here. */
#include "mux.h"
#include "mux_agent_color.h"

#define QW 7                     /* a quad's columns */
#define QH 2                     /* a quad's rows */
#define WCOLS (2 * (QW + 1))     /* a window's columns, with one line */
#define WROWS (2 * (QH + 1))     /* a window's rows, with one line */
#define WIN_W (3 * WCOLS + 1)    /* the windows panel: 3 windows across and the last line */
#define WIN_H (3 * WROWS + 1)
_Static_assert(WIN_W == WINDOWS_PANEL_W && WIN_H == WINDOWS_PANEL_H, "mux_panel.h gives the panel's size");

static int zone_origin(const struct mux *m, int *zx, int *zy) {
    int zone = mux_view_zone(m);
    *zx = (zone % 3) * MUX_ZONE, *zy = (zone / 3) * MUX_ZONE;
    return zone;
}

static int body_row(const struct mux *m) {
    return mux_panel_body_row(m, PANEL_WINDOWS);
}

static int body_col(const struct mux *m) {
    return mux_panel_body_col(m, PANEL_WINDOWS);
}

/* ---- the windows panel: drawing ---------------------------------------- */

/* A pane's name in a box rows by cols: a generated name's two words one
 * over the other when it does not fit. */
static void name_lines(const struct pane *p, int rows, int cols, char out[2][ALIAS_MAX_LEN + 1], int *n) {
    const char *name = p->name, *cut = strchr(name, '_');
    *n = 0;
    if (mux_text_cols(name) <= cols || !cut || rows < 2) {
        snprintf(out[(*n)++], ALIAS_MAX_LEN + 1, "%s", name);
        return;
    }
    snprintf(out[(*n)++], ALIAS_MAX_LEN + 1, "%.*s", (int)(cut - name), name);
    snprintf(out[(*n)++], ALIAS_MAX_LEN + 1, "%s", cut + 1);
}

/* Text cut to cols, with ... when cut. */
static void put_cut(struct mux *m, int row, int col, int cols, const char *t, const struct comp_style *st) {
    if (mux_text_cols(t) <= cols) {
        mux_put(m, row, col, cols, t, st);
        return;
    }
    mux_put(m, row, col, cols - 1, t, st);
    mux_put(m, row, col + cols - 1, 1, "\xe2\x80\xa6", st);
}

/* A line of text centered in the panel's columns tx0..tx1 at row y. */
static void put_centered(struct mux *m, int y, int tx0, int tx1, const char *t, const struct comp_style *st) {
    int w = tx1 - tx0, len = mux_text_cols(t);
    put_cut(m, body_row(m) + y, body_col(m) + (len < w ? tx0 + (w - len) / 2 : tx0), len < w ? len : w, t, st);
}

/* A pane's box: rows by cols from (y0, x0), its text in the part ty0..ty1,
 * tx0..tx1. What it runs goes on the top line (an agent harness as a
 * strip in its selected style, a program as text), then, with 3 rows or
 * more, an empty line, then the name; with 2 rows, only when the name fits
 * on one line. Otherwise the name alone, and an agent's whole box in its
 * selected style. The box is in the panel's gray, or green
 * for the active pane. */
static void pane_box(struct mux *m, const struct pane *p, int y0, int rows, int x0, int cols, int ty0, int ty1,
                     int tx0, int tx1, bool active) {
    struct comp_style base = active ? ST_SEL : ST_BOX;
    struct comp_style agent = mux_agent_style(p->agent, true);
    const char *runs = p->agent[0] ? p->agent : p->program;
    int h = ty1 - ty0;
    bool top = runs[0] && (h >= 3 || (h == 2 && mux_text_cols(p->name) <= tx1 - tx0));
    const struct comp_style *st = p->agent[0] && !top ? &agent : &base;
    for (int y = 0; y < rows; y++) comp_fill(m->comp, body_row(m) + y0 + y, body_col(m) + x0, cols, st);
    if (top) {
        if (p->agent[0]) comp_fill(m->comp, body_row(m) + ty0, body_col(m) + tx0, tx1 - tx0, &agent);
        put_centered(m, ty0, tx0, tx1, runs, p->agent[0] ? &agent : &base);
        ty0 += h >= 3 ? 2 : 1;
    }
    char lines[2][ALIAS_MAX_LEN + 1];
    int n;
    name_lines(p, ty1 - ty0, tx1 - tx0, lines, &n);
    int at = top || n >= ty1 - ty0 ? ty0 : ty0 + (ty1 - ty0 - n) / 2;
    for (int i = 0; i < n && at + i < ty1; i++) put_centered(m, at + i, tx0, tx1, lines[i], st);
}

/* The quad of the zone in view at panel cell (y, x); a line cell counts as
 * the quad right of or below it. */
static int quad_at(const struct mux *m, int y, int x) {
    int zx, zy, qx = x / (QW + 1), qy = y / (QH + 1);
    zone_origin(m, &zx, &zy);
    if (qx > 5) qx = 5;
    if (qy > 5) qy = 5;
    return (zy + qy) * MUX_MAP + zx + qx;
}

/* The panel's lines (src/screen/lines.c): with view, the cells on the
 * view's heavy lines, else the others. Why two passes: the view's lines can
 * cross a pane that spans two quads, and are drawn over its fill so the
 * view stays one closed box. */
static void draw_lines(struct mux *m, const struct backmux_lines *l, bool view) {
    for (int y = 0; y < WIN_H; y++)
        for (int x = 0; x < WIN_W; x++) {
            int w = backmux_lines_weight(l, x, y);
            if (!w || (w == BACKMUX_LINE_HEAVY) != view) continue;
            comp_put(m->comp, body_row(m) + y, body_col(m) + x, backmux_lines_piece(l, x, y), view ? &ST_MAP_VIEW : &ST_MAP_LINE);
        }
}

/* The part of a pane's cells a to b (exclusive) inside the view's heavy
 * lines at lo and hi, along one axis; false when there is none. */
static bool in_view(int a, int b, int lo, int hi, int *s, int *e) {
    *s = a > lo ? a : lo + 1, *e = b < hi ? b : hi;
    return *s < *e;
}

/* The part of the zone the screen shows, in quads from the zone's top
 * left: the view, or while zoomed the zoomed pane's quads. */
static void view_box(const struct mux *m, int zx, int zy, int *x, int *y, int *w, int *h) {
    int x1 = -1, y1 = -1;
    *x = m->vx - zx, *y = m->vy - zy, *w = mux_view_w(m), *h = mux_view_h(m);
    if (!m->zoom || !m->active || !m->active->visible) return;
    int x0 = MUX_ZONE, y0 = MUX_ZONE;
    for (int qy = 0; qy < MUX_ZONE; qy++)
        for (int qx = 0; qx < MUX_ZONE; qx++)
            if (mux_view_place(m, zx + qx, zy + qy) == m->active) {
                x0 = qx < x0 ? qx : x0, y0 = qy < y0 ? qy : y0;
                x1 = qx > x1 ? qx : x1, y1 = qy > y1 ? qy : y1;
            }
    if (x1 >= 0) *x = x0, *y = y0, *w = x1 - x0 + 1, *h = y1 - y0 + 1;
}

/* A block on quad (qx, qy) of the zone in view, in panel cells. */
static void quad_block(struct mux *m, int qx, int qy, uint32_t cp, const struct comp_style *st) {
    for (int y = 0; y < QH; y++)
        for (int x = 0; x < QW; x++)
            comp_put(m->comp, body_row(m) + qy * (QH + 1) + 1 + y, body_col(m) + qx * (QW + 1) + 1 + x, cp, st);
}

/* While a drag goes on: each pane on its home quad, the quad it is placed
 * at, with its name; the pane carried shaded there, in its color. */
static void draw_homes(struct mux *m, int zx, int zy) {
    for (int qy = 0; qy < 6; qy++)
        for (int qx = 0; qx < 6; qx++) {
            const struct pane *p = m->base[(zy + qy) * MUX_MAP + zx + qx];
            if (!p) continue;
            int y0 = qy * (QH + 1) + 1, x0 = qx * (QW + 1) + 1;
            if (p == m->pn.drag.pane) {
                struct comp_style st = {0, mux_agent_style(p->agent, true).bg, 236};
                quad_block(m, qx, qy, 0x2591, &st);
            } else
                pane_box(m, p, y0, QH, x0, QW, y0, y0 + QH, x0, x0 + QW, false);
        }
}

void mux_windows_panel_draw(struct mux *m) {
    int zx, zy, r0 = body_row(m), c0 = body_col(m);
    zone_origin(m, &zx, &zy);
    bool dragging = m->pn.drag.on && m->pn.drag.moved;
    uint8_t cells[WIN_H * WIN_W];
    struct backmux_lines l;
    backmux_lines_init(&l, cells, WIN_W, WIN_H);
    for (int y = 0; y < WIN_H; y++) comp_fill(m->comp, r0 + y, c0, WIN_W, &ST_BOX);
    for (int i = 0; i <= 3; i++) { /* window borders */
        backmux_lines_hline(&l, i * WROWS, 0, WIN_W - 1, BACKMUX_LINE_LIGHT);
        backmux_lines_vline(&l, i * WCOLS, 0, WIN_H - 1, BACKMUX_LINE_LIGHT);
    }
    /* inside a window with panes: a line where two panes meet (not while a
     * drag shows dragging, one block to a quad) */
    for (int qy = 0; qy < 6 && !dragging; qy++)
        for (int qx = 0; qx < 6; qx++) {
            struct pane *a = mux_view_place(m, zx + qx, zy + qy);
            if (!a) continue;
            if (qx % 2 == 0 && a != mux_view_place(m, zx + qx + 1, zy + qy))
                backmux_lines_vline(&l, (qx + 1) * (QW + 1), qy * (QH + 1), (qy + 1) * (QH + 1), BACKMUX_LINE_LIGHT);
            if (qy % 2 == 0 && a != mux_view_place(m, zx + qx, zy + qy + 1))
                backmux_lines_hline(&l, (qy + 1) * (QH + 1), qx * (QW + 1), (qx + 1) * (QW + 1), BACKMUX_LINE_LIGHT);
        }
    /* the screen's part, in heavy lines: the view, or the zoomed pane */
    int bx, by, bw, bh;
    view_box(m, zx, zy, &bx, &by, &bw, &bh);
    backmux_lines_rect(&l, bx * (QW + 1), by * (QH + 1), bw * (QW + 1) + 1, bh * (QH + 1) + 1, BACKMUX_LINE_HEAVY);
    draw_lines(m, &l, false);
    /* a drag over the panel: the quads it would land in */
    int dy = m->pn.drag.row - r0, dx = m->pn.drag.col - c0, ty = -1, tx = -1, tcols = 0, trows = 0;
    if (dragging && dy >= 0 && dy < WIN_H && dx >= 0 && dx < WIN_W) {
        int q = quad_at(m, dy, dx), qx = q % MUX_MAP - zx, qy = q / MUX_MAP - zy;
        bool whole = !m->pn.drag.pane;
        tx = (whole ? qx & ~1 : qx) * (QW + 1) + 1, ty = (whole ? qy & ~1 : qy) * (QH + 1) + 1;
        tcols = whole ? 2 * QW + 1 : QW, trows = whole ? 2 * QH + 1 : QH;
    }
    if (dragging) draw_homes(m, zx, zy);
    /* each pane's box (pane_box), its text in the part inside the view's
     * box (in_view) */
    int lx = bx * (QW + 1), ly = by * (QH + 1);
    for (int r = mux_view_zone(m) * 36; r < mux_view_zone(m) * 36 + 36 && !dragging; r++) {
        int home = mux_rank_slot(r);
        struct pane *p = m->base[home];
        if (!p) continue;
        int qx0 = 6, qy0 = 6, qx1 = -1, qy1 = -1;
        for (int qy = 0; qy < 6; qy++)
            for (int qx = 0; qx < 6; qx++)
                if (mux_view_place(m, zx + qx, zy + qy) == p) {
                    if (qx < qx0) qx0 = qx;
                    if (qy < qy0) qy0 = qy;
                    if (qx > qx1) qx1 = qx;
                    if (qy > qy1) qy1 = qy;
                }
        int y0 = qy0 * (QH + 1) + 1, x0 = qx0 * (QW + 1) + 1;
        int rows = (qy1 + 1) * (QH + 1) - y0, cols = (qx1 + 1) * (QW + 1) - x0;
        int tx0, tx1, ty0, ty1;
        /* a pane the view's box crosses: its text inside the box, where
         * the box's lines do not cover a letter; any other: its whole box */
        bool in = in_view(x0, x0 + cols, lx, lx + bw * (QW + 1), &tx0, &tx1);
        if (!(in_view(y0, y0 + rows, ly, ly + bh * (QH + 1), &ty0, &ty1) && in))
            tx0 = x0, tx1 = x0 + cols, ty0 = y0, ty1 = y0 + rows;
        pane_box(m, p, y0, rows, x0, cols, ty0, ty1, tx0, tx1, p == m->active && !dragging);
    }
    /* the pane cut (mux_map_keys.c): halftone blocks on its home, in its colors */
    struct pane *cut = mux_windows_panel_cut(m);
    int cs = mux_base_slot(m, cut);
    if (cut && !dragging && mux_slot_rank(cs) / 36 == mux_view_zone(m)) {
        struct comp_style st = {0, mux_agent_style(cut->agent, true).bg, 236};
        quad_block(m, cs % MUX_MAP - zx, cs / MUX_MAP - zy, 0x2592, &st);
    }
    /* the view last: a pane's fill or name never covers it; its corner
     * handle in place of the bottom-right corner, but while zoomed */
    draw_lines(m, &l, true);
    if (!m->zoom) comp_put(m->comp, r0 + (by + bh) * (QH + 1), c0 + (bx + bw) * (QW + 1), 0x25e2, &ST_MAP_VIEW);
    /* the cursor: corners inside its quad, on blank cells only and in the
     * colors under them, so a pane's name and color stay whole */
    if (m->pn.keys == PANEL_WINDOWS && !dragging) {
        int cy = r0 + m->pn.cy * (QH + 1) + 1, cx = c0 + m->pn.cx * (QW + 1) + 1;
        comp_mark_blank(m->comp, cy, cx, 0x250c, BACKMUX_ATTR_BOLD);
        comp_mark_blank(m->comp, cy, cx + QW - 1, 0x2510, BACKMUX_ATTR_BOLD);
        comp_mark_blank(m->comp, cy + QH - 1, cx, 0x2514, BACKMUX_ATTR_BOLD);
        comp_mark_blank(m->comp, cy + QH - 1, cx + QW - 1, 0x2518, BACKMUX_ATTR_BOLD);
    }
    /* each window that its H or V divides: its [|] or [-] on its top border */
    for (int w = 0; w < MUX_MAX_WINDOWS; w++) {
        int id = mux_view_zone(m) * 9 + w;
        if (!mux_window_hv_matters(m, id)) continue;
        mux_put(m, r0 + (w / 3) * WROWS, c0 + (w % 3) * WCOLS + 2, 3, m->wide[id] ? "[-]" : "[|]", &ST_MAP_VIEW);
    }
    if (ty >= 0 && m->pn.drag.pane) { /* the pane carried, a block with its name, where it would land */
        pane_box(m, m->pn.drag.pane, ty, trows, tx, tcols, ty, ty + trows, tx, tx + tcols, false);
    } else if (ty >= 0) { /* a window carried: the window it would land on */
        for (int y = 0; y < trows; y++) comp_fill(m->comp, r0 + ty + y, c0 + tx, tcols, &ST_MAP_DROP);
    }
}

/* ---- keys and the pointer ------------------------------------------------ */

/* Window w (0-8) of the zone in view on screen, its first pane active. */
static void show_window(struct mux *m, int w) {
    if (mux_window_count(m, w) == 0) {
        mux_notice(m, "window %d is empty", mux_window_key(w));
        return;
    }
    mux_align(m, w);
    mux_focus_in_view(m);
}

static void drop_on_quad(struct mux *m, int q) {
    if (m->pn.drag.pane) (void)mux_base_send(m, m->pn.drag.pane, q);
    else mux_windows_swap(m, m->pn.drag.win, mux_slot_window(q));
    mux_relayout(m);
    mux_focus_in_view(m);
}

static bool over_zone_map(const struct mux *m, int row, int col) {
    for (int i = 0; mux_bar_on(m) && row == m->trows - 1 && i < m->nhits; i++)
        if (m->hits[i].act == BA_ZONEMAP && col >= m->hits[i].x0 && col < m->hits[i].x1) return true;
    return false;
}

/* A press on the panel's body: a [|] or [-] changes its window, a top
 * border picks up the window, a pane picks up the pane, and an empty
 * window is shown at once. */
static void windows_press(struct mux *m, int row, int col) {
    int y = row - body_row(m), x = col - body_col(m), zx, zy;
    int zone = zone_origin(m, &zx, &zy);
    if (y < 0 || x < 0 || y >= WIN_H || x >= WIN_W) return;
    int w = (y / WROWS < 3 ? y / WROWS : 2) * 3 + (x / WCOLS < 3 ? x / WCOLS : 2);
    int id = zone * 9 + w, wx = (w % 3) * WCOLS;
    bool top = y % WROWS == 0 && y < WIN_H - 1;
    if (top && mux_window_hv_matters(m, id) && x >= wx + 2 && x < wx + 5) {
        m->wide[id] = !m->wide[id];
        mux_relayout(m);
        return;
    }
    int q = quad_at(m, y, x);
    struct pane *p = top ? NULL : mux_view_place(m, q % MUX_MAP, q / MUX_MAP);
    if (!p && !(top && mux_window_residents(m->base, id))) { /* an empty window: shown, though nothing is in it */
        mux_align(m, w);
        mux_focus_in_view(m);
        return;
    }
    m->pn.drag.on = true;
    m->pn.drag.moved = false;
    m->pn.drag.pane = p;
    m->pn.drag.win = id;
    m->pn.drag.row = row, m->pn.drag.col = col;
}

/* The pointer is in the terminal panel's body, and the windows panel is not
 * drawn over it there: a drag goes on in the terminal panel. */
static bool over_zone_panel(const struct mux *m, int row, int col) {
    if (float_part_at(&m->pn.f[PANEL_ZONES], row, col) != FP_BODY) return false;
    return m->pn.top == PANEL_ZONES || float_part_at(&m->pn.f[PANEL_WINDOWS], row, col) == FP_NONE;
}

/* The pane drawn at a cell of the panel, NULL on a window's top border or
 * off the body. */
static struct pane *pane_at(struct mux *m, int row, int col) {
    int y = row - body_row(m), x = col - body_col(m);
    if (y < 0 || x < 0 || y >= WIN_H || x >= WIN_W || (y % WROWS == 0 && y < WIN_H - 1)) return NULL;
    int q = quad_at(m, y, x);
    return mux_view_place(m, q % MUX_MAP, q / MUX_MAP);
}

/* The view's corner handle at panel cell (y, x): a press there holds it,
 * and the view's bottom-right corner follows the pointer to the nearest
 * quad boundary, the top-left corner staying. True when the event was the
 * handle's. */
static bool handle_mouse(struct mux *m, bool press, bool motion, bool release, int y, int x) {
    int zx, zy, bx, by, bw, bh;
    zone_origin(m, &zx, &zy);
    view_box(m, zx, zy, &bx, &by, &bw, &bh);
    if (press && !m->zoom && y == (by + bh) * (QH + 1) && x == (bx + bw) * (QW + 1)) return m->pn.handle = true;
    if (!m->pn.handle) return false;
    if (release) {
        m->pn.handle = false;
        return true;
    }
    if (!motion) return true;
    int w = (x + (QW + 1) / 2) / (QW + 1) - bx, h = (y + (QH + 1) / 2) / (QH + 1) - by;
    w = w < 1 ? 1 : w > MUX_ZONE - bx ? MUX_ZONE - bx : w;
    h = h < 1 ? 1 : h > MUX_ZONE - by ? MUX_ZONE - by : h;
    mux_view_size_set(m, w, h);
    return true;
}

void mux_windows_panel_mouse(struct mux *m, int b, int row, int col, bool release) {
    bool motion = (b & 32) != 0, wheel = (b & 64) != 0;
    if (wheel) return;
    if (handle_mouse(m, !motion && !release && (b & 3) == 0, motion, release, row - body_row(m), col - body_col(m))) return;
    if (!motion && !release && (b & 3) == 2 && !m->pn.drag.on) { /* a right click on a pane: its menu */
        struct pane *p = pane_at(m, row, col);
        m->pn.held = PANEL_NONE; /* the menu takes the release */
        if (p) mux_pane_menu_open(m, p, row, col);
        return;
    }
    if (!m->pn.drag.on) {
        if (!motion && !release) windows_press(m, row, col);
        return;
    }
    if (motion) {
        m->pn.drag.moved = m->pn.drag.moved || row != m->pn.drag.row || col != m->pn.drag.col;
        m->pn.drag.row = row, m->pn.drag.col = col;
        if (over_zone_map(m, row, col) || over_zone_panel(m, row, col)) {
            /* the terminal panel, opened if need be, carries it on in its
             * magnifier, the button still held */
            mux_panel_open(m, PANEL_ZONES);
            m->pn.drag.on = false;
            m->pn.held = PANEL_ZONES;
            mux_magnifier_carry(m, m->pn.drag.pane, m->pn.drag.pane ? -1 : m->pn.drag.win);
            mux_zone_panel_mouse(m, b, row, col, false);
        }
        return;
    }
    if (!release) return;
    m->pn.drag.on = false;
    int y = row - body_row(m), x = col - body_col(m);
    if (!m->pn.drag.moved) { /* a click: show the window, with the pane clicked active */
        struct pane *p = m->pn.drag.pane;
        show_window(m, m->pn.drag.win % 9);
        if (p) mux_set_focus(m, p);
        return;
    }
    if (y >= 0 && x >= 0 && y < WIN_H && x < WIN_W) drop_on_quad(m, quad_at(m, y, x));
}
