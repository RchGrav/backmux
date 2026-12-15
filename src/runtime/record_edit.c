#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/runtime.h"
#include "backmux/runtime_internal.h"
#include "backmux/core.h"
#include "backmux/access.h"
#include "backmux/platform.h"
#include "backmux/store.h"
#include "backmux/app.h"

/* On first save, retain a foreground program and its hosting shell so
 * recall can launch the program inside that shell. */
static void take_workload(struct backmux_run_record *r) {
    const struct backmux_term_state *t = &r->term;
    char shell[BACKMUX_PATH_MAX], program[BACKMUX_PATH_MAX];
    if (r->recipe.has_shell || r->recipe.has_host || !r->has_term || !t->hosting_shell || strcmp(t->foreground, "workload") ||
        t->workload_argc < 1 || !t->workload_argv || !t->workload_argv[0] || t->argc < 1 ||
        backmux_find_binary_path(t->exe[0] ? t->exe : t->argv[0], shell, sizeof(shell)) != 0)
        return;
    char **copy = calloc((size_t)t->workload_argc + 1, sizeof(*copy));
    int n = 0;
    while (copy && n < t->workload_argc && (copy[n] = strdup(t->workload_argv[n] ? t->workload_argv[n] : ""))) n++;
    if (!copy || n < t->workload_argc) {
        backmux_free_argv_alloc(copy, n);
        return;
    }
    r->recipe.has_executable = backmux_find_binary_path(copy[0], program, sizeof(program)) == 0;
    snprintf(r->recipe.executable, sizeof(r->recipe.executable), "%s", r->recipe.has_executable ? program : "");
    snprintf(r->recipe.shell, sizeof(r->recipe.shell), "%s", shell);
    r->recipe.has_shell = r->recipe.explicit_command = true;
    backmux_free_argv_alloc(r->recipe.argv, r->recipe.argc);
    r->recipe.argv = copy;
    r->recipe.argc = n;
}

/* Keep the name check, record rewrite and public index under the same lock
 * as the exit stamp. Layout copies are updated after releasing that lock. */
static int edit_locked(const struct backmux_resolved_target *t, const char *name, struct bm_record_edit *out) {
    const struct backmux_store *store = &t->store;
    if (name) {
        int exists = backmux_run_name_exists(store, name, t->id);
        if (exists) return exists > 0 ? BACKMUX_EXIT_NAME_TAKEN : 4;
    }
    char path[BACKMUX_PATH_MAX];
    struct backmux_run_record r;
    if (backmux_load_record_by_id(store->record_dir, t->id, &r, path, sizeof(path)))
        return errno == ENOENT ? 5 : 4;
    int rc = 4;
    out->changed = name ? !r.has_name || strcmp(r.name, name) != 0 : !r.saved;
    if (out->changed) {
        if (!r.recipe.argv || !r.recipe.argc) goto done;
        if (name) {
            snprintf(r.name, sizeof(r.name), "%s", name);
            r.has_name = true;
        } else {
            r.saved = true;
            take_workload(&r);
        }
        if (backmux_write_record_atomic(store->record_dir, &r, r.recipe.argc, r.recipe.argv, NULL, 0)) {
            rc = 1;
            goto done;
        }
    }
    memcpy(out->process, r.id, sizeof(out->process));
    if (r.has_name) snprintf(out->name, sizeof(out->name), "%s", r.name);
    out->saved = r.saved;
    out->system_store = store->kind == STORE_SYSTEM_MANAGED;
    if (out->system_store) out->index_write_failed = backmux_write_public_index_atomic(store, &r, NULL) != 0;
    rc = 0;
done:
    backmux_free_run_record(&r);
    return rc;
}

static int edit_selected(const struct backmux_invocation *inv, const struct backmux_resolved_target *t,
                         const char *name, struct bm_record_edit *out) {
    /* Terminal refresh acquires the store lock itself. */
    if (!name && backmux_refresh_terminal(t->store.record_dir, t->id)) return 7;
    int fd = backmux_store_lock(t->store.record_dir);
    if (fd < 0) return 4;
    int rc = edit_locked(t, name, out);
    int err = errno;
    /* Serialize layout copies with unsave and purge. */
    if (!rc && !name) {
        char buf[BACKMUX_PATH_MAX];
        out->layout_write_failures = backmux_layouts_drop_record(backmux_inv_home(inv, buf, sizeof(buf)), t->id);
    }
    backmux_store_unlock(fd);
    errno = err;
    return rc;
}

int bm_process_edit(const char *directory, bool system_allowed, const char *token, const char *name,
                    bm_record_admit admit, void *context, struct bm_record_edit *out) {
    if (!out) return 3;
    if (name && bm_process_name_reserved(name)) return 8;
    if (name && !backmux_valid_alias(name)) return 9;
    struct backmux_invocation inv;
    struct backmux_resolved_target t;
    int rc = backmux_select_record(directory, system_allowed, token, false, &inv, &t);
    if (rc) return rc;
    *out = (struct bm_record_edit){0};
    if (bm_process_store_id(t.store.base, out->store, sizeof(out->store))) return 4;
    if (admit && !admit(context)) return 10;
    return edit_selected(&inv, &t, name, out);
}

static int edit_action(const struct backmux_invocation *inv, const struct backmux_store *user,
                       const struct backmux_store *system, const char *token, const char *name) {
    struct backmux_resolved_target t;
    bool hit;
    int rc = backmux_resolve_single(inv, user, system, "inspect", name ? "rename" : "save", token, &t, &hit);
    if (!hit) return rc ? rc : backmux_report_not_found(token);
    if (t.requires_root) return backmux_report_requires_root(t.id);
    struct bm_record_edit out = {0};
    rc = edit_selected(inv, &t, name, &out);
    switch (rc) {
    case 0:
        if (!name) backmux_sig_note(inv, "Saved %s (%s).\n", out.name[0] ? out.name : out.process, out.process);
        if (out.index_write_failed) backmux_sig_note(inv, "backmux: could not update the public process index.\n");
        if (out.layout_write_failures) backmux_sig_note(inv, "backmux: could not update every matching layout.\n");
        return 0;
    case BACKMUX_EXIT_NAME_TAKEN:
        fprintf(stderr, "backmux: error: process name '%s' already exists\n", name);
        return rc;
    case 7:
        fprintf(stderr, "backmux: error: cannot save %s: its terminal's state could not be written: %s\n",
                token, strerror(errno));
        return 1;
    case 1:
        fprintf(stderr, "backmux: failed to write %s process record: %s\n", name ? "renamed" : "saved", strerror(errno));
        return 1;
    default:
        fprintf(stderr, "backmux: error: failed to load process record for %s\n", t.id);
        return rc;
    }
}

int backmux_cmd_rename_action(const struct backmux_invocation *inv, const struct backmux_store *user,
                              const struct backmux_store *system, const char *token, const char *name) {
    if (!backmux_valid_alias(name)) {
        fprintf(stderr, "backmux: error: invalid process name '%s'\n", name);
        return 5;
    }
    return edit_action(inv, user, system, token, name);
}

int backmux_cmd_save_action(const struct backmux_invocation *inv, const struct backmux_store *user,
                            const struct backmux_store *system, const char *token) {
    return edit_action(inv, user, system, token, NULL);
}
