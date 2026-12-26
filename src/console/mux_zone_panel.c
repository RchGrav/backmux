/* Terminal zones. A cell holds two subquads. Each pane spans two cells.
 * The Window Panel owns a drag until release, even across panel borders. */
#include "mux.h"
#include "mux_agent_color.h"
#include "mux_share.h"

enum { ZW = 6, ZH = 3, FLASH_MS = 250, Q_FREE = 236, Q_FREE_SEEN = 239 };

static int body_row(const struct mux *m) {
    return mux_panel_body_row(m, PANEL_ZONES);
}

static int body_col(const struct mux *m) {
    return mux_panel_body_col(m, PANEL_ZONES);
}

static int pane_at(const struct mux *m, int row, int col) {
    int y = row - body_row(m), x = col - body_col(m);
    if (x <= 0 || y <= 0 || x >= ZONE_PANEL_W - 1 || y >= ZONE_PANEL_H - 1 ||
        x % (ZW + 1) == 0 || y % (ZH + 1) == 0) return -1;
    int zone = (y / (ZH + 1)) * 3 + x / (ZW + 1);
    return zone * 9 + ((y - 1) % (ZH + 1)) * 3 + ((x - 1) % (ZW + 1)) / 2;
}

/* A process uses the split order. A whole pane keeps all its homes. */
static int destination(const struct mux *m, int pane) {
    if (!m->pn.drag.on || pane < 0 || pane >= MUX_WINDOWS) return -1;
    if (m->pn.drag.pane) {
        int from = mux_base_slot(m, m->pn.drag.pane);
        if (from < 0 || mux_slot_window(from) == pane) return -1;
        return mux_free_in_pane(m, pane);
    }
    if (mux_window_residents(m->base, pane) || !mux_window_residents(m->base, m->pn.drag.win)) return -1;
    return mux_rank_slot(pane * 4);
}

void mux_zone_drag(struct mux *m, int row, int col, bool release) {
    int pane = pane_at(m, row, col);
    if (!release) {
        if (m->pn.hover != pane + 1) m->pn.hover_start = m->now;
        m->pn.hover = pane + 1;
        return;
    }
    m->pn.hover = 0;
    int to = destination(m, pane);
    if (to < 0) return;
    const char *why = m->pn.drag.pane ? mux_base_send(m, m->pn.drag.pane, to)
                                      : mux_window_send(m, m->pn.drag.win, pane);
    if (why) mux_notice(m, "%s", why);
    else {
        mux_relayout(m);
        mux_focus_in_view(m);
    }
}

int64_t mux_zone_panel_due(const struct mux *m) {
    if (m->fl != FL_NONE || !mux_panel_is_open(m, PANEL_ZONES) || destination(m, m->pn.hover - 1) < 0) return -1;
    return FLASH_MS - (m->now - m->pn.hover_start) % FLASH_MS;
}

static int color(const struct mux *m, int slot, int to, struct bm_zone_window w) {
    const struct pane *p = m->base[slot];
    int x = slot % MUX_MAP % MUX_ZONE, y = slot / MUX_MAP % MUX_ZONE;
    bool seen = x >= w.x && x < w.x + w.shown_w && y >= w.y && y < w.y + w.shown_h;
    if (to >= 0 && mux_slot_window(slot) == mux_slot_window(to)) {
        const struct pane *preview = m->pn.drag.pane;
        if (!preview) preview = m->base[mux_rank_slot(m->pn.drag.win * 4 + mux_slot_rank(slot) % 4)];
        if (preview && (!m->pn.drag.pane || slot == to)) {
            if (((m->now - m->pn.hover_start) / FLASH_MS) % 2 == 0) return mux_agent_style(mux_pane_harness(preview), true).bg;
            return seen ? Q_FREE_SEEN : Q_FREE;
        }
    }
    if (slot == mux_panel_selection(m) && !m->pn.drag.on) return ST_SEL.bg;
    if (p) return mux_agent_style(mux_pane_harness(p), true).bg;
    return seen ? Q_FREE_SEEN : Q_FREE;
}

