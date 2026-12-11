/* console/mux_form_process.c - the process record page (Running, Ended and
 * Saved: e; mux_page.h): a record's launch settings, one field each, saved
 * with backmux manager set or unset for each field that changed, the name
 * last, so a refused setting leaves the record under the name it had.
 *
 * Working folder: empty is the active pane's current folder at each launch
 * (unset working); ~/ is the home folder. Arguments are typed as a shell
 * reads them, without expansion: "two words" is one argument
 * (backmux_split_words), saved with set args -- WORD.... Shell: Off, or the
 * shell the program is typed into (set shell=), one backmux_shells_list
 * offers. Environment (the -e overrides, by name) and Machine (--host) are
 * shown: no setting changes them. */
#include "mux_page.h"

#define MAX_ARGS 60 /* words saved through set args --, within mux_manager_run's */

static const char *const labels[FORM_FIELDS] = {
    [FORM_NAME] = "Name", [FORM_SHELL] = "Shell", [FORM_PROGRAM] = "Program", [FORM_ARGS] = "Arguments",
    [FORM_WORKING] = "Working folder", [FORM_SOURCE] = "Environment source", [FORM_MULTI] = "Multiple instances",
    [FORM_ENV] = "Environment", [FORM_MACHINE] = "Machine",
};
static const char *const keys[FORM_FIELDS] = {
    [FORM_NAME] = "name", [FORM_SHELL] = "shell", [FORM_PROGRAM] = "program", [FORM_ARGS] = "args",
    [FORM_WORKING] = "working", [FORM_SOURCE] = "source", [FORM_MULTI] = "multi",
};

static int count(const struct mux_manager *g) { return g->form_value[FORM_MACHINE][0] ? FORM_FIELDS : FORM_MACHINE; }

static const char *label(const struct mux_manager *g, int f) {
    (void)g;
    return labels[f];
}

static enum page_field_kind kind(const struct mux_manager *g, int f) {
    if (f == FORM_ENV || f == FORM_MACHINE || (f == FORM_SHELL && g->form_value[FORM_MACHINE][0])) return PAGE_FIXED;
    return f == FORM_SHELL || f == FORM_MULTI ? PAGE_CHOICE : PAGE_TEXT;
}

static const char *empty(int f) {
    return f == FORM_WORKING ? "Active pane" : f == FORM_SOURCE || f == FORM_ENV ? "None" : NULL;
}

/* Off, then each shell offered, then Off. */
static void next(struct mux *m, int f, char *value) {
    (void)m;
    if (f == FORM_MULTI) {
        snprintf(value, BACKMUX_PATH_MAX, "%s", strcmp(value, "On") ? "On" : "Off");
        return;
    }
    char shells[32][BACKMUX_PATH_MAX];
    int n = backmux_shells_list(shells, 32), at = -1;
    for (int i = 0; i < n; i++)
        if (!strcmp(shells[i], value)) at = i;
    snprintf(value, BACKMUX_PATH_MAX, "%s", at + 1 < n ? shells[at + 1] : "Off");
}

/* value with ~ or ~/ at its start as the home folder. */
static void expanded(const char *value, char *out, size_t n) {
    const char *home = backmux_console_home();
    if (home && value[0] == '~' && (value[1] == '/' || !value[1])) snprintf(out, n, "%s%s", home, value + 1);
    else snprintf(out, n, "%s", value);
}

static bool check(struct mux *m, int f, char *why, size_t n) {
    struct mux_manager *g = m->manager;
    const char *value = g->form_value[f];
    char path[BACKMUX_PATH_MAX], **words = NULL;
    struct stat st;
    int nw = 0;
    switch (f) {
    case FORM_NAME:
        if (!value[0] && !g->form_before[f][0]) return true;
        if (!mux_page_name_ok(value, why, n)) return false;
        if (strcmp(value, g->form_before[f]) && backmux_run_name_exists(m->store, value, g->page_of) == 1)
            return mux_page_refuse(why, n, "another process or an inbox has this name");
        return true;
    case FORM_PROGRAM:
        if (!value[0]) return mux_page_refuse(why, n, "a program is needed");
        if (backmux_find_binary_path(value, path, sizeof(path)) == 0) return true;
        return mux_page_refuse(why, n, errno == EACCES ? "not executable: %s" : "not found as a path or on PATH: %s", value);
    case FORM_ARGS:
        if (backmux_split_words(value, &words, &nw) != 0) return mux_page_refuse(why, n, "a quote is not closed");
        backmux_free_argv_alloc(words, nw);
        return nw <= MAX_ARGS || mux_page_refuse(why, n, "more than %d arguments: backmux set NAME args -- takes them", MAX_ARGS);
    case FORM_WORKING:
    case FORM_SOURCE:
        if (!value[0]) return true;
        expanded(value, path, sizeof(path));
        if (stat(path, &st) == 0 && (f == FORM_WORKING ? S_ISDIR(st.st_mode) : S_ISREG(st.st_mode))) return true;
        return mux_page_refuse(why, n, "%s: %s", f == FORM_WORKING ? "not a folder" : "not a file", path);
    default:
        return true;
    }
}

static const char *hint(struct mux *m, int f, char *buf, size_t n) {
    (void)buf, (void)n;
    switch (f) {
    case FORM_SHELL:
        return m->manager->form_value[FORM_MACHINE][0] ? NULL : "The program runs in this shell, and its prompt stays. Space changes it.";
    case FORM_ARGS: return "Typed as a shell reads them: \"two words\" is one argument.";
    case FORM_WORKING: return "Empty: the active pane's current folder at each launch. Press Ctrl-O or click Browse to pick a folder.";
    case FORM_SOURCE: return "A file the terminal's shell sources when it starts.";
    case FORM_MULTI: return "On: each launch starts a new process. Space changes it.";
    default: return NULL;
    }
}

