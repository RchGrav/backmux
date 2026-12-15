/* runtime/remove.c - removing named managed processes: the removal behind the
 * native delete, and the Docker-style rm.
 *
 * Removing a process removes its record, log, saved screens and message
 * history, frees its name, and takes it out of every layout (its panes and
 * the copy of its record a layout holds). purge is a different operation (a
 * sweep of the whole store, purge.c); it never takes a name, and layouts
 * keep what it removes. */
#include "backmux/config.h"
#include <signal.h>
#include "backmux/types.h"
#include "backmux/app.h"
#include "backmux/runtime.h"
#include "backmux/runtime_internal.h"
#include "backmux/core.h"
#include "backmux/access.h"
#include "backmux/platform.h"
#include "backmux/store.h"

/* Docker's lookup, not the native resolver's: an exact full ID, else an
 * exact name, else an ID prefix that fits one process (moby's GetContainer).
 * No name prefixes, places or polite names: a script written for docker rm
 * must remove exactly what docker rm would. Searched: the caller's store, and
 * the root-managed store for root. */
enum rm_lookup { RM_FOUND, RM_NONE, RM_AMBIGUOUS };

struct rm_walk {
    const char *operand;
    size_t len;
    bool hex;
    const struct backmux_store *store;
    int exact_id, exact_name, prefix;
    struct backmux_resolved_target id_hit, name_hit, prefix_hit;
};

static int rm_walk_cb(const char *id, const char *path, struct backmux_run_record *r, void *ctx) {
    (void)path;
    struct rm_walk *w = ctx;
    struct backmux_resolved_target t = {0};
    t.store = *w->store;
    snprintf(t.id, sizeof(t.id), "%s", id);
    if (!strcmp(id, w->operand)) {
        w->exact_id++;
        w->id_hit = t;
    } else if (r && r->has_name && !strcmp(r->name, w->operand)) {
        w->exact_name++;
        w->name_hit = t;
    } else if (w->hex && !strncmp(id, w->operand, w->len)) {
        w->prefix++;
        w->prefix_hit = t;
    }
    return 0;
}

static enum rm_lookup rm_lookup(const struct backmux_invocation *inv, const struct backmux_store *user_store,
                                const struct backmux_store *system_store, const char *operand,
                                struct backmux_resolved_target *out) {
    struct rm_walk w = {.operand = operand, .len = strlen(operand), .hex = true};
    for (const char *p = operand; *p; p++) w.hex = w.hex && isxdigit((unsigned char)*p);
    const struct backmux_store *stores[2] = {user_store, inv->euid_root ? system_store : NULL};
    for (int i = 0; i < 2; i++) {
        if (!stores[i]) continue;
        w.store = stores[i];
        (void)backmux_for_each_record(stores[i]->record_dir, rm_walk_cb, &w);
    }
    if (w.exact_id == 1) return *out = w.id_hit, RM_FOUND;
    if (w.exact_name == 1) return *out = w.name_hit, RM_FOUND;
    if (w.exact_id > 1 || w.exact_name > 1 || w.prefix > 1) return RM_AMBIGUOUS;
    if (w.prefix == 1) return *out = w.prefix_hit, RM_FOUND;
    return RM_NONE;
}

static int resolve_rm(const struct backmux_invocation *inv, const struct backmux_store *user,
                      const struct backmux_store *system, const char *typed, char operand[BACKMUX_PATH_MAX],
                      struct backmux_resolved_target *target) {
    while (*typed == '/') typed++;
    size_t n = strlen(typed);
    while (n && typed[n - 1] == '/') n--;
    if (!n || n >= BACKMUX_PATH_MAX) return 1;
    memcpy(operand, typed, n);
    operand[n] = 0;
    switch (rm_lookup(inv, user, system, operand, target)) {
    case RM_NONE: return 5;
    case RM_AMBIGUOUS: return 6;
    case RM_FOUND: return 0;
    }
    return 1;
}

/* Keep the selected store and record through signal delivery and unlink.
 * Only the Docker CLI can request a forced removal. */
