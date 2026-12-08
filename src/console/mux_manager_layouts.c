/* console/mux_manager_layouts.c - saved layouts in the Record Manager: their
 * rows after the records, their keys, and their details. Why here: a
 * layout is kept data that is opened from a list, as a record is. The
 * layouts of linked machines follow this machine's, as name@machine
 * (docs/linked-workspaces.md, section 8, rule 11). */
#include "mux_page.h"
#include "link_lists.h"

#define LINKED_LAYOUT_ROWS 64

static const char *home_dir(void) {
    return backmux_console_home() ? backmux_console_home() : getenv("HOME");
}

struct linked_layouts {
    char name[LINKED_LAYOUT_ROWS][ALIAS_MAX_LEN + 1], machine[LINKED_LAYOUT_ROWS][ALIAS_MAX_LEN + 1];
    int n;
};

static bool add_linked(const char *machine, const char *name, void *v) {
    struct linked_layouts *l = v;
    snprintf(l->name[l->n], sizeof(l->name[0]), "%s", name);
    snprintf(l->machine[l->n], sizeof(l->machine[0]), "%s", machine);
    return ++l->n == LINKED_LAYOUT_ROWS;
}

/* Appends a row for each saved layout. The manager in its own terminal
 * (backmux manager) has no panes to arrange, so it lists none. */
void mux_manager_add_layouts(struct mux *m, struct backmux_session_item **items, int **kinds, size_t *count) {
    if (m->panel) return;
    mux_layouts_read(m);
    struct linked_layouts *linked = calloc(1, sizeof(*linked));
    if (linked) link_lists_layouts(m->store, home_dir(), add_linked, linked);
    int nl = linked ? linked->n : 0;
    size_t total = *count + (size_t)m->nlay + (size_t)nl;
    struct backmux_session_item *grown = total > *count ? realloc(*items, total * sizeof(*grown)) : NULL;
    if (grown) *items = grown;
    int *kinds_grown = grown ? realloc(*kinds, total * sizeof(*kinds_grown)) : NULL;
    if (kinds_grown) {
        *kinds = kinds_grown;
        for (int i = 0; i < m->nlay + nl; i++) {
            struct backmux_session_item *item = &grown[*count + (size_t)i];
            memset(item, 0, sizeof(*item));
            snprintf(item->name, sizeof(item->name), "%s", i < m->nlay ? m->lay_names[i] : linked->name[i - m->nlay]);
            if (i >= m->nlay) snprintf(item->machine, sizeof(item->machine), "%s", linked->machine[i - m->nlay]);
            kinds_grown[*count + (size_t)i] = MUX_MANAGER_LAYOUT;
        }
        *count = total;
    }
    free(linked);
}

bool mux_manager_on_layout(const struct mux *m) {
    const struct mux_manager *manager = m->manager;
    return manager->count && manager->kinds[manager->selected] == MUX_MANAGER_LAYOUT;
}

/* Ctrl-Space S, and Ctrl-Space s in a zone with no layout: the list opens
 * on Layouts, asking for the new layout's name. */
void mux_manager_name_layout(struct mux *m) {
    struct mux_manager *manager = m->manager;
    if (!manager || m->panel) return;
    mux_manager_open_tab(m, TAB_LAYOUTS);
    manager->naming = true;
    manager->cursor = 0;
    manager->input[0] = '\0';
    manager->status[0] = '\0';
}

static void save_layout(struct mux *m, const char *name) {
    struct mux_manager *manager = m->manager;
    const char *why = NULL;
    if (mux_layout_save(m, name, &why))
        snprintf(manager->status, sizeof(manager->status), "Saved zone %d as layout %s.", mux_view_zone(m) + 1, name);
    else snprintf(manager->status, sizeof(manager->status), "Not saved: %s", why ? why : "cannot write it");
}

/* A layout's name is letters, digits, - and _ (backmux_valid_alias). */
static bool name_byte(unsigned char b) {
    return isalnum(b) || b == '-' || b == '_';
}

/* The keys of a layout's name while it is typed (a text field,
 * mux_field.h), the zone digit after a, n on any row, and Enter, e, s, a
 * and d (or Delete, twice) on a layout's row. True when the key was a layout's. */
