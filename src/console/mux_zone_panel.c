/* console/mux_zone_panel.c - the terminal panel, a floating window opened
 * from the right braille map on the bar or with the prefix then T
 * (mux_panels.c; docs/map-spec.md, section 10), and its magnifier. Each
 * zone it shows is owned by a terminal, so the panel is named for them.
 *
 * The panel draws the 9 zones, 3 by 3, between light lines, with the zone
 * on screen in heavy lines. A zone is 6 columns by 3 rows: a column per
 * quad across, a row per window down, each cell's top half and bottom half
 * its two quads. The quads are drawn as the screen arranges them, as on the
 * windows panel: a pane's home light gray, the active pane's green, a free
 * quad dark, and the 4 quads on screen a shade lighter. A click on a
 * zone's window shows that window, empty or not. Arrows go to the zone
 * beside, and 1-9 to that zone and back to the windows panel.
 *
 * The magnifier is out only while it carries a pane or window dragged from
 * the windows panel. It shows one window's four quads, A B over C D, each
 * 2 cells by 1, side by side inside heavy lines. While the button is held
 * it follows the pointer, which is on the D quad's left cell, and shows the
 * window under it. Let go over it and it stays; let go off it and the drag
 * ends. A click on a free quad then moves the terminal there: the left
 * button moves it, the right button moves it and the screen follows. Then
 * the magnifier goes away. A free quad flashes while the pointer is on it,
 * and a click on a taken one does nothing. Moving off the magnifier with
 * no button held puts it away, the terminal where it was; a press on it
 * and a drag carry it on.
 *
 * A window goes only to an empty window. The magnifier shows homes, which
 * are what it moves.
 *
 * The magnifier's lines join the panel's where they cross (src/screen/
 * lines.c), so it reads as part of the panel. It can reach 2 columns past
 * the panel's left side, 1 past its right side, and up over its title
 * bar. */
#include "mux.h"

#define ZW 6                   /* a zone's columns: one per quad across */
#define ZH 3                   /* a zone's rows: one per window down */
#define ZP_W (3 * (ZW + 1) + 1) /* the panel: 3 zones across and the last line */
#define ZP_H (3 * (ZH + 1) + 1)
_Static_assert(ZP_W == ZONE_PANEL_W && ZP_H == ZONE_PANEL_H, "mux_panel.h gives the panel's size");
#define MG 2                   /* the line grid's margin around the panel: room for the magnifier */
#define CV_W (ZP_W + 2 * MG)
#define CV_H (ZP_H + 2 * MG)
#define FLASH_MS 250           /* a free quad under the pointer: on and off this long */

/* A quad's color (256-color palette): free, free on screen, a home, a home
 * on screen, the active pane's home. */
enum { Q_FREE = 236, Q_FREE_SEEN = 239, Q_HOME = 250, Q_HOME_SEEN = 255, Q_ACTIVE = 150 };

static int body_row(const struct mux *m) {
    return mux_panel_body_row(m, PANEL_ZONES);
}

static int body_col(const struct mux *m) {
    return mux_panel_body_col(m, PANEL_ZONES);
}

/* The window (zone * 9 + window) at body cell (y, x); -1 on a line or off
 * the zones. */
static int window_at(int y, int x) {
    if (x <= 0 || y <= 0 || x >= ZP_W - 1 || y >= ZP_H - 1 || x % (ZW + 1) == 0 || y % (ZH + 1) == 0) return -1;
    int zone = (y / (ZH + 1)) * 3 + x / (ZW + 1);
    return zone * 9 + ((y - 1) % (ZH + 1)) * 3 + ((x - 1) % (ZW + 1)) / 2;
}

/* The magnifier: 6 cells by 4 with its lines, the pointer cell (its row,
 * col) the second row from the bottom and the fourth column. */
bool mux_magnifier_covers(const struct mux *m, int row, int col) {
    int dy = row - (body_row(m) + m->pn.mag.row), dx = col - (body_col(m) + m->pn.mag.col);
    return m->pn.mag.on && dy >= -2 && dy <= 1 && dx >= -3 && dx <= 2;
}

