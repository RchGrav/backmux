/* The Window Panel shows nine panes, each with four subquads.
 * Internal window indices identify numbered panes. struct pane holds
 * an attached process or shell. The view rectangle outlines the window.
 * See docs/map-spec.md, section 10. */
#include "mux.h"
#include "backmux/app.h"
#include "mux_agent_color.h"

#define QW 7                     /* a subquad's columns */
#define QH 2                     /* a subquad's rows */
#define WCOLS (2 * (QW + 1))     /* a pane's columns, with one line */
#define WROWS (2 * (QH + 1))     /* a pane's rows, with one line */
#define WIN_W (3 * WCOLS + 1)    /* the Window Panel: 3 panes across and the last line */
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

/* ---- the Window Panel: drawing ---------------------------------------- */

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

/* Use a header when the name fits below it. Otherwise fill the clipped
 * label area with the program color, including the padding. */
static void pane_box(struct mux *m, const struct pane *p, int ty0, int ty1, int tx0, int tx1) {
    if (mux_slot_editing(m)) {
        int slot = mux_base_slot(m, p);
        if (slot < 0) return;
        int r = mux_slot_rank(slot) % 36;
        char pane[] = {(char)('1' + r / 4), 0}, quad[] = {"ABCD"[r % 4], 0};
        int y = ty0 + (ty1 - ty0 - 2) / 2;
        put_centered(m, y, tx0, tx1, pane, &ST_MAP_LINE);
        if (y + 1 < ty1) put_centered(m, y + 1, tx0, tx1, quad, &ST_MAP_LINE);
        return;
    }
    const char *harness = mux_pane_harness(p);
    struct comp_style agent = mux_agent_style(harness, true);
    char label[AGENT_NAME_MAX];
    bm_agent_display_name(harness, BM_SHORT_HARNESS_NAME, label, sizeof(label));
    const char *runs = *harness ? label : p->program;
    int h = ty1 - ty0;
    bool top = runs[0] && (h >= 3 || (h == 2 && mux_text_cols(p->name) <= tx1 - tx0));
    const struct comp_style *st = top ? &ST_BOX : &agent;
    for (int y = ty0; y < ty1; y++) comp_fill(m->comp, body_row(m) + y, body_col(m) + tx0, tx1 - tx0, st);
    if (top) {
        comp_fill(m->comp, body_row(m) + ty0, body_col(m) + tx0, tx1 - tx0, &agent);
        put_centered(m, ty0, tx0, tx1, runs, &agent);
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
            comp_put(m->comp, body_row(m) + y, body_col(m) + x, backmux_lines_piece(l, x, y), &ST_MAP_LINE);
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
    if (mux_slot_number(m) && !mux_slot_editing(m)) {
        const struct bm_layout_slot *base = &m->layouts.zero[mux_view_zone(m)];
        mux_view_fit(m, w, h);
        if (*w > base->w) *w = base->w;
        if (*h > base->h) *h = base->h;
        *x = base->x + *w > MUX_ZONE ? MUX_ZONE - *w : base->x;
        *y = base->y + *h > MUX_ZONE ? MUX_ZONE - *h : base->y;
        return;
    }
    int x1 = -1, y1 = -1;
    *x = m->vx - zx, *y = m->vy - zy, *w = mux_view_w(m), *h = mux_view_h(m);
    if (!mux_is_zoomed(m) || !m->active || !m->active->visible) return;
    int home = mux_base_slot(m, m->active);
    if (home < 0 || mux_slot_rank(home) / 36 != mux_view_zone(m)) return;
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
            const struct pane *p = mux_panel_map(m)[(zy + qy) * MUX_MAP + zx + qx];
            if (!p) continue;
            int y0 = qy * (QH + 1) + 1, x0 = qx * (QW + 1) + 1;
            if (p == m->pn.drag.pane) {
                struct comp_style st = {0, mux_agent_style(mux_pane_harness(p), true).bg, 236};
                quad_block(m, qx, qy, 0x2591, &st);
            } else
                pane_box(m, p, y0, y0 + QH, x0, x0 + QW);
        }
}

