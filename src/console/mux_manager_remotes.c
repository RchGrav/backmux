/* console/mux_manager_remotes.c - the Record Manager's Remotes tab
 * (docs/linked-workspaces.md, section 11, rules 5 and 6): the remote
 * machines kept here (backmux remote add), then the machines that link
 * this one without an entry here (<store>/links/NAME.from). Link, unlink and check run
 * apart from the terminal while the details line shows their result. */
#include "mux_page.h"
#include "mux_links.h"
#include "backmux/app_record_index.h"

#include <dirent.h>

/* The machines that link this one and have no entry here. */
static int linking_here(const struct mux *m, char names[][ALIAS_MAX_LEN + 1], int max) {
    char dir[BACKMUX_PATH_MAX];
    struct backmux_remote r;
    const char *home = backmux_console_home();
    int n = 0;
    if (backmux_checked_snprintf(dir, sizeof(dir), "%s/links", m->store->base) != 0) return 0;
    DIR *d = opendir(dir);
    for (struct dirent *e; d && n < max && (e = readdir(d));) {
        size_t len = strlen(e->d_name);
        if (len <= 5 || len - 5 > ALIAS_MAX_LEN || strcmp(e->d_name + len - 5, ".from") != 0) continue;
        snprintf(names[n], ALIAS_MAX_LEN + 1, "%.*s", (int)(len - 5), e->d_name);
        if (backmux_valid_alias(names[n]) && !(home && backmux_remote_find(home, names[n], &r) == 0)) n++;
    }
    if (d) closedir(d);
    return n;
}

static const char *home_dir(void) {
    return backmux_console_home();
}

void mux_manager_add_remotes(struct mux *m, struct backmux_session_item **items, int **kinds, size_t *count) {
    if (m->panel) return;
    struct backmux_remote machines[BACKMUX_REMOTE_MAX];
    char others[BACKMUX_REMOTE_MAX][ALIAS_MAX_LEN + 1];
    const char *home = home_dir();
    int nr = home ? backmux_remotes_read(home, machines, BACKMUX_REMOTE_MAX) : 0, no = linking_here(m, others, BACKMUX_REMOTE_MAX);
    if (nr < 0) nr = 0;
    if (!nr && !no) return;
    size_t total = *count + (size_t)nr + (size_t)no;
    struct backmux_session_item *grown = realloc(*items, total * sizeof(*grown));
    if (grown) *items = grown;
    int *kinds_grown = grown ? realloc(*kinds, total * sizeof(*kinds_grown)) : NULL;
    if (!kinds_grown) return;
    *kinds = kinds_grown;
    for (int i = 0; i < nr + no; i++) {
        struct backmux_session_item *item = &grown[*count + (size_t)i];
        memset(item, 0, sizeof(*item));
        snprintf(item->name, sizeof(item->name), "%.*s", ALIAS_MAX_LEN, i < nr ? machines[i].name : others[i - nr]);
        kinds_grown[*count + (size_t)i] = MUX_MANAGER_REMOTE;
    }
    *count = total;
}

bool mux_manager_on_remote(const struct mux *m) {
    const struct mux_manager *g = m->manager;
    return g->count && g->kinds[g->selected] == MUX_MANAGER_REMOTE;
}

/* The machine's entry here; false for a machine that only links this one. */
static bool entry_of(const char *name, struct backmux_remote *r) {
    const char *home = home_dir();
    return home && backmux_remote_find(home, name, r) == 0;
}

void mux_manager_remote_command(const char *name, char *out, size_t n) {
    struct backmux_remote r;
    snprintf(out, n, "%s", entry_of(name, &r) ? r.command : "");
}

static const char *cached_state_label(const char *s) {
    if (!s || !s[0]) return "Unknown";
    if (!strcmp(s, "Remote")) return "Remote";
    if (!strcmp(s, "Sign-in")) return "Sign-in";
    if (!strcmp(s, "Unreachable")) return "Unreachable";
    if (!strcmp(s, "Connecting")) return "Connecting";
    if (!strcmp(s, "Linked")) return "Linked";
    return "Unknown";
}

const char *mux_manager_remote_state(const struct mux *m, const char *name) {
    struct bm_record_index *idx = mux_record_index_get(m);
    struct bm_remote_row row = {0};
    if (idx && bm_record_index_remote_find(idx, name, &row)) return cached_state_label(row.state);
    if (idx && bm_record_index_generation(idx) > 0) return "Unknown";
    struct backmux_remote r;
    if (entry_of(name, &r) && !r.linked) return "Remote";
    char status[64];
    backmux_link_status(m->store, name, status, sizeof(status));
    if (!strncmp(status, "needs sign-in", 13)) return "Sign-in";
    if (!strncmp(status, "unreachable", 11)) return "Unreachable";
    if (!strcmp(status, "connecting")) return "Connecting";
    return !strcmp(status, "linked") ? "Linked" : "Unknown";
}

int mux_manager_remote_color(const struct mux *m, const char *name) {
    struct bm_record_index *idx = mux_record_index_get(m);
    struct bm_remote_row row = {0};
    if (idx && bm_record_index_remote_find(idx, name, &row)) return row.color;
    if (idx && bm_record_index_generation(idx) > 0) return 0;
    const char *home = home_dir();
    struct backmux_remote r;
    int color = home ? backmux_remote_color_get(home, name) : -1;
    if (color < 0) color = entry_of(name, &r) ? r.color : 0;
    return color;
}

