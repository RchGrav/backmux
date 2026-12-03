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

/* Ctrl-Space S: the list opens asking for the new layout's name. */
void mux_manager_name_layout(struct mux *m) {
    struct mux_manager *manager = m->manager;
    if (!manager || m->panel) return;
    manager->naming = true;
    manager->length = 0;
    manager->input[0] = '\0';
    manager->status[0] = '\0';
}

static void save_layout(struct mux *m, const char *name) {
    struct mux_manager *manager = m->manager;
    const char *why = NULL;
    if (mux_layout_save(m, name, &why)) snprintf(manager->status, sizeof(manager->status), "Saved layout %s.", name);
    else snprintf(manager->status, sizeof(manager->status), "Not saved: %s", why ? why : "cannot write it");
}

/* The keys of a layout's name while it is typed, n on any row, and Enter,
 * s and d on a layout's row. True when the key was a layout's. */
bool mux_manager_layout_key(struct mux *m, const unsigned char *key, size_t len) {
    struct mux_manager *manager = m->manager;
    if (len != 1 || m->panel) return manager->naming;
    if (manager->naming) {
        if (key[0] == '\r' || key[0] == '\n') {
            char name[ALIAS_MAX_LEN + 1];
            snprintf(name, sizeof(name), "%.*s", ALIAS_MAX_LEN, manager->input);
            manager->naming = false;
            if (!name[0]) return true;
            save_layout(m, name);
            mux_manager_reread(m);
            for (size_t i = 0; i < manager->count; i++) /* the new layout's row is the one selected */
                if (manager->kinds[i] == MUX_MANAGER_LAYOUT && !strcmp(manager->items[i].name, name)) manager->selected = i;
        } else if ((key[0] == 8 || key[0] == 127) && manager->length) {
            manager->input[--manager->length] = '\0';
        } else if ((isalnum(key[0]) || key[0] == '-' || key[0] == '_') && manager->length < ALIAS_MAX_LEN) {
            manager->input[manager->length++] = (char)key[0];
            manager->input[manager->length] = '\0';
        }
        return true;
    }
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
        if (mux_layout_load(m, name, NULL, &why)) mux_notice(m, "%s", m->layout_result);
        else mux_notice(m, "%s", why ? why : "cannot load the layout");
    } else if (key[0] == 's') {
        save_layout(m, name);
    } else if (key[0] == 'd') {
        if (mux_layout_make_default(name)) snprintf(manager->status, sizeof(manager->status), "backmux shell opens with %s.", name);
        else snprintf(manager->status, sizeof(manager->status), "Cannot make %s the default.", name);
        mux_manager_reread(m);
    }
    return true; /* a record's keys do nothing on a layout */
}

/* The selected layout's details. */
void mux_manager_draw_layout(struct mux *m, int y, int x, int width) {
    const struct mux_manager *manager = m->manager;
    const char *name = manager->items[manager->selected].name;
    char text[160];
    mux_put(m, y, x, width, name, &ST_HEAD);
    snprintf(text, sizeof(text), "Saved layout%s%s", !strcmp(name, m->layout_name) ? ", loaded" : "",
             !strcmp(name, m->lay_default) ? ", opens with backmux shell" : "");
    mux_put(m, y + 1, x, width, text, &ST_BOX);
    snprintf(text, sizeof(text), "On screen: %s%s", m->layout_name[0] ? m->layout_name : "not a saved layout",
             m->layout_dirty ? ", changed since it was saved" : "");
    mux_put(m, y + 2, x, width, text, &ST_BOX_DIM);
    mux_put(m, y + 3, x, width, "Enter  Load this layout", &ST_KEY);
    mux_put(m, y + 5, x, width, "s  Save the screen over this layout", &ST_BOX);
    mux_put(m, y + 6, x, width, "d  Open backmux shell with this layout", &ST_BOX);
    mux_put(m, y + 7, x, width, "n  Save the screen as a new layout", &ST_BOX);
}