/* The magnifier's quad at a screen cell, 0-3 for A B C D; -1 for none. */
static int box_at(const struct mux *m, int row, int col) {
    int dy = row - (body_row(m) + m->pn.mag.row), dx = col - (body_col(m) + m->pn.mag.col);
    if (!m->pn.mag.on || dy < -1 || dy > 0 || dx < -2 || dx > 1) return -1;
    return (dy == 0 ? 2 : 0) + (dx >= 0 ? 1 : 0);
}

/* Whether the terminal can go to quad q of the window the magnifier shows. */
static bool droppable(const struct mux *m, int q) {
    if (q < 0) return false;
    if (m->pn.mag.pane) return !m->base[mux_rank_slot(m->pn.mag.at * 4 + q)];
    return m->pn.mag.win >= 0 && m->pn.mag.win != m->pn.mag.at && !mux_window_residents(m->base, m->pn.mag.at);
}

/* The quad under the pointer that flashes, or -1. A window flashes whole. */
static int flashing(const struct mux *m) {
    int q = m->pn.mag.on && !m->pn.mag.held ? box_at(m, m->pn.mag.prow, m->pn.mag.pcol) : -1;
    return droppable(m, q) ? q : -1;
}

void mux_magnifier_carry(struct mux *m, struct pane *pane, int win) {
    memset(&m->pn.mag, 0, sizeof(m->pn.mag));
    m->pn.mag.pane = pane;
    m->pn.mag.win = pane ? -1 : win;
    m->pn.mag.held = m->pn.mag.moved = true; /* a drag: it follows the pointer at once */
    m->pn.mag.pbox = -1;
    m->dirty = true;
}

void mux_magnifier_cancel(struct mux *m) {
    m->pn.mag.on = m->pn.mag.held = false;
    m->pn.mag.pane = NULL;
    m->pn.mag.win = -1;
    m->dirty = true;
}

int64_t mux_zone_panel_due(const struct mux *m) {
    if (!mux_panel_is_open(m, PANEL_ZONES) || m->fl != FL_NONE || flashing(m) < 0) return -1;
    return FLASH_MS - m->now % FLASH_MS;
}

/* ---- drawing ------------------------------------------------------------- */

static void put_cell(struct mux *m, int row, int col, uint32_t cp, const struct comp_style *st) {
    if (row >= 0 && col >= 0 && row < m->trows && col < m->tcols) comp_put(m->comp, row, col, cp, st);
}

/* The color of the quad at place (x, y), as the screen arranges it. */
static int quad_color(const struct mux *m, int x, int y) {
    const struct pane *p = m->base[y * MUX_MAP + x];
    bool seen = x >= m->vx && x < m->vx + mux_view_w(m) && y >= m->vy && y < m->vy + mux_view_h(m);
    if (p && p == m->active) return Q_ACTIVE;
    if (p) return seen ? Q_HOME_SEEN : Q_HOME;
    return seen ? Q_FREE_SEEN : Q_FREE;
}

/* A cell of two quads: blank in one color, else the top half over the bottom. */
static void put_halves(struct mux *m, int row, int col, int top, int bottom) {
    struct comp_style st = {0, top, bottom};
    put_cell(m, row, col, top == bottom ? ' ' : 0x2580, &st);
}

/* The magnifier's quad q, at its row and first column. */
static void draw_box(struct mux *m, int row, int col, int q) {
    int f = flashing(m);
    bool lit = f >= 0 && (m->pn.mag.pane ? f == q : true) && (m->now / FLASH_MS) % 2 == 0;
    const struct pane *p = m->base[mux_rank_slot(m->pn.mag.at * 4 + q)];
    struct comp_style st = {0, 16, p && p == m->pn.mag.pane ? Q_ACTIVE : p ? Q_HOME : Q_FREE};
    for (int i = 0; i < 2; i++) put_cell(m, row, col + i, ' ', lit ? &ST_MAP_DROP : &st);
}