static int remove_selected(const struct backmux_invocation *inv, const struct backmux_resolved_target *t,
                           const char *boot, bool docker, bool force, struct bm_removal *out,
                           bm_record_admit admit, void *context) {
    if (t->requires_root || (t->store.kind == STORE_SYSTEM_MANAGED && !inv->euid_root)) return 3;
    if (!docker) (void)backmux_refresh_terminal(t->store.record_dir, t->id);
    struct backmux_run_record r;
    char path[BACKMUX_PATH_MAX];
    if (backmux_load_record_by_id(t->store.record_dir, t->id, &r, path, sizeof(path)))
        return errno == ENOENT ? 5 : 4;
    int rc = 0;
    if (strcmp(t->id, r.id)) {
        backmux_free_run_record(&r);
        return 4;
    }
    char display[ID_DISPLAY_HEX_LEN + 1];
    snprintf(out->label, sizeof(out->label), "%s",
             r.has_name && r.name[0] ? r.name : backmux_run_id_display(r.id, display));
    memcpy(out->process, r.id, sizeof(out->process));
    memcpy(out->execution, r.execution_id, sizeof(out->execution));
    out->saved = r.saved;
    out->system_store = t->store.kind == STORE_SYSTEM_MANAGED;
    enum run_state st = backmux_eval_state(&r, boot);
    if (st == STATE_RUNNING && !force) rc = 1;
    if (st == STATE_UNKNOWN && docker && !force) rc = 7;
    if (st == STATE_RUNNING && force) {
        bool done;
        rc = backmux_signal_one_timeout(&t->store, t->id, r.execution_id, SIGKILL, BACKMUX_SIGNAL_GRACE,
                                        false, STOP_TIMEOUT_MS, &done);
        if (rc && rc != BACKMUX_SIGNAL_CHANGED && rc != 5) rc = 8;
    }
    if (!rc && admit && !admit(context)) rc = 10;
    bool removed = false;
    if (!rc) rc = backmux_prune_named(&t->store, &r, boot, !docker || force,
                                       docker || inv->quiet ? NULL : "delete", &removed);
    int err = errno;
    backmux_free_run_record(&r);
    errno = err;
    if (rc || !removed) return rc ? rc : 5;
    char home_buf[BACKMUX_PATH_MAX];
    const char *home = backmux_inv_home(inv, home_buf, sizeof(home_buf));
    out->layout_count = backmux_layouts_forget(home, t->id, out->layouts, sizeof(out->layouts),
                                               &out->layout_write_failures);
    return 0;
}

int backmux_select_record(const char *directory, bool system_allowed, const char *token, bool docker,
                          struct backmux_invocation *inv, struct backmux_resolved_target *target) {
    struct backmux_store user, system;
    if (!directory || !token || backmux_detect_invocation(inv, false) ||
        backmux_init_personal_store(inv, &user) || strcmp(directory, user.base)) return 3;
    inv->quiet = true;
    struct backmux_invocation scope = *inv;
    scope.euid_root = inv->euid_root && system_allowed;
    if (scope.euid_root && backmux_init_system_store(&system)) return 3;
    const struct backmux_store *sys = scope.euid_root ? &system : NULL;
    struct backmux_resolved_target t;
    int rc;
    if (docker) {
        char operand[BACKMUX_PATH_MAX];
        rc = resolve_rm(&scope, &user, sys, token, operand, &t);
        if (rc) return rc == 1 ? 9 : rc;
    } else {
        struct backmux_resolved_target *matches = NULL;
        int count;
        rc = backmux_resolve_quiet(&scope, &user, sys, "inspect", token, &matches, &count);
        if (!rc && count != 1) rc = count ? 6 : 5;
        if (!rc) t = matches[0];
        free(matches);
        if (rc) return rc;
    }
    if (t.requires_root || (strcmp(t.store.base, user.base) && (!sys || strcmp(t.store.base, sys->base)))) return 3;
    *target = t;
    return 0;
}

int bm_process_remove(const char *directory, bool system_allowed, const char *token, bool docker,
                      bm_record_admit admit, void *context, struct bm_removal *out) {
    struct backmux_invocation inv;
    struct backmux_resolved_target t;
    if (!out) return 3;
    int rc = backmux_select_record(directory, system_allowed, token, docker, &inv, &t);
    if (rc) return rc;
    *out = (struct bm_removal){0};
    if (bm_process_store_id(t.store.base, out->store, sizeof(out->store))) return 4;
    char boot[128];
    return remove_selected(&inv, &t, backmux_boot_id_or_null(boot), docker, false, out, admit, context);
}