/* Drawing and hit testing share the same cells. Even a 1x1 window has
 * nine columns along its top edge, enough for ██━███━██. */
struct grip { int x, y, width, dx, dy; };

static int window_grips(const struct mux *m, struct grip g[5]) {
    if (mux_is_zoomed(m)) return 0;
    int zx, zy, x, y, w, h;
    zone_origin(m, &zx, &zy);
    view_box(m, zx, zy, &x, &y, &w, &h);
    int l = x * (QW + 1), r = l + w * (QW + 1);
    int t = y * (QH + 1), b = t + h * (QH + 1);
    g[0] = (struct grip){l, t, 2, -1, -1};
    g[1] = (struct grip){r - 1, t, 2, 1, -1};
    g[2] = (struct grip){l, b, 2, -1, 1};
    g[3] = (struct grip){r - 1, b, 2, 1, 1};
    g[4] = (struct grip){(l + r) / 2 - 1, t, 3, 0, 0};
    return 5;
}

/* Keep the split control on the pane's top border, clear of the grips. */
static int split_col(const struct mux *m, int w) {
    struct grip g[5];
    int n = window_grips(m, g), start = (w % 3) * WCOLS, y = (w / 3) * WROWS;
    for (int x = start + 2; x + 3 <= start + WCOLS; x++) {
        int i = 0;
        while (i < n && (g[i].y != y || x + 3 < g[i].x || x > g[i].x + g[i].width)) i++;
        if (i == n) return x;
    }
    return start + 2;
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
        struct pane *p = mux_panel_map(m)[home];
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
        pane_box(m, p, ty0, ty1, tx0, tx1);
    }
    /* the pane cut (mux_map_keys.c): halftone blocks on its home, in its colors */
    struct pane *cut = mux_windows_panel_cut(m);
    int cs = mux_panel_slot(m, cut);
    if (cut && !dragging && mux_slot_rank(cs) / 36 == mux_view_zone(m)) {
        struct comp_style st = {0, mux_agent_style(mux_pane_harness(cut), true).bg, 236};
        quad_block(m, cs % MUX_MAP - zx, cs / MUX_MAP - zy, 0x2592, &st);
    }
    draw_lines(m, &l, true);
    struct grip g[5];
    int count = window_grips(m, g);
    for (int i = 0; i < count; i++)
        for (int j = 0; j < g[i].width; j++)
            comp_put(m->comp, r0 + g[i].y, c0 + g[i].x + j, 0x2588, &ST_MAP_LINE);
    int sel = mux_panel_selection(m);
    if (!dragging && sel >= 0 && mux_slot_rank(sel) / 36 == mux_view_zone(m)) {
        int cy = r0 + (sel / MUX_MAP - zy) * (QH + 1) + 1;
        int cx = c0 + (sel % MUX_MAP - zx) * (QW + 1) + 1;
        for (int j = 0; j < QH; j++) comp_restyle(m->comp, cy + j, cx, QW, &ST_SEL, true);
    }
    /* each window that its H or V divides: its [|] or [-] on its top border */
    for (int w = 0; w < MUX_MAX_WINDOWS; w++) {
        int id = mux_view_zone(m) * 9 + w;
        if (!mux_panel_hv_matters(m, id)) continue;
        mux_put(m, r0 + (w / 3) * WROWS, c0 + split_col(m, w), 3, mux_panel_wide(m)[id] ? "[-]" : "[|]", &ST_MAP_LINE);
    }
    if (ty >= 0 && m->pn.drag.pane) { /* the pane carried, a block with its name, where it would land */
        pane_box(m, m->pn.drag.pane, ty, ty + trows, tx, tx + tcols);
    } else if (ty >= 0) { /* a window carried: the window it would land on */
        for (int y = 0; y < trows; y++) comp_fill(m->comp, r0 + ty + y, c0 + tx, tcols, &ST_MAP_DROP);
    }
}

