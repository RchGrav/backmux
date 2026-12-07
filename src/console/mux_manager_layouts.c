/* console/mux_manager_layouts.c - saved layouts in the Record Manager: their
 * rows after the records, their keys, and their details. Why here: a
 * layout is kept data that is opened from a list, as a record is. */
#include "mux_manager.h"

/* Appends a row for each saved layout. The manager in its own terminal
 * (backmux manager) has no panes to arrange, so it lists none. */
void mux_manager_add_layouts(struct mux *m, struct backmux_session_item **items, int **kinds, size_t *count) {
    if (m->panel) return;
    mux_layouts_read(m);
    if (!m->nlay) return;
    size_t total = *count + (size_t)m->nlay;
    struct backmux_session_item *grown = realloc(*items, total * sizeof(*grown));
    if (grown) *items = grown;
    int *kinds_grown = grown ? realloc(*kinds, total * sizeof(*kinds_grown)) : NULL;
    if (!kinds_grown) return;
    *kinds = kinds_grown;
    for (int i = 0; i < m->nlay; i++) {
        struct backmux_session_item *item = &grown[*count + (size_t)i];
        memset(item, 0, sizeof(*item));
        snprintf(item->name, sizeof(item->name), "%s", m->lay_names[i]);
        kinds_grown[*count + (size_t)i] = MUX_MANAGER_LAYOUT;
    }
    *count = total;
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
 * mux_field.h), the zone digit after a, n on any row, and Enter, s and a
 * on a layout's row. True when the key was a layout's. */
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
                if (manager->kinds[i] == MUX_MANAGER_LAYOUT && !strcmp(manager->items[i].name, name)) manager->selected = i;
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
    if (len != 1) return false;
    if (key[0] == 'n') {
        mux_manager_name_layout(m);
        return true;
    }
    if (!mux_manager_on_layout(m)) return false;
    char name[ALIAS_MAX_LEN + 1];
    snprintf(name, sizeof(name), "%s", manager->items[manager->selected].name);
    if (key[0] == '\r' || key[0] == '\n') {
        const char *why = NULL;
        m->fl = FL_NONE; /* the list closes so the layout shows */
        if (mux_layout_load(m, name, -1, NULL, &why)) mux_notice(m, "%s", m->layout_result);
        else mux_notice(m, "%s", why ? why : "cannot load the layout");
    } else if (key[0] == 's') {
        save_layout(m, name);
    } else if (key[0] == 'a') {
        manager->zoning = true;
        snprintf(manager->status, sizeof(manager->status), "Autoload %s into zone: 1-9, or 0 for none", name);
    }
    return true; /* a record's keys do nothing on a layout */
}

/* The selected layout: where it is loaded and where it autoloads, and what
 * the zone in view holds now. */
void mux_manager_layout_text(const struct mux *m, char *what, size_t wn, char *screen, size_t sn) {
    const struct mux_manager *manager = m->manager;
    const char *name = manager->items[manager->selected].name;
    char in[64] = "", auto_in[48] = "";
    for (int z = 0; z < MUX_ZONES; z++)
        if (!strcmp(m->zone_layout[z], name))
            snprintf(in + strlen(in), sizeof(in) - strlen(in), "%s%d", in[0] ? ", " : ", loaded in zone ", z + 1);
    int az = mux_layout_autoload_zone(m, name);
    if (az) snprintf(auto_in, sizeof(auto_in), ", autoloads into zone %d", az);
    snprintf(what, wn, "Saved layout%s%s", in, auto_in);
    int z = mux_view_zone(m);
    snprintf(screen, sn, "Zone %d: %s%s", z + 1, m->zone_layout[z][0] ? m->zone_layout[z] : "not a saved layout",
             mux_layout_changed(m, z) ? ", changed since it was saved" : "");
}
