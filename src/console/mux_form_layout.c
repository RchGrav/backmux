/* console/mux_form_layout.c - the layout page (Layouts: e; mux_page.h):
 * the layout's name, the zone it autoloads into, and its panes, which are
 * shown and not changed here. A save runs backmux layout rename and sets
 * the autoload zone as a does. A linked machine's layout (name@machine)
 * opens with every field shown and none changed. */
#include "mux_page.h"
#include "link_lists.h"

enum { L_NAME, L_ZONE, L_PANES, L_FIELDS };
static const char *const labels[L_FIELDS] = {"Name", "Autoload zone", "Panes"};

static int count(const struct mux_manager *g) {
    (void)g;
    return L_FIELDS;
}

static const char *label(const struct mux_manager *g, int f) {
    (void)g;
    return labels[f];
}

static enum page_field_kind kind(const struct mux_manager *g, int f) {
    return f == L_PANES || g->page_fixed ? PAGE_FIXED : f == L_ZONE ? PAGE_CHOICE : PAGE_TEXT;
}

static const char *empty(int f) { return f == L_PANES ? "None" : NULL; }

/* None, then zones 1 to 9, then None. */
static void next(struct mux *m, int f, char *value) {
    (void)m, (void)f;
    int z = value[0] >= '1' && value[0] <= '9' ? value[0] - '0' : 0;
    if (z == 9) snprintf(value, BACKMUX_PATH_MAX, "None");
    else snprintf(value, BACKMUX_PATH_MAX, "%d", z + 1);
}

static bool layout_exists(const char *name) {
    char dir[BACKMUX_PATH_MAX], path[BACKMUX_PATH_MAX];
    const char *home = getenv("HOME");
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
    struct mux_manager *g = m->manager;
    int z = g->form_value[L_ZONE][0] - '0';
    if (f == L_ZONE && z >= 1 && z <= 9 && m->lay_autoload[z - 1][0] && strcmp(m->lay_autoload[z - 1], g->page_of)) {
        snprintf(buf, n, "Zone %d autoloads %s now; saving moves the mark here.", z, m->lay_autoload[z - 1]);
        return buf;
    }
    return f == L_ZONE ? "Loaded into this zone when backmux shell starts as the first workspace." : NULL;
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
        mux_layouts_read(m); /* the autoload mark moved with it */
    }
    if (!g->page_fixed && strcmp(g->form_value[L_ZONE], g->form_before[L_ZONE])) {
        int z = g->form_value[L_ZONE][0] >= '1' && g->form_value[L_ZONE][0] <= '9' ? g->form_value[L_ZONE][0] - '0' : 0;
        if (!mux_layout_set_autoload(m, name, z)) {
            snprintf(g->form_why[L_ZONE], sizeof(g->form_why[L_ZONE]), "cannot write the config");
            return false;
        }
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
    if (z) snprintf(g->form_value[L_ZONE], sizeof(g->form_value[L_ZONE]), "%d", z);
    else snprintf(g->form_value[L_ZONE], sizeof(g->form_value[L_ZONE]), "None");
    const char *home = getenv("HOME");
    bool read = g->page_fixed ? link_lists_layout(m->store, home, item->machine, item->name, &text) == 0
                              : home && backmux_layouts_dir(home, dir, sizeof(dir)) == 0 &&
                                    backmux_checked_snprintf(path, sizeof(path), "%s/%s", dir, item->name) == 0 &&
                                    backmux_read_owned_file_capped(path, MAX_LAYOUT_BYTES, &text, NULL) == 0;
    if (read) panes_of(text, g->form_value[L_PANES], sizeof(g->form_value[L_PANES]));
    free(text);
    snprintf(g->page_state, sizeof(g->page_state), "%s", g->page_fixed ? "Read-only" : z ? "Autoloads" : "");
    g->form_count = L_FIELDS;
    mux_page_opened(m, PAGE_LAYOUT);
}
