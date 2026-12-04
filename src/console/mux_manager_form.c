/* console/mux_manager_form.c - the Record Manager's edit form (e): a
 * record's launch settings, one field each. Saving runs backmux manager set
 * or unset for each field that changed, so the form changes what
 * backmux set changes and nothing else.
 *
 * Working folder: empty means the active pane's current directory at each
 * launch (backmux unset NAME working); a path pins it. Arguments are split
 * at spaces and tabs, as set args= splits them. */
#include "mux_manager.h"

static const char *const field_label[FORM_FIELDS] = {
    [FORM_NAME] = "Name", [FORM_PROGRAM] = "Program", [FORM_ARGS] = "Arguments",
    [FORM_WORKING] = "Working folder", [FORM_SOURCE] = "Environment source", [FORM_MULTI] = "Multiple instances",
};
static const char *const field_key[FORM_FIELDS] = {
    [FORM_NAME] = "name", [FORM_PROGRAM] = "program", [FORM_ARGS] = "args",
    [FORM_WORKING] = "working", [FORM_SOURCE] = "source", [FORM_MULTI] = "multi",
};

/* Opens the form on the selected record, filled from its launch recipe. */
void mux_manager_form_open(struct mux *m) {
    struct mux_manager *g = m->manager;
    struct backmux_run_record r;
    char path[BACKMUX_PATH_MAX];
    if (backmux_load_record_by_id(m->store->record_dir, g->items[g->selected].id, &r, path, sizeof(path)) != 0) {
        snprintf(g->status, sizeof(g->status), "Could not read the process record.");
        return;
    }
    char (*v)[BACKMUX_PATH_MAX] = g->form_value;
    memset(g->form_value, 0, sizeof(g->form_value));
    snprintf(v[FORM_NAME], sizeof(v[FORM_NAME]), "%s", r.has_name ? r.name : "");
    snprintf(v[FORM_PROGRAM], sizeof(v[FORM_PROGRAM]), "%s",
             r.recipe.has_executable ? r.recipe.executable : r.recipe.argc > 0 ? r.recipe.argv[0] : "");
    size_t used = 0;
    for (int i = 1; i < r.recipe.argc && used < sizeof(v[FORM_ARGS]); i++)
        used += (size_t)snprintf(v[FORM_ARGS] + used, sizeof(v[FORM_ARGS]) - used, "%s%s", i > 1 ? " " : "", r.recipe.argv[i]);
    if (r.recipe.explicit_working && r.recipe.has_working)
        snprintf(v[FORM_WORKING], sizeof(v[FORM_WORKING]), "%s", r.recipe.working);
    if (r.recipe.has_env_source) snprintf(v[FORM_SOURCE], sizeof(v[FORM_SOURCE]), "%s", r.recipe.env_source);
    snprintf(v[FORM_MULTI], sizeof(v[FORM_MULTI]), "%s", r.recipe.allow_multi ? "On" : "Off");
    backmux_free_run_record(&r);
    memcpy(g->form_before, g->form_value, sizeof(g->form_value));
    g->form_field = FORM_NAME;
    g->status[0] = '\0';
    g->editing = true;
}

/* Runs set or unset for each changed field; the name goes last, so that a
 * failed setting leaves the record under the name it had. */
static bool save(struct mux *m) {
    struct mux_manager *g = m->manager;
    char id[ID_STR_LEN], assign[BACKMUX_PATH_MAX + 16];
    snprintf(id, sizeof(id), "%s", g->items[g->selected].id);
    static const int order[] = {FORM_PROGRAM, FORM_ARGS, FORM_WORKING, FORM_SOURCE, FORM_MULTI, FORM_NAME};
    for (size_t i = 0; i < sizeof(order) / sizeof(*order); i++) {
        int f = order[i];
        const char *value = g->form_value[f];
        if (!strcmp(value, g->form_before[f])) continue;
        bool unset = !value[0] && f != FORM_NAME && f != FORM_PROGRAM;
        if (f == FORM_MULTI) value = !strcmp(value, "On") ? "on" : "off";
        snprintf(assign, sizeof(assign), "%s=%s", field_key[f], value);
        char *args[] = {"manager", unset ? "unset" : "set", id, unset ? (char *)field_key[f] : assign, NULL};
        if (!mux_manager_run(m, NULL, args, NULL, 0)) return false;
        memcpy(g->form_before[f], g->form_value[f], sizeof(g->form_before[f]));
    }
    return true;
}