/* backmux manager set ID args -- WORD..., or unset ID args with none. */
static bool save_args(struct mux *m, const char *id) {
    char **words = NULL, *args[MAX_ARGS + 8] = {"manager", "set", (char *)id, "args", "--"};
    int nw = 0, k = 5;
    if (backmux_split_words(m->manager->form_value[FORM_ARGS], &words, &nw) != 0) return false;
    if (!nw) args[1] = "unset", k = 4;
    for (int i = 0; i < nw && k < MAX_ARGS + 6; i++) args[k++] = words[i];
    args[k] = NULL;
    bool ok = mux_page_run(m, FORM_ARGS, args);
    backmux_free_argv_alloc(words, nw);
    return ok;
}

static bool save(struct mux *m) {
    struct mux_manager *g = m->manager;
    char id[ID_STR_LEN], assign[BACKMUX_PATH_MAX + 16], value[BACKMUX_PATH_MAX];
    snprintf(id, sizeof(id), "%.*s", ID_STR_LEN - 1, g->page_of);
    static const int order[] = {FORM_PROGRAM, FORM_ARGS, FORM_WORKING, FORM_SOURCE, FORM_MULTI, FORM_SHELL, FORM_NAME};
    for (size_t i = 0; i < sizeof(order) / sizeof(*order); i++) {
        int f = order[i];
        if (!strcmp(g->form_value[f], g->form_before[f])) continue;
        if (f == FORM_ARGS) {
            if (!save_args(m, id)) return false;
        } else {
            expanded(g->form_value[f], value, sizeof(value));
            if (f == FORM_MULTI) snprintf(value, sizeof(value), "%s", !strcmp(g->form_value[f], "On") ? "on" : "off");
            bool unset = (!value[0] && f != FORM_NAME && f != FORM_PROGRAM) || (f == FORM_SHELL && !strcmp(value, "Off"));
            snprintf(assign, sizeof(assign), "%s=%s", keys[f], value);
            char *args[] = {"manager", unset ? "unset" : "set", id, unset ? (char *)keys[f] : assign, NULL};
            if (!mux_page_run(m, f, args)) return false;
        }
        memcpy(g->form_before[f], g->form_value[f], sizeof(g->form_before[f]));
    }
    snprintf(g->status, sizeof(g->status), "Saved the launch settings.");
    mux_manager_refresh(m, id);
    return true;
}

const struct page_def mux_page_process = {"process record", count, label, kind, empty, next, check, hint, save};

/* Opens the page on the selected record, filled from its launch recipe. */
void mux_manager_form_open(struct mux *m) {
    struct mux_manager *g = m->manager;
    struct backmux_run_record r;
    char path[BACKMUX_PATH_MAX];
    const struct backmux_session_item *item = &g->items[g->selected];
    if (backmux_load_record_by_id(m->store->record_dir, item->id, &r, path, sizeof(path)) != 0) {
        snprintf(g->status, sizeof(g->status), "Could not read the process record.");
        return;
    }
    char (*v)[BACKMUX_PATH_MAX] = g->form_value;
    memset(g->form_value, 0, sizeof(g->form_value));
    snprintf(v[FORM_NAME], sizeof(v[FORM_NAME]), "%s", r.has_name ? r.name : "");
    snprintf(v[FORM_SHELL], sizeof(v[FORM_SHELL]), "%s", r.recipe.has_shell ? r.recipe.shell : "Off");
    snprintf(v[FORM_PROGRAM], sizeof(v[FORM_PROGRAM]), "%s",
             r.recipe.has_executable ? r.recipe.executable : r.recipe.argc > 0 ? r.recipe.argv[0] : "");
    if (r.recipe.argc > 1 && backmux_format_argv_human(v[FORM_ARGS], sizeof(v[FORM_ARGS]), r.recipe.argc - 1, r.recipe.argv + 1) != 0)
        v[FORM_ARGS][0] = '\0';
    if (r.recipe.explicit_working && r.recipe.has_working) snprintf(v[FORM_WORKING], sizeof(v[FORM_WORKING]), "%s", r.recipe.working);
    if (r.recipe.has_env_source) snprintf(v[FORM_SOURCE], sizeof(v[FORM_SOURCE]), "%s", r.recipe.env_source);
    snprintf(v[FORM_MULTI], sizeof(v[FORM_MULTI]), "%s", r.recipe.allow_multi ? "On" : "Off");
    size_t used = 0; /* by name: a value can be a secret (info shows none either) */
    for (int i = 0; i < r.recipe.envc && used < sizeof(v[FORM_ENV]); i++)
        used += (size_t)snprintf(v[FORM_ENV] + used, sizeof(v[FORM_ENV]) - used, "%s%.*s", i ? ", " : "",
                                 (int)strcspn(r.recipe.env[i], "="), r.recipe.env[i]);
    if (r.recipe.has_host) snprintf(v[FORM_MACHINE], sizeof(v[FORM_MACHINE]), "%s", r.recipe.host);
    backmux_free_run_record(&r);
    snprintf(g->page_of, sizeof(g->page_of), "%s", item->id);
    int k = g->kinds[g->selected];
    snprintf(g->page_state, sizeof(g->page_state), "%s%s",
             k == PK_TTY || k == PK_SCROLL ? "Running" : item->lost ? "Lost" : "Ended",
             item->saved ? " · Saved" : "");
    g->form_count = count(g);
    mux_page_opened(m, PAGE_PROCESS);
}
