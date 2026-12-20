/* purge all: end running processes without Keep Running, then remove the
 * records of ended processes that are not saved, and the logs and recordings
 * that are not kept.
 *
 * Keep Running (backmux_process_keep_running) decides only what is ended;
 * saving decides only which records stay. A service was started to keep
 * running; a saved launch recipe must not make cleanup harder.
 *
 * Run inside a managed terminal, this command is part of that terminal's
 * session: ending its shell hangs it up too, which once left purge all done
 * part way, with no summary. So it ends every other process first, then
 * moves to a session of its own before it ends the processes it runs in. */
#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/runtime.h"
#include "backmux/runtime_internal.h"
#include "backmux/core.h"
#include "backmux/platform.h"
#include "backmux/store.h"

struct purge_all_walk {
    const char *boot_id;
    pid_t own_sid;
    const char *own_id;
    int kept_running, kept_saved, kept_queued;
    char (*ids)[ID_STR_LEN];
    bool *live, *own, *saved;
    int n, cap;
};

static bool grow(struct purge_all_walk *w) {
    if (w->n < w->cap) return true;
    int cap = w->cap ? w->cap * 2 : 16;
    void *a = realloc(w->ids, (size_t)cap * sizeof(*w->ids));
    if (!a) return false;
    w->ids = a;
    bool **flags[] = {&w->live, &w->own, &w->saved};
    for (size_t i = 0; i < sizeof(flags) / sizeof(*flags); i++) {
        void *b = realloc(*flags[i], (size_t)cap * sizeof(bool));
        if (!b) return false;
        *flags[i] = b;
    }
    w->cap = cap;
    return true;
}

static int purge_all_cb(const char *id, const char *path, struct backmux_run_record *r, void *ctx) {
    (void)path;
    struct purge_all_walk *w = ctx;
    if (!r) return 0;
    bool live = backmux_eval_state(r, w->boot_id) == STATE_RUNNING;
    if (live && backmux_process_keep_running(r)) {
        w->kept_running++;
        return 0;
    }
    if (!live && r->saved) {
        w->kept_saved++;
        return 0;
    }
    if (!grow(w)) return -1;
    snprintf(w->ids[w->n], ID_STR_LEN, "%s", id);
    w->live[w->n] = live;
    /* This command runs inside it: its shell leads the session we are in. */
    w->own[w->n] = live && ((w->own_sid > 0 && r->sid == w->own_sid) || (w->own_id && !strcmp(w->own_id, id)));
    w->saved[w->n] = r->saved;
    w->n++;
    return 0;
}

/* Whether a record's process is still running. A record that is gone (an
 * auto-removed process) is not. */
static bool still_running(const struct backmux_store *store, const char *id, const char *boot_id) {
    struct backmux_run_record r;
    char path[BACKMUX_PATH_MAX];
    if (backmux_load_record_by_id(store->record_dir, id, &r, path, sizeof(path)) != 0) return false;
    bool running = backmux_eval_state(&r, boot_id) == STATE_RUNNING;
    backmux_free_run_record(&r);
    return running;
}

/* Continues in a child in a new session, so the hangup that ends the
 * caller's own terminal cannot end it. The original process waits for it
 * and exits with its status, unless that hangup ends the original first.
 * On a failed fork this process goes on and may be cut short. */
static void leave_own_session(void) {
    fflush(stdout);
    fflush(stderr);
    pid_t pid = fork();
    if (pid < 0) return;
    if (pid == 0) {
        (void)setsid();
        /* The terminal it wrote to may be gone; writes then fail, not end it. */
        signal(SIGPIPE, SIG_IGN);
        return;
    }
    int status = 0;
    while (waitpid(pid, &status, 0) < 0 && errno == EINTR) continue;
    _exit(WIFEXITED(status) ? WEXITSTATUS(status) : 1);
}