/* ---- keys and the pointer ------------------------------------------------ */

static void drop_on_quad(struct mux *m, int q) {
    if (mux_slot_editing(m)) {
        int from = m->pn.drag.pane ? mux_display_slot(m, m->pn.drag.pane) : mux_rank_slot(m->pn.drag.win * 4);
        mux_slot_swap(m, from, q, !m->pn.drag.pane);
    } else if (m->pn.drag.pane) (void)mux_base_send(m, m->pn.drag.pane, q);
    else mux_windows_swap(m, m->pn.drag.win, mux_slot_window(q));
    mux_move_layout(m);
    mux_focus_in_view(m);
}

static bool over_zone_map(const struct mux *m, int row, int col) {
    for (int i = 0; mux_bar_on(m) && row == m->trows - 1 && i < m->nhits; i++)
        if (m->hits[i].act == BA_ZONEMAP && col >= m->hits[i].x0 && col < m->hits[i].x1) return true;
    return false;
}

/* A press on the panel's body: a [|] or [-] changes its window, a top
 * border picks up the window. A click selects the quad without panning. */
static void windows_press(struct mux *m, int row, int col) {
    int y = row - body_row(m), x = col - body_col(m), zx, zy;
    int zone = zone_origin(m, &zx, &zy);
    if (y < 0 || x < 0 || y >= WIN_H || x >= WIN_W) return;
    int w = (y / WROWS < 3 ? y / WROWS : 2) * 3 + (x / WCOLS < 3 ? x / WCOLS : 2);
    int id = zone * 9 + w, wx = split_col(m, w);
    bool top = y % WROWS == 0 && y < WIN_H - 1;
    if (top && mux_panel_hv_matters(m, id) && x >= wx && x < wx + 3) {
        if (mux_slot_number(m) && !mux_slot_editing(m)) {
            m->wide[id] = !m->wide[id];
            mux_move_layout(m);
        } else mux_change_edges(m, id);
        return;
    }
    int q = quad_at(m, y, x);
    struct pane *p = top ? NULL : mux_view_place(m, q % MUX_MAP, q / MUX_MAP);
    m->pn.cx = q % MUX_MAP - zx;
    m->pn.cy = q / MUX_MAP - zy;
    if (!p && !(top && mux_window_residents(mux_panel_map(m), id))) return;
    m->pn.hover = 0;
    m->pn.drag.on = true;
    m->pn.drag.moved = false;
    m->pn.drag.pane = p;
    m->pn.drag.win = id;
    m->pn.drag.row = row, m->pn.drag.col = col;
}

/* The pointer is inside Terminal zones, and the Window Panel is not
 * drawn over it there: a drag goes on in Terminal zones. */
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

static int bounded(int value, int lo, int hi) {
    return value < lo ? lo : value > hi ? hi : value;
}