bool mux_manager_layout_key(struct mux *m, const unsigned char *key, size_t len) {
    struct mux_manager *manager = m->manager;
    if (m->panel) return manager->naming;
    if (manager->naming) {
        if (len == 1 && (key[0] == '\r' || key[0] == '\n')) {
            char name[ALIAS_MAX_LEN + 1];
            snprintf(name, sizeof(name), "%.*s", ALIAS_MAX_LEN, manager->input);
            manager->naming = false;
            if (!name[0]) return true;
            save_layout(m, name);
            mux_manager_reread(m);
            for (size_t i = 0; i < manager->count; i++) /* the new layout's row is the one selected */
                if (manager->kinds[i] == MUX_MANAGER_LAYOUT && !manager->items[i].machine[0] &&
                    !strcmp(manager->items[i].name, name))
                    manager->selected = i;
        } else {
            (void)mux_field_key(manager->input, ALIAS_MAX_LEN, &manager->cursor, key, len, name_byte);
        }
        return true;
    }
    if (manager->zoning) { /* a: 1-9 the zone it autoloads into, 0 none */
        manager->zoning = false;
        manager->status[0] = '\0';
        if (len != 1 || key[0] < '0' || key[0] > '9' || !mux_manager_on_layout(m)) return true;
        const char *name = manager->items[manager->selected].name;
        if (!mux_layout_set_autoload(m, name, key[0] - '0'))
            snprintf(manager->status, sizeof(manager->status), "Cannot write the config.");
        else if (key[0] == '0') snprintf(manager->status, sizeof(manager->status), "%s does not autoload.", name);
        else snprintf(manager->status, sizeof(manager->status), "%s autoloads into zone %c when backmux shell starts as the first workspace.", name, key[0]);
        return true;
    }
    if (len == 4 && !memcmp(key, "\x1b[3~", 4)) key = (const unsigned char *)"d", len = 1; /* Delete, as d */
    if (len != 1) return false;
    if (key[0] == 'n') {
        manager->removing = false;
        mux_manager_name_layout(m);
        return true;
    }
    if (!mux_manager_on_layout(m)) return false;
    char name[ALIAS_MAX_LEN + 1], machine[ALIAS_MAX_LEN + 1];
    snprintf(name, sizeof(name), "%s", manager->items[manager->selected].name);
    snprintf(machine, sizeof(machine), "%s", manager->items[manager->selected].machine);
    bool removing = manager->removing;
    manager->removing = false;
    if (key[0] == 'd' && machine[0]) {
        snprintf(manager->status, sizeof(manager->status), "A layout of %.64s: delete it on that machine.", machine);
    } else if (key[0] == 'd' && !removing) { /* d or Delete twice: backmux layout rm */
        manager->removing = true;
        snprintf(manager->status, sizeof(manager->status), "Press d or Delete again to delete layout %s; no process is touched.", name);
    } else if (key[0] == 'd') {
        char *args[] = {"layout", "rm", name, NULL};
        if (mux_manager_run(m, NULL, args, NULL, 0)) snprintf(manager->status, sizeof(manager->status), "Deleted layout %s.", name);
        mux_manager_reread(m);
    } else if (key[0] == '\r' || key[0] == '\n') {
        const char *why = NULL;
        m->fl = FL_NONE; /* the list closes so the layout shows */
        if (mux_layout_load(m, machine[0] ? machine : NULL, name, -1, NULL, &why)) mux_notice(m, "%s", m->layout_result);
        else mux_notice(m, "%s", why ? why : "cannot load the layout");
    } else if (key[0] == 'e') { /* the layout page (mux_form_layout.c) */
        mux_form_layout_open(m);
    } else if (machine[0] && (key[0] == 's' || key[0] == 'a')) { /* section 8, rule 12 */
        snprintf(manager->status, sizeof(manager->status), "A layout of %.64s: n saves the zone in view as a layout here.",
                 machine);
    } else if (key[0] == 's') {
        save_layout(m, name);
    } else if (key[0] == 'a') {
        manager->zoning = true;
        snprintf(manager->status, sizeof(manager->status), "Autoload %s into zone: 1-9, or 0 for none", name);
    }
    return true; /* a record's keys do nothing on a layout */
}

/* The panes of layout NAME that showed a linked machine's process when it
 * was saved ("from" lines, mux_layouts.c), as "name@machine, ...". */
static void came_from(const char *name, char *out, size_t n) {
    char dir[BACKMUX_PATH_MAX], path[BACKMUX_PATH_MAX], *text = NULL, *save = NULL;
    out[0] = '\0';
    if (!home_dir() || backmux_layouts_dir(home_dir(), dir, sizeof(dir)) != 0 ||
        backmux_checked_snprintf(path, sizeof(path), "%s/%s", dir, name) != 0 ||
        backmux_read_owned_file_capped(path, MAX_LAYOUT_BYTES, &text, NULL) != 0)
        return;
    for (char *line = strtok_r(text, "\n", &save); line; line = strtok_r(NULL, "\n", &save)) {
        char place[4], machine[ALIAS_MAX_LEN + 1], pane[ALIAS_MAX_LEN + 1];
        size_t used = strlen(out);
        if (sscanf(line, "from %3s %64s %64s", place, machine, pane) == 3 && used < n)
            snprintf(out + used, n - used, "%s%s@%s", used ? ", " : "", pane, machine);
    }
    free(text);
}

/* The selected layout: where it is loaded and where it autoloads, and what
 * the zone in view holds now. */
void mux_manager_layout_text(const struct mux *m, char *what, size_t wn, char *screen, size_t sn) {
    const struct mux_manager *manager = m->manager;
    const char *name = manager->items[manager->selected].name, *machine = manager->items[manager->selected].machine;
    char in[64] = "", auto_in[48] = "", label[BACKMUX_AT_MACHINE_MAX], from[160] = "";
    snprintf(label, sizeof(label), "%s%s%s", name, machine[0] ? "@" : "", machine);
    for (int z = 0; z < MUX_ZONES; z++)
        if (!strcmp(m->zone_layout[z], label))
            snprintf(in + strlen(in), sizeof(in) - strlen(in), "%s%d", in[0] ? ", " : ", loaded in zone ", z + 1);
    int az = machine[0] ? 0 : mux_layout_autoload_zone(m, name);
    if (az) snprintf(auto_in, sizeof(auto_in), ", autoloads into zone %d", az);
    if (!machine[0]) came_from(name, from, sizeof(from));
    if (machine[0]) snprintf(what, wn, "Layout of %s%s: Enter attaches its running terminals here", machine, in);
    else snprintf(what, wn, "Saved layout%s%s%s%s", in, auto_in, from[0] ? "; panes saved from " : "", from);
    int z = mux_view_zone(m);
    snprintf(screen, sn, "Zone %d: %s%s", z + 1, m->zone_layout[z][0] ? m->zone_layout[z] : "not a saved layout",
             mux_layout_changed(m, z) ? ", changed since it was saved" : "");
}