static int end_listed(const struct backmux_invocation *inv, const struct backmux_store *user_store,
                      const struct backmux_store *system_store, const struct purge_all_walk *w, bool own) {
    char **ids = calloc((size_t)(w->n ? w->n : 1), sizeof(*ids));
    if (!ids) {
        fprintf(stderr, "backmux: error: out of memory\n");
        return 1;
    }
    int n = 0;
    for (int i = 0; i < w->n; i++)
        if (w->live[i] && w->own[i] == own) ids[n++] = w->ids[i];
    int rc = 0;
    if (n > 0) {
        /* Per-target success notes are left out; failures remain visible. */
        struct backmux_invocation quiet = *inv;
        quiet.quiet = true;
        rc = backmux_cmd_signal_action(&quiet, user_store, system_store, "stop", n, ids, BACKMUX_SIG_END, true, false, false);
    }
    free(ids);
    return rc;
}

int backmux_cmd_purge_all_action(const struct backmux_invocation *inv,
                              const struct backmux_store *user_store,
                              const struct backmux_store *system_store,
                              bool system_scope) {
    const struct backmux_store *store = system_scope ? system_store : user_store;
    char boot[128];
    const char *here = getenv("BACKMUX_ID");
    struct purge_all_walk w = {.boot_id = backmux_boot_id_or_null(boot), .own_sid = getsid(0),
                               .own_id = here && *here ? here : NULL};
    int rc = 0, removed = 0, stopped = 0;
    if (backmux_for_each_record(store->record_dir, purge_all_cb, &w) != 0) {
        fprintf(stderr, "backmux: error: cannot read process records\n");
        rc = 1;
        goto out;
    }
    /* Every other running one is ended in one call, which asks them all
     * before it waits for any (signal_many.c); the caller's own last. */
    rc = end_listed(inv, user_store, system_store, &w, false);
    bool own = false;
    for (int i = 0; i < w.n; i++) own = own || w.own[i];
    if (own) {
        leave_own_session();
        int own_rc = end_listed(inv, user_store, system_store, &w, true);
        if (own_rc > rc) rc = own_rc;
    }
    for (int i = 0; i < w.n; i++) {
        if (w.live[i]) {
            /* One still running could not be ended: that was reported
             * above, and its record is left. */
            if (still_running(store, w.ids[i], w.boot_id)) continue;
            stopped++;
            if (w.saved[i]) {
                w.kept_saved++;
                continue;
            }
        }
        bool gone = false;
        int prc = backmux_prune_one_run_ex(store, w.ids[i], w.boot_id, true, true, "purge", &gone);
        if (gone) removed++;
        else if (prc == 0 && !w.saved[i]) {
            struct backmux_run_record rec;
            char rpath[BACKMUX_PATH_MAX];
            if (backmux_load_record_by_id(store->record_dir, w.ids[i], &rec, rpath, sizeof(rpath)) == 0) {
                if (backmux_acp_msg_has_pending(store, &rec)) w.kept_queued++;
                backmux_free_run_record(&rec);
            }
        }
        if (prc > rc) rc = prc;
    }
    if (stopped > 0)
        backmux_sig_note(inv, "Stopped %d process%s. Removed %d unsaved process%s.\n", stopped, stopped == 1 ? "" : "es",
                      removed, removed == 1 ? "" : "es");
    else
        backmux_sig_note(inv, "Removed %d unsaved process%s.\n", removed, removed == 1 ? "" : "es");
    if (w.kept_running)
        backmux_sig_note(inv, "Left %d process%s running: Keep Running is on.\n", w.kept_running,
                      w.kept_running == 1 ? "" : "es");
    if (w.kept_saved)
        backmux_sig_note(inv, "Kept %d saved process%s.\n", w.kept_saved, w.kept_saved == 1 ? "" : "es");
    if (w.kept_queued)
        backmux_sig_note(inv, "Kept %d ended ACP service%s with pending or malformed queued messages: backmux delete removes %s.\n",
                         w.kept_queued, w.kept_queued == 1 ? "" : "s", w.kept_queued == 1 ? "it" : "them");
    int collected = 0;
    if (backmux_collect_history(store, w.boot_id, true, &collected) != 0) {
        fprintf(stderr, "backmux: error: could not remove every log and recording that is not kept\n");
        if (rc < 4) rc = 4;
    }
    if (collected)
        backmux_sig_note(inv, "Removed %d log or recording file%s that %s not kept.\n", collected, collected == 1 ? "" : "s",
                      collected == 1 ? "was" : "were");
    backmux_sweep_auth_wraps(store->base);
out:
    free(w.ids);
    free(w.live);
    free(w.own);
    free(w.saved);
    return rc;
}
