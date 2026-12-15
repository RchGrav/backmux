/* Layouts: e edits the name and startup default. The a shortcut proposes
 * a change to the default and waits for confirmation. Linked layouts
 * are read-only. */
#include "mux_page.h"
#include "link_lists.h"
#include "backmux/app.h"

enum { L_NAME, L_ZONE, L_PANES, L_FIELDS };
static const char *const labels[L_FIELDS] = {"Name", "Startup default", "Panes"};

static int count(const struct mux_manager *g) {
    (void)g;
    return L_FIELDS;
}

static const char *label(const struct mux_manager *g, int f) {
    (void)g;
    return labels[f];
}

static enum page_field_kind kind(const struct mux_manager *g, int f) {
    if (g->page_fixed || f == L_PANES) return PAGE_FIXED;
    return f == L_ZONE ? PAGE_CHOICE : PAGE_TEXT;
}

static const char *empty(int f) { return f == L_PANES ? "None" : NULL; }

static int zone_of(const char *value) {
    return !strncmp(value, "Zone ", 5) ? value[5] - '0' : 0;
}

static void set_zone(char *value, int z) {
    if (z) snprintf(value, BACKMUX_PATH_MAX, "Zone %d", z);
    else snprintf(value, BACKMUX_PATH_MAX, "Off");
}

static void next(struct mux *m, int f, char *value) {
    (void)m, (void)f;
    set_zone(value, (zone_of(value) + 1) % (MUX_ZONES + 1));
}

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
    if (f != L_ZONE || m->manager->page_fixed) return NULL;
    int z = zone_of(m->manager->form_value[L_ZONE]);
    if (!z) return "Load this layout manually.";
    const char *was = m->lay_autoload[z - 1];
    if (!was[0] || !strcmp(was, m->manager->page_of)) return "The first terminal loads this layout.";
    snprintf(buf, n, "Replaces the zone %d default, %s.", z, was);
    return buf;
}

static bool save(struct mux *m) {
    struct mux_manager *g = m->manager;
    char name[ALIAS_MAX_LEN + 1], old[ALIAS_MAX_LEN + 1];
    snprintf(name, sizeof(name), "%.*s", ALIAS_MAX_LEN, g->form_value[L_NAME]);
    snprintf(old, sizeof(old), "%.*s", ALIAS_MAX_LEN, g->page_of);
    const char *home = backmux_console_home();
    int field = L_NAME;
    if (!g->page_fixed && strcmp(name, old)) {
        int rc = bm_layout_edit(home, old, name, -1, g->form_why[L_NAME], sizeof(g->form_why[L_NAME]));
        if (rc == 1) goto refused;
        g->form_why[L_NAME][0] = 0;
        snprintf(g->page_of, sizeof(g->page_of), "%s", name);
        if (!mux_manager_matches_filter(g, name)) {
            snprintf(g->filter, sizeof(g->filter), "%s", name);
            g->filter_cursor = strlen(g->filter);
        }
        mux_layouts_read(m);
        if (rc == 2) {
            field = L_ZONE;
            g->form_before[field][0] = 0;
            snprintf(g->form_why[field], sizeof(g->form_why[field]),
                     "Renamed. Startup update failed. Press Enter to retry.");
            goto refused;
        }
    }
    char *zone = g->form_value[L_ZONE];
    if (!g->page_fixed && strcmp(zone, g->form_before[L_ZONE])) {
        field = L_ZONE;
        if (bm_layout_edit(home, name, NULL, zone_of(zone), g->form_why[field], sizeof(g->form_why[field])))
            goto refused;
        g->form_why[field][0] = 0;
    }
    snprintf(g->status, sizeof(g->status), g->page_fixed ? "A layout of another machine: nothing here changes it." : "Saved layout %s.",
             name);
    mux_manager_reread(m);
    for (size_t i = 0; i < g->count; i++)
        if (g->kinds[i] == MUX_MANAGER_LAYOUT && !g->items[i].machine[0] && !strcmp(g->items[i].name, name)) g->selected = i;
    return true;

refused:
    g->form_field = field;
    g->form_cursor = strlen(g->form_value[field]);
    return false;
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

void mux_form_layout_open(struct mux *m, bool change_default) {
    struct mux_manager *g = m->manager;
    const struct backmux_session_item *item = &g->items[g->selected];
    char dir[BACKMUX_PATH_MAX], path[BACKMUX_PATH_MAX], *text = NULL;
    memset(g->form_value, 0, sizeof(g->form_value));
    g->page_fixed = item->machine[0] != '\0';
    snprintf(g->page_of, sizeof(g->page_of), "%s", item->name);
    snprintf(g->form_value[L_NAME], sizeof(g->form_value[L_NAME]), "%s%s%s", item->name, g->page_fixed ? "@" : "", item->machine);
    int z = g->page_fixed ? 0 : mux_layout_autoload_zone(m, item->name);
    set_zone(g->form_value[L_ZONE], z);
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
    if (change_default && !g->page_fixed) {
        g->form_field = L_ZONE;
        set_zone(g->form_value[L_ZONE], z ? 0 : mux_view_zone(m) + 1);
    }
}
