/* console/mux_manager_form.c - an editor page (mux_page.h), drawn in place
 * of the Record Manager's grid: the title names the record type and the
 * record, and the top right its state. One field per line; under a field
 * whose check fails, a line that starts with ! says why. Up and Down (or
 * Tab and Shift-Tab) move between the fields that can be changed, typing
 * edits a text field, Ctrl-U clears it, Space changes a choice, Enter
 * saves, and Esc closes the page without saving. Enter on a page with a
 * failing field moves to the first one and saves nothing. */
#include "mux_page.h"

static const struct page_def *def_of(const struct mux_manager *g) {
    return g->page == PAGE_REMOTE ? &mux_page_remote : g->page == PAGE_LAYOUT ? &mux_page_layout : &mux_page_process;
}

static bool changeable(const struct mux_manager *g, int f) { return def_of(g)->kind(g, f) != PAGE_FIXED; }

/* The next field that can be changed, a step of 1 or -1, around the end. */
static int step_field(const struct mux_manager *g, int from, int step) {
    for (int i = 1; i <= g->form_count; i++) {
        int f = ((from + step * i) % g->form_count + g->form_count) % g->form_count;
        if (changeable(g, f)) return f;
    }
    return from;
}

static void go_to(struct mux_manager *g, int f) {
    g->form_field = f;
    g->form_cursor = strlen(g->form_value[f]);
}

void mux_page_opened(struct mux *m, enum manager_page page) {
    struct mux_manager *g = m->manager;
    g->page = page;
    memcpy(g->form_before, g->form_value, sizeof(g->form_value));
    memset(g->form_why, 0, sizeof(g->form_why));
    go_to(g, changeable(g, 0) ? 0 : step_field(g, 0, 1));
    g->status[0] = '\0';
    g->editing = true;
}

bool mux_page_run(struct mux *m, int field, char *const args[]) {
    struct mux_manager *g = m->manager;
    if (mux_manager_run(m, NULL, args, NULL, 0)) return true;
    const char *why = g->status;
    if (!strncmp(why, "backmux: error: ", 16)) why += 16;
    snprintf(g->form_why[field], sizeof(g->form_why[field]), "%s", why);
    g->status[0] = '\0';
    go_to(g, field);
    return false;
}

bool mux_page_refuse(char *why, size_t n, const char *fmt, ...) {
    va_list ap;
    va_start(ap, fmt);
    vsnprintf(why, n, fmt, ap);
    va_end(ap);
    return false;
}

bool mux_page_name_ok(const char *value, char *why, size_t n) {
    if (!value[0]) return mux_page_refuse(why, n, "a name is needed");
    if (backmux_valid_id(value)) return mux_page_refuse(why, n, "a Backmux ID cannot be a name");
    if (backmux_valid_alias(value)) return true;
    return mux_page_refuse(why, n, "use letters, digits, - and _, up to %d characters, not starting with -", ALIAS_MAX_LEN);
}

/* Whether field f fails: its refusal at save, else its check; why says why. */
static bool failing(struct mux *m, int f, char *why, size_t n) {
    struct mux_manager *g = m->manager;
    if (!changeable(g, f)) return false;
    if (g->form_why[f][0]) {
        snprintf(why, n, "%s", g->form_why[f]);
        return true;
    }
    return !def_of(g)->check(m, f, why, n);
}

void mux_manager_form_key(struct mux *m, const unsigned char *key, size_t len) {
    struct mux_manager *g = m->manager;
    const struct page_def *d = def_of(g);
    char *value = g->form_value[g->form_field], why[160];
    int modifier;
    char arrow = mux_arrow_of(key, len, &modifier, false);
    if (len == 1 && key[0] == 27) {
        g->editing = false;
        g->status[0] = '\0';
    } else if (arrow == 'A' || (len == 3 && !memcmp(key, "\033[Z", 3))) {
        go_to(g, step_field(g, g->form_field, -1));
    } else if (arrow == 'B' || (len == 1 && key[0] == '\t')) {
        go_to(g, step_field(g, g->form_field, 1));
    } else if (len == 1 && (key[0] == '\r' || key[0] == '\n')) {
        for (int f = 0; f < g->form_count; f++)
            if (failing(m, f, why, sizeof(why))) {
                go_to(g, f);
                snprintf(g->status, sizeof(g->status), "Not saved: correct the fields marked !.");
                return;
            }
        if (d->save(m)) g->editing = false; /* else the refusal shows under its field */
    } else if (d->kind(g, g->form_field) == PAGE_CHOICE) {
        if (len == 1 && key[0] == ' ') d->next(m, g->form_field, value), g->form_why[g->form_field][0] = '\0';
    } else if (mux_field_key(value, BACKMUX_PATH_MAX - 1, &g->form_cursor, key, len, NULL) == FIELD_CHANGED) {
        g->form_why[g->form_field][0] = '\0';
        g->status[0] = '\0';
    }
}

