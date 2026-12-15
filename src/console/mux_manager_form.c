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
    return mux_manager_run(m, NULL, args, NULL, 0) || mux_page_failure(m, field);
}

bool mux_page_failure(struct mux *m, int field) {
    struct mux_manager *g = m->manager;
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

static void open_form_browser(struct mux_manager *g) {
    char dir[BACKMUX_PATH_MAX];
    const char *cur = g->form_value[FORM_WORKING];
    const char *init = (cur[0] && folder_browser_resolve_path(cur, NULL, dir, sizeof(dir))) ? dir : NULL;
    folder_browser_open(&g->form_browser, init);
}

static void apply_form_browser(struct mux_manager *g, enum folder_browser_action act) {
    if (act == FB_SELECTED) {
        snprintf(g->form_value[FORM_WORKING], sizeof(g->form_value[FORM_WORKING]), "%s",
                 folder_browser_path(&g->form_browser));
        g->form_field = FORM_WORKING;
        g->form_cursor = strlen(g->form_value[FORM_WORKING]);
        g->form_why[FORM_WORKING][0] = '\0';
        g->status[0] = '\0';
        folder_browser_close(&g->form_browser);
    } else if (act == FB_CANCELLED) {
        folder_browser_close(&g->form_browser);
    }
}

void mux_manager_form_key(struct mux *m, const unsigned char *key, size_t len) {
    struct mux_manager *g = m->manager;
    if (g->form_browser.open) {
        apply_form_browser(g, folder_browser_key(&g->form_browser, key, len));
        return;
    }
    const struct page_def *d = def_of(g);
    char *value = g->form_value[g->form_field], why[160];
    int modifier;
    char arrow = mux_arrow_of(key, len, &modifier, false);
    if (len == 1 && key[0] == 27) {
        g->editing = false;
        g->status[0] = '\0';
    } else if (g->page == PAGE_PROCESS && g->form_field == FORM_WORKING && len == 1 && key[0] == 15) {
        open_form_browser(g);
    } else if (arrow == 'A' || (len == 3 && !memcmp(key, "\033[Z", 3))) {
        go_to(g, step_field(g, g->form_field, -1));
    } else if (arrow == 'B' || (len == 1 && key[0] == '\t')) {
        go_to(g, step_field(g, g->form_field, 1));
    } else if (len == 1 && (key[0] == '\r' || key[0] == '\n')) {
        /* A layout write can fail after the rename commits. Revalidate
         * the current fields on Enter so the remaining change can retry. */
        if (g->page == PAGE_LAYOUT) memset(g->form_why, 0, sizeof(g->form_why));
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

void mux_manager_form_mouse(struct mux *m, int b, int col, int row, bool release) {
    struct mux_manager *g = m->manager;
    if (!g || !g->editing) return;
    if (g->form_browser.open) {
        apply_form_browser(g, folder_browser_mouse(&g->form_browser, b, col, row, release));
        m->dirty = true;
        return;
    }
    if (!release && (b & ~28) == 0 && g->form_browse_rect.w > 0 &&
        row == g->form_browse_rect.y && col >= g->form_browse_rect.x &&
        col < g->form_browse_rect.x + g->form_browse_rect.w) {
        g->form_field = FORM_WORKING;
        open_form_browser(g);
        m->dirty = true;
    }
}

void mux_manager_form_draw(struct mux *m, struct comp_want *want) {
    struct mux_manager *g = m->manager;
    g->form_browse_rect = (struct folder_rect){0};
    if (g->form_browser.open) {
        folder_browser_draw(&g->form_browser, m, want);
        return;
    }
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
    /* Include the selected field and its validation message on short screens. */
    int first = g->form_field, available = h - 5;
    int used_rows = 1 + bad[first];
    while (first && used_rows + 1 + bad[first - 1] <= available) {
        used_rows += 1 + bad[--first];
    }
    for (int f = first, row = y + 2; f < g->form_count && row < y + h - 3; f++, row++) {
        bool on = f == g->form_field;
        enum page_field_kind kind = d->kind(g, f);
        const char *value = g->form_value[f], *empty = d->empty ? d->empty(f) : NULL;
        const char *shown = value[0] ? value : empty ? empty : "";
        bool has_browse = g->page == PAGE_PROCESS && f == FORM_WORKING && width > 18;
        int field_w = has_browse ? width - 12 : width;
        mux_put(m, row, x + 2, label, d->label(g, f), on ? &ST_HEAD : &ST_BOX);
        if (on) comp_fill(m->comp, row, x + 2 + label, field_w, &ST_NB_EDIT);
        if (on && kind == PAGE_TEXT) /* empty: what empty means, with the cursor at its start */
            mux_field_draw(m, want, row, x + 2 + label, field_w, shown, value[0] ? g->form_cursor : 0, &ST_NB_EDIT);
        else
            mux_put(m, row, x + 2 + label, field_w, shown,
                    on ? &ST_NB_EDIT : kind == PAGE_FIXED || !value[0] ? &ST_BOX_DIM : &ST_BOX);
        if (has_browse) {
            int bx = x + 2 + label + field_w + 1;
            const char *blbl = "[ Browse\u2026 ]";
            int bw = mux_text_cols(blbl);
            mux_put(m, row, bx, bw, blbl, on ? &ST_KEY : &ST_BOX_DIM);
            g->form_browse_rect = (struct folder_rect){row, bx, bw, 1};
            want->mouse = BACKMUX_MOUSE_DRAG;
        }
        if (bad[f] && row + 1 < y + h - 3) {
            char line[170];
            snprintf(line, sizeof(line), "! %.166s", why[f]);
            int indent = width < 24 ? 0 : label;
            mux_put(m, ++row, x + 2 + indent, w - 4 - indent, line, &ST_BAD);
        }
    }
    const char *about = d->hint ? d->hint(m, g->form_field, hint, sizeof(hint)) : NULL;
    const char *error = available == 1 && bad[g->form_field] ? why[g->form_field] : g->status;
    mux_put(m, y + h - 3, x + 2, w - 4, error[0] ? error : about ? about : "", error[0] ? &ST_BAD : &ST_BOX_DIM);
    bool choice_here = d->kind(g, g->form_field) == PAGE_CHOICE;
    if (g->page != PAGE_LAYOUT && w < 55) {
        const char *action = choice_here ? "Space" : g->page == PAGE_PROCESS &&
                             g->form_field == FORM_WORKING ? "Ctrl-O" : "Ctrl-U";
        char keys[48];
        snprintf(keys, sizeof(keys), "Tab  %s  Enter Save Esc", action);
        mux_put(m, y + h - 2, x + 2, w - 4, keys, &ST_KEY);
        return;
    }
    int used = 0;
    const char *keys[][2] = {{"Up/Down", "Field"}, {"Space", "Change"}, {"Ctrl-O", "Browse"}, {"Ctrl-U", "Clear"}, {"Enter", "Save"}, {"Esc", "Cancel"}};
    if (g->page == PAGE_LAYOUT) {
        bool choice = d->kind(g, g->form_field) == PAGE_CHOICE;
        if (g->page_fixed) {
            mux_put(m, y + h - 2, x + 2, w - 4, "Esc Close", &ST_KEY);
            return;
        }
        if (w < 40) {
            mux_put(m, y + h - 2, x + 2, w - 4, choice ? "Space  Enter Save  Esc" : "Tab  Enter Save  Esc", &ST_KEY);
            return;
        }
        if (w < 55) keys[0][0] = "Tab";
        if (choice) keys[1][1] = "Zone";
        choices = choice;
    }
    for (size_t i = 0; i < sizeof(keys) / sizeof(*keys); i++) {
        if (g->page == PAGE_LAYOUT && ((i == 0 && choices && w < 52) || (i == 3 && (choices || w < 55)))) continue;
        if (i == 1 && !choices) continue;
        if (i == 2 && !(g->page == PAGE_PROCESS && g->form_field == FORM_WORKING)) continue;
        used += mux_put(m, y + h - 2, x + 2 + used, w - 4 - used, keys[i][0], &ST_KEY) + 1;
        used += mux_put(m, y + h - 2, x + 2 + used, w - 4 - used, keys[i][1], &ST_BOX_DIM) + 2;
    }
}
