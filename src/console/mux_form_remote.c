/* console/mux_form_remote.c - the remote machine page (Remotes: e on a
 * machine, n for a new one; mux_page.h): its name, the command that reaches
 * it, and its color. A save runs backmux remote add for a new machine or a
 * changed command, remote color, and remote rename last; then remote check
 * runs apart from the terminal, and the Remotes tab shows its answer. The
 * machine is saved either way, so one that is off can be added. A machine
 * that links this one has no command here: its page changes its name and
 * color. */
#include "mux_page.h"
#include "mux_links.h"

enum { R_NAME, R_COMMAND, R_COLOR, R_FIELDS };
static const char *const labels[R_FIELDS] = {"Name", "Command", "Color"};

static int count(const struct mux_manager *g) {
    (void)g;
    return R_FIELDS;
}

static const char *label(const struct mux_manager *g, int f) {
    (void)g;
    return labels[f];
}

static enum page_field_kind kind(const struct mux_manager *g, int f) {
    return f == R_COLOR ? PAGE_CHOICE : f == R_COMMAND && g->page_fixed ? PAGE_FIXED : PAGE_TEXT;
}

static int color_of(const char *name) {
    for (int c = 0; c < BACKMUX_REMOTE_COLORS; c++)
        if (!strcmp(backmux_remote_color_name(c), name)) return c;
    return 0;
}

static void next(struct mux *m, int f, char *value) {
    (void)m, (void)f;
    snprintf(value, BACKMUX_PATH_MAX, "%s", backmux_remote_color_name((color_of(value) + 1) % BACKMUX_REMOTE_COLORS));
}

static bool check(struct mux *m, int f, char *why, size_t n) {
    struct mux_manager *g = m->manager;
    const char *value = g->form_value[f], *home = backmux_console_home();
    struct backmux_remote other;
    char **words = NULL, path[BACKMUX_PATH_MAX];
    int nw = 0;
    if (f == R_NAME) {
        if (!mux_page_name_ok(value, why, n)) return false;
        if (strcmp(value, g->page_of) && home && backmux_remote_find(home, value, &other) == 0)
            return mux_page_refuse(why, n, "another machine has this name");
        return true;
    }
    if (f != R_COMMAND || g->page_fixed) return true;
    if (backmux_split_words(value, &words, &nw) != 0) return mux_page_refuse(why, n, "a quote is not closed");
    bool found = nw > 0 && backmux_find_binary_path(words[0], path, sizeof(path)) == 0;
    if (nw > 0 && !found) snprintf(path, sizeof(path), "%s", words[0]);
    backmux_free_argv_alloc(words, nw);
    if (!nw) return mux_page_refuse(why, n, "a command is needed, such as ssh user@host");
    return found || mux_page_refuse(why, n, "not found on PATH: %s", path);
}

static const char *hint(struct mux *m, int f, char *buf, size_t n) {
    (void)m, (void)buf, (void)n;
    return f == R_COMMAND ? "It runs the shell command given as its last word, as ssh does."
           : f == R_COLOR ? "Its panes' and rows' color. Space changes it."
                          : "backmux NAME opens its shell, unless a program has that name.";
}

/* backmux remote add NAME -- COMMAND..., the refusal under field. */
static bool save_command(struct mux *m, const char *name, int field) {
    char **words = NULL, *args[64] = {"remote", "add", (char *)name, "--"};
    int nw = 0, k = 4;
    if (backmux_split_words(m->manager->form_value[R_COMMAND], &words, &nw) != 0) return false;
    for (int i = 0; i < nw && k < 63; i++) args[k++] = words[i];
    args[k] = NULL;
    bool ok = mux_page_run(m, field, args);
    backmux_free_argv_alloc(words, nw);
    return ok;
}

static bool save(struct mux *m) {
    struct mux_manager *g = m->manager;
    char name[ALIAS_MAX_LEN + 1], old[ALIAS_MAX_LEN + 1];
    snprintf(name, sizeof(name), "%.*s", ALIAS_MAX_LEN, g->form_value[R_NAME]);
    snprintf(old, sizeof(old), "%.*s", ALIAS_MAX_LEN, g->page_of[0] ? g->page_of : name);
    bool added = !g->page_of[0], commanded = !g->page_fixed && strcmp(g->form_value[R_COMMAND], g->form_before[R_COMMAND]);
    if ((added || commanded) && !save_command(m, old, added ? R_NAME : R_COMMAND)) return false;
    if (added) snprintf(g->page_of, sizeof(g->page_of), "%s", name); /* added: Esc now leaves it saved */
    if (strcmp(g->form_value[R_COLOR], g->form_before[R_COLOR])) {
        char *args[] = {"remote", "color", old, g->form_value[R_COLOR], NULL};
        if (!mux_page_run(m, R_COLOR, args)) return false;
    }
    if (strcmp(name, old)) {
        char *args[] = {"remote", "rename", old, name, NULL};
        if (!mux_page_run(m, R_NAME, args)) return false;
    }
    if (added || commanded) {
        char *args[] = {"remote", "check", name, NULL};
        mux_links_run_apart(m, args, name);
        snprintf(g->status, sizeof(g->status), "%s %s. Checking it...", added ? "Added" : "Saved", name);
    } else {
        snprintf(g->status, sizeof(g->status), "Saved %s.", name);
    }
    mux_manager_reread(m);
    for (size_t i = 0; i < g->count; i++)
        if (g->kinds[i] == MUX_MANAGER_REMOTE && !strcmp(g->items[i].name, name)) g->selected = i;
    return true;
}

const struct page_def mux_page_remote = {"remote machine", count, label, kind, NULL, next, check, hint, save};

void mux_form_remote_open(struct mux *m, bool new_machine) {
    struct mux_manager *g = m->manager;
    struct backmux_remote r, list[BACKMUX_REMOTE_MAX];
    const char *home = backmux_console_home();
    memset(g->form_value, 0, sizeof(g->form_value));
    g->page_fixed = false;
    int color = 0;
    if (new_machine) { /* the color its place in the list gives it */
        int n = home ? backmux_remotes_read(home, list, BACKMUX_REMOTE_MAX) : 0;
        color = n > 0 ? n % BACKMUX_REMOTE_COLORS : 0;
        g->page_of[0] = '\0';
        snprintf(g->page_state, sizeof(g->page_state), "New");
    } else {
        const char *name = g->items[g->selected].name;
        bool entry = home && backmux_remote_find(home, name, &r) == 0;
        snprintf(g->page_of, sizeof(g->page_of), "%s", name);
        snprintf(g->form_value[R_NAME], sizeof(g->form_value[R_NAME]), "%s", name);
        snprintf(g->form_value[R_COMMAND], sizeof(g->form_value[R_COMMAND]), "%s", entry ? r.command : "Links this machine");
        g->page_fixed = !entry;
        color = home ? backmux_remote_color_get(home, name) : -1;
        if (color < 0) color = entry ? r.color : 0;
        snprintf(g->page_state, sizeof(g->page_state), "%s", mux_manager_remote_state(m, name));
    }
    snprintf(g->form_value[R_COLOR], sizeof(g->form_value[R_COLOR]), "%s", backmux_remote_color_name(color));
    g->form_count = R_FIELDS;
    mux_page_opened(m, PAGE_REMOTE);
}
