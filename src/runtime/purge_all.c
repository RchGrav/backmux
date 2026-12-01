/* End eligible processes together before collecting their records. */
#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/runtime.h"
#include "backmux/runtime_internal.h"
#include "backmux/core.h"
#include "backmux/platform.h"
#include "backmux/store.h"

struct purge_all_walk {
    const char *boot_id;
    int protected_count;
    char (*ids)[ID_STR_LEN];
    bool *live;
    int n, cap;
};

static int purge_all_cb(const char *id, const char *path, struct backmux_run_record *r, void *ctx) {
    (void)path;
    struct purge_all_walk *w = ctx;
    if (!r) return 0;
    if (backmux_process_protected(r)) {
        w->protected_count++;
        return 0;
    }
    if (w->n == w->cap) {
        int cap = w->cap ? w->cap * 2 : 16;
        void *a = realloc(w->ids, (size_t)cap * sizeof(*w->ids));
        if (!a) return -1;
        w->ids = a;
        void *c = realloc(w->live, (size_t)cap * sizeof(*w->live));
        if (!c) return -1;
        w->live = c;
        w->cap = cap;
    }
    snprintf(w->ids[w->n], ID_STR_LEN, "%s", id);
    w->live[w->n] = backmux_eval_state(r, w->boot_id) == STATE_RUNNING;
    w->n++;
    return 0;
}

/* Whether the process of a record is still running. A record that is gone
 * (an auto-removed process) is not. */
static bool still_running(const struct backmux_store *store, const char *id, const char *boot_id) {
    struct backmux_run_record r;
    char path[BACKMUX_PATH_MAX];
    if (backmux_load_record_by_id(store->record_dir, id, &r, path, sizeof(path)) != 0) return false;
    bool running = backmux_eval_state(&r, boot_id) == STATE_RUNNING;
    backmux_free_run_record(&r);
    return running;
}

int backmux_cmd_purge_all_action(const struct backmux_invocation *inv,
                              const struct backmux_store *user_store,
                              const struct backmux_store *system_store,
                              bool system_scope) {
    const struct backmux_store *store = system_scope ? system_store : user_store;
    char boot[128];
    struct purge_all_walk w = {.boot_id = backmux_boot_id_or_null(boot)};
    if (backmux_for_each_record(store->record_dir, purge_all_cb, &w) != 0) {
        fprintf(stderr, "backmux: error: cannot read process records\n");
        free(w.ids);
        free(w.live);
        return 1;
    }
    int rc = 0, removed = 0, stopped = 0;
    /* Every running one is ended in one call, which asks them all before it
     * waits for any (signal_many.c). */
    char **live = calloc((size_t)(w.n ? w.n : 1), sizeof(*live));
    if (!live) {
        fprintf(stderr, "backmux: error: out of memory\n");
        rc = 1;
        goto out;
    }
    int nlive = 0;
    for (int i = 0; i < w.n; i++) {
        if (w.live[i]) live[nlive++] = w.ids[i];
    }
    if (nlive > 0) {
        /* Suppress per-target success notes; failures remain visible. */
        struct backmux_invocation quiet = *inv;
        quiet.quiet = true;
        rc = backmux_cmd_signal_action(&quiet, user_store, system_store, "stop", nlive, live, BACKMUX_SIG_END, true, false, false);
    }
    for (int i = 0; i < w.n; i++) {
        if (w.live[i]) {
            /* One that is still running could not be ended: that was
             * reported above, and its record is left. */
            if (still_running(store, w.ids[i], w.boot_id)) continue;
            stopped++;
        }
        bool gone = false;
        int prc = backmux_prune_one_run_ex(store, w.ids[i], w.boot_id, true, true, "purge", &gone);
        if (gone) removed++;
        if (prc > rc) rc = prc;
    }
    if (stopped > 0)
        backmux_sig_note(inv, "Stopped %d process%s. Removed %d unprotected process%s.\n", stopped, stopped == 1 ? "" : "es",
                      removed, removed == 1 ? "" : "es");
    else
        backmux_sig_note(inv, "Removed %d unprotected process%s.\n", removed, removed == 1 ? "" : "es");
    if (w.protected_count)
        backmux_sig_note(inv, "Kept %d protected process%s.\n", w.protected_count, w.protected_count == 1 ? "" : "es");
    int collected = 0;
    if (backmux_collect_history(store, w.boot_id, true, &collected) != 0) {
        fprintf(stderr, "backmux: error: could not collect all unprotected logs and recordings\n");
        if (rc < 4) rc = 4;
    }
    if (collected)
        backmux_sig_note(inv, "Removed %d unprotected log or recording file%s.\n", collected, collected == 1 ? "" : "s");
out:
    free(live);
    free(w.ids);
    free(w.live);
    return rc;
}