void mux_manager_remote_text(const struct mux *m, char *text, size_t size) {
    const struct mux_manager *g = m->manager;
    const char *name = g->items[g->selected].name, *home = home_dir();
    struct bm_record_index *idx = mux_record_index_get(m);
    struct bm_remote_row row = {0};
    if (idx && bm_record_index_remote_find(idx, name, &row)) {
        const char *said = row.said ? row.said : "";
        const char *cmd = row.has_entry && row.command ? row.command : "Links this machine";
        snprintf(text, size, "%s%s%s, %s", said, said[0] ? ". " : "", cmd,
                 backmux_remote_color_name(row.color));
        return;
    }
    struct backmux_remote r;
    char said[160] = "";
    bool entry = entry_of(name, &r);
    int color = home ? backmux_remote_color_get(home, name) : -1;
    if (color < 0) color = entry ? r.color : 0;
    mux_links_said(m, name, said, sizeof(said));
    /* the last action's result first: the command can be long */
    snprintf(text, size, "%s%s%s, %s", said, said[0] ? ". " : "", entry ? r.command : "Links this machine",
             backmux_remote_color_name(color));
}

/* backmux remote rename: the machine keeps its row, under the new name. */
static void rename_typed(struct mux *m) {
    struct mux_manager *g = m->manager;
    char old[ALIAS_MAX_LEN + 1], name[ALIAS_MAX_LEN + 1];
    snprintf(old, sizeof(old), "%s", g->rename_from);
    snprintf(name, sizeof(name), "%.*s", ALIAS_MAX_LEN, g->input);
    char *next = name;
    if (!mux_machine_edit(m, BM_MACHINE_RENAME, old, 1, &next)) return;
    if (!g->status[0]) snprintf(g->status, sizeof(g->status), "Renamed %s to %s.", old, name);
    mux_manager_reread(m);
    for (size_t i = 0; i < g->count; i++)
        if (g->kinds[i] == MUX_MANAGER_REMOTE && !strcmp(g->items[i].name, name)) g->selected = i;
}

static void next_color(struct mux *m, const char *name) {
    struct mux_manager *g = m->manager;
    struct backmux_remote r;
    const char *home = home_dir();
    int color = home ? backmux_remote_color_get(home, name) : -1;
    if (color < 0) color = entry_of(name, &r) ? r.color : 0;
    color = (color + 1) % BACKMUX_REMOTE_COLORS;
    if (!home || backmux_remote_color_put(home, name, color) != 0)
        snprintf(g->status, sizeof(g->status), "Cannot save the color: %s", strerror(errno));
    else {
        snprintf(g->status, sizeof(g->status), "%s is %s now.", name, backmux_remote_color_name(color));
        mux_manager_reread(m);
    }
}

bool mux_manager_remote_key(struct mux *m, const unsigned char *key, size_t len) {
    struct mux_manager *g = m->manager;
    if (g->renaming) { /* typing a new name: a text field (mux_field.h) */
        if (len == 1 && (key[0] == '\r' || key[0] == '\n')) {
            g->renaming = false;
            if (g->input[0] && strcmp(g->input, g->rename_from)) rename_typed(m);
        } else {
            (void)mux_field_key(g->input, sizeof(g->input) - 1, &g->cursor, key, len, NULL);
        }
        return true;
    }
    if (len != 1) return false;
    if (key[0] == 'n') { /* the remote machine page, empty (mux_form_remote.c) */
        g->removing = false;
        mux_form_remote_open(m, true);
        return true;
    }
    if (!mux_manager_on_remote(m)) return false;
    char name[ALIAS_MAX_LEN + 1];
    snprintf(name, sizeof(name), "%s", g->items[g->selected].name);
    struct backmux_remote r;
    bool entry = entry_of(name, &r), removing = g->removing;
    g->removing = false;
    g->status[0] = '\0';
    if (key[0] == '\r' || key[0] == '\n') { /* the machine's processes */
        snprintf(g->filter, sizeof(g->filter), "@%.*s", (int)sizeof(g->filter) - 2, name);
        g->filter_cursor = strlen(g->filter);
        mux_manager_open_tab(m, TAB_RUNNING);
        mux_manager_apply_filter(m, NULL);
    } else if (key[0] == 'o') {
        next_color(m, name);
    } else if (key[0] == 'e') {
        mux_form_remote_open(m, false);
    } else if (key[0] == 'r') {
        g->renaming = true;
        snprintf(g->rename_from, sizeof(g->rename_from), "%s", name);
        snprintf(g->input, sizeof(g->input), "%s", name), g->cursor = strlen(g->input);
        snprintf(g->status, sizeof(g->status), "New name for %s, then Enter.", name);
    } else if (!entry && (key[0] == 'l' || key[0] == 'c' || key[0] == 'd')) {
        snprintf(g->status, sizeof(g->status), "%s links this machine: change its link there.", name);
    } else if (key[0] == 'l' || key[0] == 'c') {
        char *args[] = {"remote", key[0] == 'c' ? "check" : r.linked ? "unlink" : "link", name, NULL};
        bool started = mux_links_run_apart(m, args, name);
        snprintf(g->status, sizeof(g->status), started ? "Requested remote %s %s." : "Could not start remote %s %s.",
                 args[1], name);
    } else if (key[0] == 'd' && !removing) {
        g->removing = true;
        snprintf(g->status, sizeof(g->status), "Press d or Delete again to remove %s. Its processes keep running.", name);
    } else if (key[0] == 'd') {
        if (mux_machine_edit(m, BM_MACHINE_REMOVE, name, 0, NULL)) snprintf(g->status, sizeof(g->status), "Removed %s.", name);
        mux_manager_reread(m);
    }
    return true;
}