static bool handle_mouse(struct mux *m, bool press, bool motion, bool release, int y, int x) {
    int zx, zy;
    zone_origin(m, &zx, &zy);
    int bx, by, bw, bh;
    view_box(m, zx, zy, &bx, &by, &bw, &bh);
    if (press) {
        struct grip g[5];
        int count = window_grips(m, g);
        for (int i = 0; i < count; i++) {
            if (y != g[i].y || x < g[i].x || x >= g[i].x + g[i].width) continue;
            mux_panel_use_base(m);
            m->pn.edge_x = g[i].dx;
            m->pn.edge_y = g[i].dy;
            m->pn.grip_x = x - (bx + (g[i].dx > 0 ? bw : 0)) * (QW + 1);
            m->pn.grip_y = y - (by + (g[i].dy > 0 ? bh : 0)) * (QH + 1);
            return m->pn.handle = true;
        }
        return false;
    }
    if (!m->pn.handle) return false;
    if (release) {
        m->pn.handle = false;
        return true;
    }
    if (!motion) return true;
    int nx = (x - m->pn.grip_x + (QW + 1) / 2) / (QW + 1);
    int ny = (y - m->pn.grip_y + (QH + 1) / 2) / (QH + 1);
    if (!m->pn.edge_x) {
        nx = bounded(nx, 0, MUX_ZONE - bw);
        ny = bounded(ny, 0, MUX_ZONE - bh);
        if (nx != bx || ny != by) {
            mux_view_to(m, zx + nx, zy + ny);
            mux_focus_in_view(m);
        }
    } else {
        bool left = m->pn.edge_x < 0, top = m->pn.edge_y < 0;
        int w = left ? bounded(bx + bw - nx, 1, bx + bw) : bounded(nx - bx, 1, MUX_ZONE - bx);
        int h = top ? bounded(by + bh - ny, 1, by + bh) : bounded(ny - by, 1, MUX_ZONE - by);
        mux_view_resize_corner(m, w, h, left, top);
    }
    return true;
}

void mux_windows_panel_mouse(struct mux *m, int b, int row, int col, bool release) {
    bool motion = (b & 32) != 0, wheel = (b & 64) != 0;
    if (wheel || (mux_slot_editing(m) && (b & 3) == 2)) return;
    if (handle_mouse(m, !motion && !release && (b & 3) == 0, motion, release, row - body_row(m), col - body_col(m))) return;
    if (!motion && !release && (b & 3) == 2 && !m->pn.drag.on) { /* right-click: pane or empty-window menu */
        int y = row - body_row(m), x = col - body_col(m), zx, zy;
        int zone = zone_origin(m, &zx, &zy);
        m->pn.held = PANEL_NONE; /* the menu takes the release */
        struct pane *p = pane_at(m, row, col);
        if (p) {
            int slot = mux_base_slot(m, p);
            int free_slot = slot >= 0 ? mux_free_in_pane(m, mux_slot_window(slot)) : -1;
            mux_pane_menu_open_pane(m, p, free_slot, row, col);
        } else if (y >= 0 && x >= 0 && y < WIN_H && x < WIN_W) {
            int wi = (y / WROWS < 3 ? y / WROWS : 2) * 3 + (x / WCOLS < 3 ? x / WCOLS : 2);
            int free_slot = mux_free_in_pane(m, zone * 9 + wi);
            mux_pane_menu_open_slot(m, wi + 1, free_slot, row, col);
        }
        return;
    }
    if (!m->pn.drag.on) {
        if (!motion && !release) windows_press(m, row, col);
        return;
    }
    if (motion) {
        m->pn.drag.moved = m->pn.drag.moved || row != m->pn.drag.row || col != m->pn.drag.col;
        m->pn.drag.row = row, m->pn.drag.col = col;
        if (!mux_slot_editing(m) && (over_zone_map(m, row, col) || over_zone_panel(m, row, col))) {
            if (m->pn.top != PANEL_ZONES) mux_panel_open(m, PANEL_ZONES);
            mux_zone_drag(m, row, col, false);
        } else {
            m->pn.hover = 0;
        }
        return;
    }
    if (!release) return;
    if (!mux_slot_editing(m) && over_zone_panel(m, row, col)) {
        mux_zone_drag(m, row, col, true);
        m->pn.drag.on = false;
        return;
    }
    m->pn.hover = 0;
    m->pn.drag.on = false;
    int y = row - body_row(m), x = col - body_col(m);
    if (!m->pn.drag.moved) {
        if (!mux_slot_editing(m) && m->pn.drag.pane && bm_zoom_panel_click(m->zoom_peek, m->pn.drag.pane->id, m->now))
            mux_zoom_pane(m, m->pn.drag.pane);
        return;
    }
    if (y >= 0 && x >= 0 && y < WIN_H && x < WIN_W) drop_on_quad(m, quad_at(m, y, x));
}
