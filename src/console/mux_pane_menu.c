/* console/mux_pane_menu.c - thin C adapter for the Window Panel right-click
 * context menu. All menu state, item lists, placement, and key dispatch live
 * in Rust (crates/backmux-app/src/zoom_peek.rs, include/backmux/app_zoom.h). */
#include "mux.h"
#include "mux_manager.h"

static struct pane *find_pane_by_id(const struct mux *m, const char *id) {
    if (!id || !id[0]) return NULL;
    for (int i = 0; i < MUX_SLOTS; i++)
        if (m->base[i] && !strcmp(m->base[i]->id, id)) return m->base[i];
    return NULL;
}

bool mux_pane_menu_is_open(const struct mux *m) {
    return m && bm_pane_menu_is_open(m->zoom_peek);
}

void mux_pane_menu_open_pane(struct mux *m, struct pane *p, int free_slot, int row, int col) {
    if (!m || !p) return;
    bool is_zoomed = mux_is_zoomed(m) && !strcmp(bm_zoom_pane_id(m->zoom_peek), p->id);
    bm_pane_menu_open(m->zoom_peek, p->id, p->name, p->id[0] != '\0', p->machine[0] != '\0',
                      is_zoomed, free_slot, row, col);
    m->pn.keys = PANEL_WINDOWS;
    m->dirty = true;
}

void mux_pane_menu_open_slot(struct mux *m, int win_num, int free_slot, int row, int col) {
    if (!m) return;
    char title[32];
    snprintf(title, sizeof(title), "Window %d", win_num);
    bm_pane_menu_open(m->zoom_peek, "", title, false, false, false, free_slot, row, col);
    m->pn.keys = PANEL_WINDOWS;
    m->dirty = true;
}

void mux_pane_menu_close(struct mux *m) {
    if (!m) return;
    bm_pane_menu_close(m->zoom_peek);
    m->dirty = true;
}

static void manager_at(struct mux *m, struct pane *p, bool edit) {
    char id[ID_STR_LEN];
    snprintf(id, sizeof(id), "%s", p->id);
    mux_open_floater(m, FL_MANAGER);
    struct mux_manager *g = m->manager;
    if (!g) return;
    g->follow = true;
    mux_manager_refresh(m, id);
    if (g->selected >= g->count || strcmp(g->items[g->selected].id, id) != 0) {
        snprintf(g->status, sizeof(g->status), "Its process record is not listed.");
        return;
    }
    mux_manager_selected(m);
    if (edit && g->items[g->selected].has_record) mux_manager_form_open(m);
}

static void run_action(struct mux *m, int act, const char *target_id, int slot) {
    mux_pane_menu_close(m);
    if (act == BM_PM_NEW_TERM) {
        if (slot >= 0) mux_new_terminal(m, slot);
        return;
    }
    if (act == BM_PM_ATTACH) {
        if (slot >= 0) mux_manager_open_slot(m, slot);
        return;
    }
    struct pane *p = find_pane_by_id(m, target_id);
    if (!p) return;
    switch (act) {
    case BM_PM_ZOOM: mux_zoom_pane(m, p); break;
    case BM_PM_BAR_TOGGLE:
        (void)bm_zoom_bar_toggle(m->zoom_peek, p->id);
        m->dirty = true;
        break;
    case BM_PM_INFO: manager_at(m, p, false); break;
    case BM_PM_EDIT: manager_at(m, p, true); break;
    case BM_PM_SAVE:
        mux_set_focus(m, p);
        (void)mux_command(m, ';');
        break;
    case BM_PM_DETACH: mux_pane_detach(m, p); break;
    case BM_PM_KILL: mux_kill_pane(m, p); break;
    default: break;
    }
}

static void dispatch_menu_action(struct mux *m, int act) {
    char target_id[ID_STR_LEN];
    snprintf(target_id, sizeof(target_id), "%s", bm_pane_menu_target_id(m->zoom_peek));
    int slot = bm_pane_menu_target_slot(m->zoom_peek);
    run_action(m, act, target_id, slot);
}

bool mux_pane_menu_key(struct mux *m, const unsigned char *k, size_t n) {
    bool close = false;
    int act = bm_pane_menu_key(m->zoom_peek, k, n, &close);
    m->dirty = true;
    if (act != BM_PM_NONE) dispatch_menu_action(m, act);
    else if (close) mux_pane_menu_close(m);
    return true;
}

bool mux_pane_menu_mouse(struct mux *m, int b, int row, int col, bool release) {
    bool motion = (b & 32) != 0;
    if ((b & 64) || release) return true;
    int y = 0, x = 0, h = 0, w = 0;
    bm_pane_menu_place(m->zoom_peek, m->arows, m->tcols, &y, &x, &h, &w);
    size_t count = bm_pane_menu_count(m->zoom_peek);
    bool in = row >= y && row < y + h && col >= x && col < x + w;
    int i = row - y - 1;
    bool on_item = in && i >= 0 && (size_t)i < count && col > x && col < x + w - 1 &&
                   bm_pane_menu_usable(m->zoom_peek, (size_t)i);
    m->dirty = true;
    if (motion) {
        if (on_item) bm_pane_menu_set_selected(m->zoom_peek, (size_t)i);
        return true;
    }
    if (on_item) dispatch_menu_action(m, bm_pane_menu_action(m->zoom_peek, (size_t)i));
    else if (!in) mux_pane_menu_close(m);
    return true;
}

void mux_pane_menu_draw(struct mux *m) {
    if (!mux_pane_menu_is_open(m)) return;
    int y = 0, x = 0, h = 0, w = 0;
    bm_pane_menu_place(m->zoom_peek, m->arows, m->tcols, &y, &x, &h, &w);
    size_t count = bm_pane_menu_count(m->zoom_peek), sel = bm_pane_menu_selected(m->zoom_peek);
    mux_draw_frame(m, y, x, h, w, bm_pane_menu_title(m->zoom_peek), NULL);
    for (size_t i = 0; i < count; i++) {
        bool usable = bm_pane_menu_usable(m->zoom_peek, i);
        const struct comp_style *st = i == sel ? &ST_SEL : usable ? &ST_BOX : &ST_BOX_DIM;
        comp_fill(m->comp, y + 1 + (int)i, x + 1, w - 2, st);
        mux_put(m, y + 1 + (int)i, x + 2, w - 4, bm_pane_menu_label(m->zoom_peek, i), st);
    }
}