static void report_layouts(const struct backmux_invocation *inv, const char *label, const struct bm_removal *out) {
    if (out->layout_count)
        backmux_sig_note(inv, "%s left layout%s %s.\n", label, out->layout_count > 1 ? "s" : "", out->layouts);
    if (out->layout_write_failures)
        backmux_sig_note(inv, "backmux: removed %s but could not update every matching layout.\n", label);
}

int backmux_cmd_delete_action(const struct backmux_invocation *inv, const struct backmux_store *user,
                              const struct backmux_store *system, const char *token) {
    struct backmux_resolved_target t;
    bool hit;
    int rc = backmux_resolve_single(inv, user, system, "inspect", "delete", token, &t, &hit);
    if (!hit) return rc;
    if (t.requires_root) return backmux_report_requires_root(t.id);
    struct bm_removal out = {0};
    char boot[128];
    rc = remove_selected(inv, &t, backmux_boot_id_or_null(boot), false, false, &out, NULL, NULL);
    if (!rc) {
        backmux_sig_note(inv, "Removed %s.\n", out.label);
        report_layouts(inv, out.label, &out);
    } else if (rc == 1)
        fprintf(stderr, "backmux: %s is running; run backmux end %s before deleting it\n", out.label, out.label);
    else if (rc == BACKMUX_SIGNAL_CHANGED)
        fprintf(stderr, "backmux: %s changed execution before deletion\n", t.id);
    return rc;
}

/* Return 2 for a missing operand skipped by rm -f. */
static int rm_one(const struct backmux_invocation *inv, const struct backmux_store *user,
                  const struct backmux_store *system, const char *typed, bool force, const char *boot) {
    char operand[BACKMUX_PATH_MAX];
    struct backmux_resolved_target t;
    int rc = resolve_rm(inv, user, system, typed, operand, &t);
    if (rc == 1) {
        fprintf(stderr, "Error: managed process name cannot be empty\n");
        return 1;
    }
    struct bm_removal out = {0};
    if (!rc) rc = remove_selected(inv, &t, boot, true, force, &out, NULL, NULL);
    switch (rc) {
    case 0:
        report_layouts(inv, operand, &out);
        return 0;
    case 3: (void)backmux_report_requires_root(operand); break;
    case 4:
        fprintf(stderr, "Error: cannot remove managed process \"%s\": its record could not be removed: %s\n",
                operand, strerror(errno));
        break;
    case 5:
        if (force) return 2;
        fprintf(stderr, "Error: No such managed process: %s\n", operand);
        break;
    case 6: fprintf(stderr, "Error: multiple IDs found with provided prefix: %s\n", operand); break;
    case 8: fprintf(stderr, "Error: cannot remove managed process \"%s\": it could not be stopped\n", operand); break;
    case BACKMUX_SIGNAL_CHANGED:
        fprintf(stderr, "Error: managed process \"%s\" changed execution before removal\n", operand);
        break;
    default:
        fprintf(stderr, "Error: cannot remove managed process \"%s\": %s: stop the process before removing or force remove\n",
                operand, rc == 7 ? "its state cannot be determined" : "process is running");
    }
    return 1;
}

int backmux_cmd_rm_action(const struct backmux_invocation *inv, const struct backmux_store *user_store,
                       const struct backmux_store *system_store, int argc, char **argv, bool force) {
    if (argc == 0) {
        /* docker rm's own message for a missing operand (cobra's
         * RequiresMinArgs in docker/cli), exit 1. */
        fprintf(stderr,
                "backmux: 'backmux rm' requires at least 1 argument\n\n"
                "Usage:  backmux rm [OPTIONS] TARGET [TARGET...]\n\n"
                "See 'backmux rm --help' for more information\n");
        return 1;
    }
    char boot[128];
    const char *boot_id = backmux_boot_id_or_null(boot);
    int failed = 0;
    /* Each operand on its own, as docker rm a b c does: one that fails is
     * reported on stderr and the rest still go; each removed operand is
     * printed on stdout as it was typed; any failure makes the exit 1. */
    for (int i = 0; i < argc; i++) {
        int rc = rm_one(inv, user_store, system_store, argv[i], force, boot_id);
        if (rc == 0) {
            printf("%s\n", argv[i]);
            fflush(stdout);
        } else if (rc == 1) {
            failed = 1;
        }
    }
    return failed;
}