void mux_manager_form_key(struct mux *m, const unsigned char *key, size_t len) {
    struct mux_manager *g = m->manager;
    char *value = g->form_value[g->form_field];
    size_t n = strlen(value);
    int modifier;
    char arrow = mux_arrow_of(key, len, &modifier, false);
    if (len == 1 && key[0] == 27) {
        g->editing = false;
        g->status[0] = '\0';
    } else if (arrow == 'A' || (len == 3 && !memcmp(key, "\033[Z", 3))) {
        g->form_field = (g->form_field + FORM_FIELDS - 1) % FORM_FIELDS;
    } else if (arrow == 'B' || (len == 1 && key[0] == '\t')) {
        g->form_field = (g->form_field + 1) % FORM_FIELDS;
    } else if (len == 1 && (key[0] == '\r' || key[0] == '\n')) {
        char id[ID_STR_LEN];
        snprintf(id, sizeof(id), "%s", g->items[g->selected].id);
        if (!save(m)) return; /* the status says why; the form stays open */
        g->editing = false;
        snprintf(g->status, sizeof(g->status), "Saved the launch settings.");
        mux_manager_refresh(m, id);
    } else if (g->form_field == FORM_MULTI) {
        if (len == 1 && key[0] == ' ') snprintf(value, BACKMUX_PATH_MAX, "%s", strcmp(value, "On") ? "On" : "Off");
    } else if (len == 1 && key[0] == 21) {
        value[0] = '\0';
    } else if (len == 1 && (key[0] == 8 || key[0] == 127)) {
        while (n && (value[--n] & 0xc0) == 0x80) continue;
        value[n] = '\0';
    } else if (key[0] >= ' ' && key[0] != 127 && n + len < BACKMUX_PATH_MAX) {
        memcpy(value + n, key, len);
        value[n + len] = '\0';
    }
}

void mux_manager_form_draw(struct mux *m, struct comp_want *want) {
    struct mux_manager *g = m->manager;
    int w = m->tcols > 82 ? 80 : m->tcols - 2, h = FORM_FIELDS + 4; /* title, fields, hint, keys */
    if (w < 30 || m->arows < h) return;
    int y = (m->arows - h) / 2, x = (m->tcols - w) / 2, label = 20, width = w - 4 - label;
    char title[ALIAS_MAX_LEN + 8];
    snprintf(title, sizeof(title), "Edit %.*s", ALIAS_MAX_LEN, g->form_before[FORM_NAME][0] ? g->form_before[FORM_NAME] : "record");
    mux_draw_frame(m, y, x, h, w, title, NULL);
    for (int f = 0; f < FORM_FIELDS; f++) {
        bool on = f == g->form_field;
        const char *value = g->form_value[f];
        const char *shown = value[0] ? value : f == FORM_WORKING ? "Active pane" : f == FORM_SOURCE ? "None" : "";
        mux_put(m, y + 1 + f, x + 2, label, field_label[f], on ? &ST_HEAD : &ST_BOX);
        /* the end of a long value, where typing goes */
        size_t length = strlen(shown);
        if (on && (int)length >= width) {
            shown += length - (size_t)width + 1;
            while ((*shown & 0xc0) == 0x80) shown++;
        }
        if (on) comp_fill(m->comp, y + 1 + f, x + 2 + label, width, &ST_NB_EDIT);
        int used = mux_put(m, y + 1 + f, x + 2 + label, width, shown, on ? &ST_NB_EDIT : value[0] ? &ST_BOX : &ST_BOX_DIM);
        if (on && f != FORM_MULTI) {
            want->cursor_row = y + 1 + f;
            want->cursor_col = x + 2 + label + (value[0] ? used : 0);
            want->cursor_style = 0;
            want->cursor_visible = true;
        }
    }
    const char *hint = g->form_field == FORM_WORKING ? "Empty: the active pane's current directory at each launch."
                       : g->form_field == FORM_ARGS ? "Arguments are split at spaces and tabs."
                       : g->form_field == FORM_MULTI ? "On: each launch starts a new process. Space changes it."
                       : g->form_field == FORM_SOURCE ? "A file the terminal's shell sources when it starts." : "";
    mux_put(m, y + h - 3, x + 2, w - 4, g->status[0] ? g->status : hint, g->status[0] ? &ST_BAD : &ST_BOX_DIM);
    int used = 0;
    static const char *const keys[][2] = {{"Up/Down", "Field"}, {"Enter", "Save"}, {"Ctrl-U", "Clear"}, {"Esc", "Cancel"}};
    for (size_t i = 0; i < sizeof(keys) / sizeof(*keys); i++) {
        used += mux_put(m, y + h - 2, x + 2 + used, w - 4 - used, keys[i][0], &ST_KEY) + 1;
        used += mux_put(m, y + h - 2, x + 2 + used, w - 4 - used, keys[i][1], &ST_BOX_DIM) + 2;
    }
}
