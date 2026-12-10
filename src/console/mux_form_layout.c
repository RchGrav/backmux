/* console/mux_form_layout.c - the layout page (Layouts: e; mux_page.h):
 * the layout's name, and its panes and the zone that loads it at start,
 * which are shown and not changed here. A save runs backmux layout
 * rename. A linked machine's layout (name@machine) opens with every field
 * shown and none changed. */
#include "mux_page.h"
#include "link_lists.h"

enum { L_NAME, L_ZONE, L_PANES, L_FIELDS };
static const char *const labels[L_FIELDS] = {"Name", "Loads at start", "Panes"};

static int count(const struct mux_manager *g) {
    (void)g;
    return L_FIELDS;
}

static const char *label(const struct mux_manager *g, int f) {
    (void)g;
    return labels[f];
}

static enum page_field_kind kind(const struct mux_manager *g, int f) {
    return f != L_NAME || g->page_fixed ? PAGE_FIXED : PAGE_TEXT;
}

static const char *empty(int f) { return f == L_PANES ? "None" : NULL; }

static void next(struct mux *m, int f, char *value) { (void)m, (void)f, (void)value; }

static bool layout_exists(const char *name) {
    char dir[BACKMUX_PATH_MAX], path[BACKMUX_PATH_MAX];
    const char *home = backmux_console_home();
    return home && backmux_layouts_dir(home, dir, sizeof(dir)) == 0 &&
           backmux_checked_snprintf(path, sizeof(path), "%s/%s", dir, name) == 0 && backmux_path_exists(path);
}

static bool check(struct mux *m, int f, char *why, size_t n) {
    struct mux_manager *g = m->manager;
    const char *value = g->form_value[f];
    if (f != L_NAME || g->page_fixed) return true;
    if (!mux_page_name_ok(value, why, n)) return false;
    if (strcmp(value, g->page_of) && layout_exists(value)) return mux_page_refuse(why, n, "another layout has this name");
    return true;
}

static const char *hint(struct mux *m, int f, char *buf, size_t n) {
    (void)m, (void)buf, (void)n;
    return f == L_ZONE ? "The zone this layout was last loaded or saved in loads it when the first terminal starts." : NULL;
}

static bool save(struct mux *m) {
    struct mux_manager *g = m->manager;
    char name[ALIAS_MAX_LEN + 1], old[ALIAS_MAX_LEN + 1];
    snprintf(name, sizeof(name), "%.*s", ALIAS_MAX_LEN, g->form_value[L_NAME]);
    snprintf(old, sizeof(old), "%.*s", ALIAS_MAX_LEN, g->page_of);
    if (!g->page_fixed && strcmp(name, old)) {
        char *args[] = {"layout", "rename", old, name, NULL};
        if (!mux_page_run(m, L_NAME, args)) return false;
        snprintf(g->page_of, sizeof(g->page_of), "%s", name);
        mux_layouts_read(m); /* its zone moved with it */
    }
    snprintf(g->status, sizeof(g->status), g->page_fixed ? "A layout of another machine: nothing here changes it." : "Saved layout %s.",
             name);
    mux_manager_reread(m);
    for (size_t i = 0; i < g->count; i++)
        if (g->kinds[i] == MUX_MANAGER_LAYOUT && !g->items[i].machine[0] && !strcmp(g->items[i].name, name)) g->selected = i;
    return true;
}

const struct page_def mux_page_layout = {"layout", count, label, kind, empty, next, check, hint, save};

/* Its panes as "1A name, 1B name", from its pane lines (mux_layouts.c). */
static void panes_of(const char *text, char *out, size_t n) {
    size_t used = 0;
    out[0] = '\0';
    for (const char *line = text; line && *line && used < n; line = strchr(line, '\n') ? strchr(line, '\n') + 1 : NULL) {
        char place[4], pane[ALIAS_MAX_LEN + 1];
        if (sscanf(line, "pane %3s %64s", place, pane) == 2)
            used += (size_t)snprintf(out + used, n - used, "%s%s %s", used ? ", " : "", place, pane);
    }
}

void mux_form_layout_open(struct mux *m) {
    struct mux_manager *g = m->manager;
    const struct backmux_session_item *item = &g->items[g->selected];
    char dir[BACKMUX_PATH_MAX], path[BACKMUX_PATH_MAX], *text = NULL;
    memset(g->form_value, 0, sizeof(g->form_value));
    g->page_fixed = item->machine[0] != '\0';
    snprintf(g->page_of, sizeof(g->page_of), "%s", item->name);
    snprintf(g->form_value[L_NAME], sizeof(g->form_value[L_NAME]), "%s%s%s", item->name, g->page_fixed ? "@" : "", item->machine);
    int z = g->page_fixed ? 0 : mux_layout_autoload_zone(m, item->name);
    if (z) snprintf(g->form_value[L_ZONE], sizeof(g->form_value[L_ZONE]), "Zone %d", z);
    else snprintf(g->form_value[L_ZONE], sizeof(g->form_value[L_ZONE]), "No");
    const char *home = backmux_console_home();
    bool read = g->page_fixed ? link_lists_layout(m->store, home, item->machine, item->name, &text) == 0
                              : home && backmux_layouts_dir(home, dir, sizeof(dir)) == 0 &&
                                    backmux_checked_snprintf(path, sizeof(path), "%s/%s", dir, item->name) == 0 &&
                                    backmux_read_owned_file_capped(path, MAX_LAYOUT_BYTES, &text, NULL) == 0;
    if (read) panes_of(text, g->form_value[L_PANES], sizeof(g->form_value[L_PANES]));
    free(text);
    snprintf(g->page_state, sizeof(g->page_state), "%s", g->page_fixed ? "Read-only" : "");
    g->form_count = L_FIELDS;
    mux_page_opened(m, PAGE_LAYOUT);
}