void mux_zone_panel_draw(struct mux *m) {
    int r0 = body_row(m), c0 = body_col(m), here = mux_view_zone(m);
    uint8_t cells[ZONE_PANEL_W * ZONE_PANEL_H];
    struct backmux_lines l;
    backmux_lines_init(&l, cells, ZONE_PANEL_W, ZONE_PANEL_H);
    for (int i = 0; i <= 3; i++) {
        backmux_lines_hline(&l, i * (ZH + 1), 0, ZONE_PANEL_W - 1, BACKMUX_LINE_LIGHT);
        backmux_lines_vline(&l, i * (ZW + 1), 0, ZONE_PANEL_H - 1, BACKMUX_LINE_LIGHT);
    }
    backmux_lines_rect(&l, (here % 3) * (ZW + 1), (here / 3) * (ZH + 1), ZW + 2, ZH + 2, BACKMUX_LINE_HEAVY);
    for (int y = 0; y < ZONE_PANEL_H; y++)
        for (int x = 0; x < ZONE_PANEL_W; x++)
            if (backmux_lines_weight(&l, x, y))
                comp_put(m->comp, r0 + y, c0 + x, backmux_lines_piece(&l, x, y), &ST_MAP_LINE);
    int to = destination(m, m->pn.hover - 1);
    for (int z = 0; z < MUX_ZONES; z++) {
        struct bm_zone_window w = bm_zone_window(m->windows, z);
        if (z == here) {
            w.x = m->vx % MUX_ZONE, w.y = m->vy % MUX_ZONE;
            w.shown_w = mux_view_w(m), w.shown_h = mux_view_h(m);
        } else if (!w.pid || w.pid != mux_share_zone_owner(m, z)) {
            w.shown_w = w.shown_h = 0;
        }
        int zy = (z / 3) * (ZH + 1), zx = (z % 3) * (ZW + 1);
        for (int y = 0; y < ZH; y++)
            for (int x = 0; x < ZW; x++) {
                int s = (z / 3 * MUX_ZONE + 2 * y) * MUX_MAP + z % 3 * MUX_ZONE + x;
                int top = color(m, s, to, w), bottom = color(m, s + MUX_MAP, to, w);
                struct comp_style st = {0, top, bottom};
                comp_put(m->comp, r0 + zy + y + 1, c0 + zx + x + 1, top == bottom ? ' ' : 0x2580, &st);
            }
    }
}

static void select_zone(struct mux *m, int target, int pane, bool open_panel) {
    int cur = mux_view_zone(m);
    if (target != cur) mux_go_zone(m, target);
    if (open_panel) mux_panel_switch(m, PANEL_ZONES, PANEL_WINDOWS);
    if (pane >= 0) {
        m->pn.cx = (pane % 3) * 2;
        m->pn.cy = (pane % 9 / 3) * 2;
    }
    m->pn.choice = (struct bm_zone_choice){0};
    m->dirty = true;
}

bool mux_zone_panel_key(struct mux *m, const unsigned char *k, size_t n) {
    int mod, z = mux_view_zone(m);
    char arrow = mux_arrow_of(k, n, &mod, false);
    if (arrow && mod == 1) {
        int x = z % 3 + (arrow == 'C') - (arrow == 'D'), y = z / 3 + (arrow == 'B') - (arrow == 'A');
        if (x >= 0 && x < 3 && y >= 0 && y < 3 && y * 3 + x != z) select_zone(m, y * 3 + x, -1, false);
        return true;
    }
    if (n != 1) return false;
    if (*k >= '1' && *k <= '9') select_zone(m, *k - '1', -1, true);
    else if (*k == '\r' || *k == '\n' || *k == 'w') mux_panel_switch(m, PANEL_ZONES, PANEL_WINDOWS);
    else return false;
    return true;
}

void mux_zone_panel_mouse(struct mux *m, int b, int row, int col, bool release) {
    if (release || (b & 99)) return;
    int w = pane_at(m, row, col);
    if (w < 0) return;
    bool twice = w == m->pn.zclick.win && m->pn.zclick.ms && m->now - m->pn.zclick.ms < 400;
    m->pn.zclick.win = twice ? -1 : w;
    m->pn.zclick.ms = m->now;
    select_zone(m, w / 9, w, false);
    if (twice && !m->pn.choice.owner) mux_panel_open(m, PANEL_WINDOWS);
}
