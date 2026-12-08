/* console/mux_pane_menu.c - the windows panel's menu for a pane: a right
 * click on a pane there opens it at the pointer (docs/map-spec.md, section
 * 10). Each item does what its key or the name bar does for the active
 * pane, for the pane clicked:
 *
 *   Zoom    the pane alone on the screen, as the prefix then z; on the
 *           zoomed pane, Zoom off
 *   Info    the Record Manager, on the pane's row and its details
 *   Edit    the Record Manager's edit form, on the pane's launch record
 *   Save    save its launch record, as the prefix then ;
 *   Detach  the pane lets go; its process runs on, as the prefix then ]
 *   Kill    backmux kill: SIGKILL at once, with no question
 *
 * Up and Down select, Enter runs, a first letter runs its item, and Esc, any
 * other key or a press off the menu closes it. An item that cannot apply to
 * the pane (no process record, or another machine's record to edit) is
 * dimmed and skipped. */
#include "mux.h"
#include "mux_manager.h"

enum { MENU_ZOOM, MENU_INFO, MENU_EDIT, MENU_SAVE, MENU_DETACH, MENU_KILL, MENU_ITEMS };
static const char *const item_name[MENU_ITEMS] = {"Zoom", "Info", "Edit", "Save", "Detach", "Kill"};
#define MENU_W_MAX 30

static const char *label(const struct mux *m, int i) {
    if (i == MENU_ZOOM && m->zoom && m->active == m->pn.menu.pane) return "Zoom off";
    return item_name[i];
}

static bool usable(const struct mux *m, int i) {
    const struct pane *p = m->pn.menu.pane;
    if (i == MENU_ZOOM || i == MENU_DETACH) return true;
    if (!p->id[0]) return false; /* no process record */
    return i != MENU_EDIT || !p->machine[0]; /* the form edits a record kept here */
}

/* The menu's size and its top left corner, kept on the screen above the bar. */
static void place(const struct mux *m, int *y, int *x, int *h, int *w) {
    *w = mux_text_cols(m->pn.menu.pane->name) + 6;
    if (*w < 14) *w = 14;
    if (*w > MENU_W_MAX) *w = MENU_W_MAX;
    *h = MENU_ITEMS + 2;
    *y = m->pn.menu.row, *x = m->pn.menu.col;
    if (*y + *h > m->arows) *y = m->arows - *h;
    if (*x + *w > m->tcols) *x = m->tcols - *w;
    if (*y < 0) *y = 0;
    if (*x < 0) *x = 0;
}

static void step(struct mux *m, int by) {
    for (int n = 0; n < MENU_ITEMS; n++) {
        m->pn.menu.sel = (m->pn.menu.sel + by + MENU_ITEMS) % MENU_ITEMS;
        if (usable(m, m->pn.menu.sel)) return;
    }
}

void mux_pane_menu_open(struct mux *m, struct pane *p, int row, int col) {
    if (!p) return;
    m->pn.menu.on = true;
    m->pn.menu.pane = p;
    m->pn.menu.row = row, m->pn.menu.col = col;
    m->pn.menu.sel = MENU_ZOOM;
    m->pn.keys = PANEL_WINDOWS; /* its keys come by the windows panel's */
    m->dirty = true;
}

void mux_pane_menu_close(struct mux *m) {
    m->pn.menu.on = false;
    m->pn.menu.pane = NULL;
    m->dirty = true;
}

/* The Record Manager on the pane's row; with edit, its form open on it. */
static void manager_at(struct mux *m, struct pane *p, bool edit) {
    char id[ID_STR_LEN];
    snprintf(id, sizeof(id), "%s", p->id);
    mux_open_floater(m, FL_MANAGER);
    struct mux_manager *g = m->manager;
    if (!g) return;
    g->follow = true; /* on the tab that holds the row */
    mux_manager_refresh(m, id);
    if (g->selected >= g->count || strcmp(g->items[g->selected].id, id) != 0) {
        snprintf(g->status, sizeof(g->status), "Its process record is not listed.");
        return;
    }
    mux_manager_selected(m);
    if (edit && g->items[g->selected].has_record) mux_manager_form_open(m);
}

static void run(struct mux *m, int i) {
    struct pane *p = m->pn.menu.pane;
    bool zoomed = m->zoom && m->active == p;
    mux_pane_menu_close(m);
    if (!p || mux_base_slot(m, p) < 0) return;
    switch (i) {
    case MENU_ZOOM: /* on another pane while zoomed, the zoom goes to this one */
        mux_set_focus(m, p);
        if (zoomed || !m->zoom) (void)mux_command(m, 'z');
        break;
    case MENU_INFO: manager_at(m, p, false); break;
    case MENU_EDIT: manager_at(m, p, true); break;
    case MENU_SAVE: /* the name is typed on its name bar */
        mux_set_focus(m, p);
        (void)mux_command(m, ';');
        break;
    case MENU_DETACH: mux_pane_detach(m, p); break;
    case MENU_KILL: mux_kill_pane(m, p); break;
    default: break;
    }
}

bool mux_pane_menu_key(struct mux *m, const unsigned char *k, size_t n) {
    bool up = (n == 3 && (!memcmp(k, "\x1b[A", 3) || !memcmp(k, "\x1bOA", 3)));
    bool down = (n == 3 && (!memcmp(k, "\x1b[B", 3) || !memcmp(k, "\x1bOB", 3)));
    m->dirty = true;
    if (up || down) {
        step(m, up ? -1 : 1);
        return true;
    }
    if (n == 1 && (k[0] == '\r' || k[0] == '\n')) {
        run(m, m->pn.menu.sel);
        return true;
    }
    for (int i = 0; n == 1 && i < MENU_ITEMS; i++)
        if ((k[0] | 0x20) == (item_name[i][0] | 0x20) && usable(m, i)) {
            run(m, i);
            return true;
        }
    mux_pane_menu_close(m); /* Esc, or any other key */
    return true;
}

bool mux_pane_menu_mouse(struct mux *m, int b, int row, int col, bool release) {
    bool motion = (b & 32) != 0;
    if ((b & 64) || release) return true; /* the wheel, and the release of the click that opened it */
    int y, x, h, w;
    place(m, &y, &x, &h, &w);
    bool in = row >= y && row < y + h && col >= x && col < x + w;
    int i = row - y - 1;
    bool on_item = in && i >= 0 && i < MENU_ITEMS && col > x && col < x + w - 1 && usable(m, i);
    m->dirty = true;
    if (motion) {
        if (on_item) m->pn.menu.sel = i;
        return true;
    }
    if (on_item) run(m, i);
    else if (!in) mux_pane_menu_close(m);
    return true;
}

void mux_pane_menu_draw(struct mux *m) {
    if (!m->pn.menu.on || !m->pn.menu.pane) return;
    int y, x, h, w;
    place(m, &y, &x, &h, &w);
    mux_draw_frame(m, y, x, h, w, m->pn.menu.pane->name, NULL);
    for (int i = 0; i < MENU_ITEMS; i++) {
        const struct comp_style *st = i == m->pn.menu.sel ? &ST_SEL : usable(m, i) ? &ST_BOX : &ST_BOX_DIM;
        comp_fill(m->comp, y + 1 + i, x + 1, w - 2, st);
        mux_put(m, y + 1 + i, x + 2, w - 4, label(m, i), st);
    }
}