void mux_zone_panel_draw(struct mux *m) {
    int r0 = body_row(m), c0 = body_col(m), here = mux_view_zone(m);
    int my = m->pn.mag.row + MG, mx = m->pn.mag.col + MG; /* the pointer cell on the line grid */
    uint8_t cells[CV_W * CV_H];
    struct backmux_lines l;
    backmux_lines_init(&l, cells, CV_W, CV_H);
    for (int i = 0; i <= 3; i++) {
        backmux_lines_hline(&l, MG + i * (ZH + 1), MG, MG + ZP_W - 1, BACKMUX_LINE_LIGHT);
        backmux_lines_vline(&l, MG + i * (ZW + 1), MG, MG + ZP_H - 1, BACKMUX_LINE_LIGHT);
    }
    backmux_lines_rect(&l, MG + (here % 3) * (ZW + 1), MG + (here / 3) * (ZH + 1), ZW + 2, ZH + 2, BACKMUX_LINE_HEAVY);
    if (m->pn.mag.on) { /* over the lines: only those that reach its edge stay, joined to it */
        backmux_lines_cut(&l, mx - 3, my - 2, 6, 4);
        backmux_lines_rect(&l, mx - 3, my - 2, 6, 4, BACKMUX_LINE_HEAVY);
    }
    for (int y = 0; y < ZP_H; y++) comp_fill(m->comp, r0 + y, c0, ZP_W, &ST_MAP_LINE);
    for (int y = 0; y < CV_H; y++)
        for (int x = 0; x < CV_W; x++) {
            int w = backmux_lines_weight(&l, x, y);
            if (w) put_cell(m, r0 + y - MG, c0 + x - MG, backmux_lines_piece(&l, x, y), w == BACKMUX_LINE_HEAVY ? &ST_MAP_VIEW : &ST_MAP_LINE);
        }
    for (int z = 0; z < MUX_ZONES; z++) {
        int zy = (z / 3) * (ZH + 1), zx = (z % 3) * (ZW + 1), px = (z % 3) * MUX_ZONE, py = (z / 3) * MUX_ZONE;
        for (int y = 0; y < ZH; y++)
            for (int x = 0; x < ZW; x++) {
                int row = r0 + zy + 1 + y, col = c0 + zx + 1 + x;
                if (!mux_magnifier_covers(m, row, col))
                    put_halves(m, row, col, quad_color(m, px + x, py + 2 * y), quad_color(m, px + x, py + 2 * y + 1));
            }
    }
    if (m->pn.mag.on)
        for (int q = 0; q < 4; q++) draw_box(m, r0 + m->pn.mag.row - (q < 2), c0 + m->pn.mag.col + (q % 2 ? 0 : -2), q);
}

/* ---- keys and the pointer ------------------------------------------------ */

/* Zone z on screen: its first window with a pane, or, empty, its window
 * 1 with no new terminal. Why none: the panel is for going between zones,
 * and a cut pane can be pasted into an empty one (mux_map_keys.c). */
static void show_zone(struct mux *m, int z) {
    for (int r = z * 36; r < z * 36 + 36; r++)
        if (m->base[mux_rank_slot(r)]) {
            mux_go_zone(m, z);
            return;
        }
    mux_align_window(m, z * 9);
    mux_focus_in_view(m);
}

/* Arrows go to the zone beside the one in view, at once; 1-9 goes to
 * that zone and returns to the windows panel, as Enter and w do: this
 * panel closes and the windows panel has the keys (docs/view-redesign.md,
 * section 6). */
bool mux_zone_panel_key(struct mux *m, const unsigned char *k, size_t n) {
    int mod, z = mux_view_zone(m);
    char arrow = mux_arrow_of(k, n, &mod, false);
    if (arrow && mod == 1) {
        int x = z % 3 + (arrow == 'C') - (arrow == 'D'), y = z / 3 + (arrow == 'B') - (arrow == 'A');
        if (x >= 0 && x < 3 && y >= 0 && y < 3 && y * 3 + x != z) show_zone(m, y * 3 + x);
        return true;
    }
    if (n != 1) return false;
    if (k[0] >= '1' && k[0] <= '9') show_zone(m, k[0] - '1');
    else if (k[0] != '\r' && k[0] != '\n' && k[0] != 'w') return false;
    mux_panel_close(m, PANEL_ZONES);
    mux_panel_open(m, PANEL_WINDOWS);
    return true;
}

