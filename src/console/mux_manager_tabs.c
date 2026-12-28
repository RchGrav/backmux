/* console/mux_manager_tabs.c - the Record Manager's tabs: Running, Ended,
 * Saved, Layouts and Remotes. Which rows each tab holds, switching tabs with Tab,
 * Shift-Tab or a click, and the tab row at the top of the window. Why tabs:
 * one list of every record, log, recording and layout grew too long to
 * find a row in. */
#include "mux_manager.h"

static const char *const tab_names[TAB_COUNT] = {"Running", "Ended", "Saved", "Layouts", "Remotes"};

int mux_manager_tabs(const struct mux *m) {
    return m->panel ? TAB_LAYOUTS : TAB_COUNT; /* backmux manager lists no layouts or machines */
}

/* Running: terminals and processes without a terminal that run. Ended:
 * ended processes, and logs and recordings with no process record. Saved:
 * saved processes, running or ended. Layouts: named layouts. Remotes: the
 * machines. */
bool mux_manager_in_tab(int tab, int kind, const struct backmux_session_item *item) {
    switch (tab) {
    case TAB_RUNNING: return kind == PK_TTY || kind == PK_SCROLL;
    case TAB_ENDED: return kind == PK_ENDED || kind == -1;
    case TAB_SAVED: return kind > MUX_MANAGER_LAYOUT && (item->has_record || item->machine[0]) && item->saved;
    case TAB_LAYOUTS: return kind == MUX_MANAGER_LAYOUT;
    case TAB_REMOTES: return kind == MUX_MANAGER_REMOTE;
    default: return false;
    }
}

int mux_manager_tab_of_kind(int kind) {
    return kind == PK_TTY || kind == PK_SCROLL ? TAB_RUNNING : kind == MUX_MANAGER_LAYOUT ? TAB_LAYOUTS
           : kind == MUX_MANAGER_REMOTE                     ? TAB_REMOTES
                                                            : TAB_ENDED;
}

/* The rows are read again for the tab: the selected row stays selected when
 * the tab holds it, else the first row is. */
void mux_manager_open_tab(struct mux *m, int tab) {
    struct mux_manager *g = m->manager;
    if (!g || tab < 0 || tab >= mux_manager_tabs(m)) return;
    g->status[0] = '\0';
    if (tab == g->tab) return;
    g->tab = tab;
    g->tab_moved = true;
    mux_manager_apply_filter(m, NULL);
}

bool mux_manager_tab_key(struct mux *m, const unsigned char *key, size_t len) {
    struct mux_manager *g = m->manager;
    int n = mux_manager_tabs(m), step;
    if (len == 1 && key[0] == '\t') step = 1;
    else if (len == 3 && !memcmp(key, "\x1b[Z", 3)) step = n - 1; /* Shift-Tab */
    else return false;
    mux_manager_open_tab(m, (g->tab + step) % n);
    return true;
}

bool mux_manager_tab_press(struct mux *m, int row, int col) {
    struct mux_manager *g = m->manager;
    if (row != g->tabs_y) return false;
    for (int t = 0; t < mux_manager_tabs(m); t++)
        if (g->tab_w[t] > 0 && col >= g->tab_x[t] && col < g->tab_x[t] + g->tab_w[t]) {
            mux_manager_open_tab(m, t);
            return true;
        }
    return false;
}

/* Each tab as " Name N ", the open one highlighted. Where they do not all
 * fit, the counts are left out. */
void mux_manager_draw_tabs(struct mux *m, int y, int x, int width) {
    struct mux_manager *g = m->manager;
    int n = mux_manager_tabs(m);
    char label[TAB_COUNT][32];
    bool fit = false;
    for (int counts = 1; counts >= 0; counts--) {
        int need = 0;
        for (int t = 0; t < n; t++) {
            if (counts) snprintf(label[t], sizeof(label[t]), " %s %zu ", tab_names[t], g->tab_rows[t]);
            else snprintf(label[t], sizeof(label[t]), " %s ", tab_names[t]);
            need += mux_text_cols(label[t]) + 1;
        }
        if (need - 1 <= width) { fit = true; break; }
    }
    g->tabs_y = y;
    int at = 0;
    for (int t = 0; t < TAB_COUNT; t++) g->tab_w[t] = 0;
    if (!fit) {
        int t = g->tab;
        snprintf(label[t], sizeof(label[t]), " %s %zu ", tab_names[t], g->tab_rows[t]);
        g->tab_x[t] = x;
        at = g->tab_w[t] = mux_put(m, y, x, width, label[t], &ST_SEL);
        if (width >= at + 5) mux_put(m, y, x + at + 1, width - at - 1, "Tab→", &ST_KEY);
        return;
    }
    for (int t = 0; t < n && at < width; t++) {
        g->tab_x[t] = x + at;
        g->tab_w[t] = mux_put(m, y, x + at, width - at, label[t], t == g->tab ? &ST_SEL : &ST_BOX);
        at += g->tab_w[t] + 1;
    }
}

const char *mux_manager_tab_empty(const struct mux *m) {
    const struct mux_manager *g = m->manager;
    static const char *const empty[TAB_COUNT] = {
        "No running processes.",
        "No ended processes, and no logs or recordings without a process record.",
        "No saved processes.",
        "No named layouts.",
        "No remote machines. n adds one.",
    };
    if (g->filter[0]) return "No row in this tab matches the filter. Esc clears it.";
    return empty[g->tab];
}