void mux_manager_form_draw(struct mux *m, struct comp_want *want) {
    struct mux_manager *g = m->manager;
    const struct page_def *d = def_of(g);
    char why[PAGE_FIELDS][160], title[ALIAS_MAX_LEN + 48], hint[200];
    bool bad[PAGE_FIELDS], choices = false;
    int lines = 0;
    for (int f = 0; f < g->form_count; f++) {
        bad[f] = failing(m, f, why[f], sizeof(why[f]));
        lines += 1 + bad[f];
        choices = choices || d->kind(g, f) == PAGE_CHOICE;
    }
    int w = m->tcols > 102 ? 100 : m->tcols - 2, h = lines + 5; /* frame, a blank line, fields, hint, keys, frame */
    if (h > m->arows) h = m->arows;
    if (w < 30 || h < 6) return;
    int y = (m->arows - h) / 2, x = (m->tcols - w) / 2, label = 20, width = w - 4 - label;
    const char *name = g->page == PAGE_PROCESS && g->form_before[FORM_NAME][0] ? g->form_before[FORM_NAME] : g->page_of;
    if (g->page == PAGE_REMOTE && !g->page_of[0]) snprintf(title, sizeof(title), "New remote machine");
    else snprintf(title, sizeof(title), "Edit %s: %.*s", d->what, ALIAS_MAX_LEN, name);
    mux_draw_frame(m, y, x, h, w, title, NULL);
    if (g->page_state[0]) { /* the record's state, at the top right */
        char state[40];
        snprintf(state, sizeof(state), " %s ", g->page_state);
        int cols = mux_text_cols(state);
        if (cols + mux_text_cols(title) + 8 < w) mux_put(m, y, x + w - 2 - cols, cols, state, &ST_FRAME_TITLE);
    }
    for (int f = 0, row = y + 2; f < g->form_count && row < y + h - 3; f++, row++) {
        bool on = f == g->form_field;
        enum page_field_kind kind = d->kind(g, f);
        const char *value = g->form_value[f], *empty = d->empty ? d->empty(f) : NULL;
        const char *shown = value[0] ? value : empty ? empty : "";
        mux_put(m, row, x + 2, label, d->label(g, f), on ? &ST_HEAD : &ST_BOX);
        if (on) comp_fill(m->comp, row, x + 2 + label, width, &ST_NB_EDIT);
        if (on && kind == PAGE_TEXT) /* empty: what empty means, with the cursor at its start */
            mux_field_draw(m, want, row, x + 2 + label, width, shown, value[0] ? g->form_cursor : 0, &ST_NB_EDIT);
        else
            mux_put(m, row, x + 2 + label, width, shown,
                    on ? &ST_NB_EDIT : kind == PAGE_FIXED || !value[0] ? &ST_BOX_DIM : &ST_BOX);
        if (bad[f] && row + 1 < y + h - 3) {
            char line[170];
            snprintf(line, sizeof(line), "! %.166s", why[f]);
            mux_put(m, ++row, x + 2 + label, width, line, &ST_BAD);
        }
    }
    const char *about = d->hint ? d->hint(m, g->form_field, hint, sizeof(hint)) : NULL;
    mux_put(m, y + h - 3, x + 2, w - 4, g->status[0] ? g->status : about ? about : "", g->status[0] ? &ST_BAD : &ST_BOX_DIM);
    int used = 0;
    const char *keys[][2] = {{"Up/Down", "Field"}, {"Space", "Change"}, {"Ctrl-U", "Clear"}, {"Enter", "Save"}, {"Esc", "Cancel"}};
    for (size_t i = 0; i < sizeof(keys) / sizeof(*keys); i++) {
        if (i == 1 && !choices) continue;
        used += mux_put(m, y + h - 2, x + 2 + used, w - 4 - used, keys[i][0], &ST_KEY) + 1;
        used += mux_put(m, y + h - 2, x + 2 + used, w - 4 - used, keys[i][1], &ST_BOX_DIM) + 2;
    }
}