#define DOUBLE_MS 400 /* two clicks this close are a double click */

/* A click on a zone's window: that window on screen, empty or not. */
static void show_at(struct mux *m, int row, int col) {
    int w = window_at(row - body_row(m), col - body_col(m));
    if (w < 0) return;
    mux_align_window(m, w);
    mux_focus_in_view(m);
}

/* The magnifier to the pointer, showing the window under it. On a line or
 * off the zones it stays where it is. Kept on screen. */
static void follow(struct mux *m, int row, int col) {
    int w = window_at(row - body_row(m), col - body_col(m));
    if (w < 0) return;
    if (col < 3) col = 3;
    if (col > m->tcols - 3) col = m->tcols - 3;
    if (row < 2) row = 2;
    if (row > m->trows - 2) row = m->trows - 2;
    m->pn.mag.on = true;
    m->pn.mag.at = w;
    m->pn.mag.row = row - body_row(m), m->pn.mag.col = col - body_col(m);
}

/* The terminal to quad q; with follow, the screen goes with it. One move:
 * then the magnifier goes away. */
static void drop(struct mux *m, int q, bool follow_it) {
    if (!droppable(m, q)) return; /* a taken quad: nothing */
    struct pane *p = m->pn.mag.pane;
    int to = mux_rank_slot(m->pn.mag.at * 4 + q);
    const char *why = p ? mux_base_send(m, p, to) : mux_window_send(m, m->pn.mag.win, m->pn.mag.at);
    if (why) {
        mux_notice(m, "%s", why);
        return;
    }
    for (int i = 0; i < 4 && !p; i++) p = m->base[mux_rank_slot(m->pn.mag.at * 4 + i)]; /* a window: its first pane leads */
    mux_magnifier_cancel(m);
    mux_relayout(m);
    if (follow_it && p) mux_set_focus(m, p);
    else mux_focus_in_view(m);
}

void mux_zone_panel_mouse(struct mux *m, int b, int row, int col, bool release) {
    bool motion = (b & 32) != 0;
    if (b & 64) return; /* the wheel: nothing */
    m->pn.mag.prow = row, m->pn.mag.pcol = col;
    if (m->pn.mag.held) { /* carrying it: it follows the pointer */
        if (motion) {
            int q = box_at(m, row, col); /* in the quad pressed it is still a click */
            if (q != m->pn.mag.pbox || q < 0) m->pn.mag.moved = true;
            if (m->pn.mag.moved) follow(m, row, col);
        } else if (release) {
            bool click = !m->pn.mag.moved && m->pn.mag.pbox >= 0 && box_at(m, row, col) == m->pn.mag.pbox;
            m->pn.mag.held = false;
            if (click) drop(m, m->pn.mag.pbox, m->pn.mag.button == 2);
            else if (!mux_magnifier_covers(m, row, col)) mux_magnifier_cancel(m); /* let go off it: the drag ends */
        }
        return;
    }
    if (m->pn.mag.on) { /* at rest: a press on it picks a quad or carries it (a press off it: mux_panels_first) */
        if (motion && !mux_magnifier_covers(m, row, col)) mux_magnifier_cancel(m);
        if (motion || release) return;
        m->pn.mag.held = true;
        m->pn.mag.moved = false;
        m->pn.mag.button = b & 3;
        m->pn.mag.pbox = box_at(m, row, col);
        return;
    }
    if (motion || release) return;
    /* a click shows the window; a second left click on it, as soon as a
     * line's double press (mux_adjust.c), opens the windows panel there too */
    int w = window_at(row - body_row(m), col - body_col(m));
    bool twice = w >= 0 && (b & 3) == 0 && w == m->pn.zclick.win && m->now - m->pn.zclick.ms < DOUBLE_MS;
    show_at(m, row, col);
    m->pn.zclick.win = twice ? -1 : w, m->pn.zclick.ms = m->now;
    if (twice) mux_panel_open(m, PANEL_WINDOWS);
}
