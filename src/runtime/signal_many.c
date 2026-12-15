/* Signalling a list of targets, and ending several of them together.
 *
 * To end several processes, every one is asked before any is waited for,
 * and there is one wait for them all. Why: asked in turn, each was given its
 * own 5 seconds (STOP_TIMEOUT_MS) before the next was asked, so a list of
 * processes that are slow to go took 5 seconds apiece: `backmux end a b c`
 * on three, and purge all on a board of 33 shells, which was measured at 3
 * minutes. Asked together they have the same 5 seconds each, at the same
 * time.
 *
 * One target is ended as it always was (signal.c): there is nothing to
 * share a wait with. */
#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/runtime.h"
#include "backmux/runtime_internal.h"
#include "backmux/core.h"
#include "backmux/platform.h"
#include "backmux/store.h"

/* Whether a target's process is still running. A record that is gone (an
 * --rm process, removed as it ended) is not. */
static bool still_running(const struct backmux_resolved_target *t, const struct backmux_run_record *before) {
    struct backmux_run_record r;
    char path[BACKMUX_PATH_MAX], boot[128];
    if (backmux_load_record_by_id(t->store.record_dir, t->id, &r, path, sizeof(path)) != 0) return false;
    bool running = backmux_same_execution(&r, before) && backmux_eval_state(&r, backmux_boot_id_or_null(boot)) == STATE_RUNNING;
    backmux_free_run_record(&r);
    return running;
}

static bool is_local_record(const struct backmux_run_record *r) {
    uint64_t here = backmux_current_pid_ns();
    return !r->recipe.has_host && !(r->pid_ns != 0 && here != 0 && r->pid_ns != here);
}

static bool target_still_live(const struct backmux_resolved_target *t, const struct backmux_run_record *before,
                              bool have_before) {
    if (have_before && is_local_record(before)) return backmux_target_session_live(before);
    return have_before && still_running(t, before);
}

/* Waits until none of the marked targets is running, or ms have passed: on
 * each in turn, until every process of its session has exited, as for one
 * target (signal.c); each exit is an event. Returns how many still run. */
static int wait_gone(const struct backmux_resolved_target *targets, const struct backmux_run_record *before,
                     const bool *have, int n, const bool *waiting, int ms) {
    int64_t until = backmux_monotonic_ms() + ms;
    for (int i = 0; i < n; i++) {
        int64_t left = until - backmux_monotonic_ms();
        if (!waiting[i] || left <= 0) continue;
        if (have[i] && is_local_record(&before[i])) {
            (void)backmux_wait_target_session_gone(&before[i], (int)left);
            continue;
        }
        struct backmux_run_record r;
        char path[BACKMUX_PATH_MAX];
        if (backmux_load_record_by_id(targets[i].store.record_dir, targets[i].id, &r, path, sizeof(path)) != 0) continue;
        if (backmux_same_execution(&r, &before[i])) (void)backmux_wait_target_group_gone(&r, (int)left);
        backmux_free_run_record(&r);
    }
    int left = 0;
    for (int i = 0; i < n; i++) left += waiting[i] && target_still_live(&targets[i], &before[i], have[i]);
    return left;
}

/* Keep the same execution for the initial signal and any escalation. */
static void end_together(struct backmux_resolved_target *targets, int n, int sig, char (*executions)[33], int *rcs, bool *done) {
    bool *waiting = calloc((size_t)n, sizeof(*waiting));
    /* What each was before it was signalled: needed afterwards to wait on and
     * clean up its session even after the leader's record is stamped or gone. */
    struct backmux_run_record *before = calloc((size_t)n, sizeof(*before));
    bool *have = calloc((size_t)n, sizeof(*have));
    if (!waiting || !before || !have) {
        for (int i = 0; i < n; i++) rcs[i] = 3;
        goto out;
    }
    for (int i = 0; i < n; i++) {
        char path[BACKMUX_PATH_MAX];
        have[i] = backmux_load_record_by_id(targets[i].store.record_dir, targets[i].id, &before[i], path, sizeof(path)) == 0;
        if (!have[i]) { rcs[i] = 5; continue; }
        rcs[i] = backmux_signal_one_timeout(&targets[i].store, targets[i].id, executions[i], sig,
                                             BACKMUX_SIGNAL_ONLY, false, 0, &done[i]);
        waiting[i] = rcs[i] == 0 && !done[i];
    }
    if (wait_gone(targets, before, have, n, waiting, STOP_TIMEOUT_MS) > 0) {
        /* The escalation one target gets, for all that are left. Each is
         * validated again before it is killed, as any signal is. */
        for (int i = 0; i < n; i++) {
            bool gone = false;
            if (!waiting[i] || !target_still_live(&targets[i], &before[i], have[i])) continue;
            int krc = backmux_signal_one_timeout(&targets[i].store, targets[i].id, executions[i], SIGKILL,
                                                 BACKMUX_SIGNAL_ONLY, false, 0, &gone);
            if (krc != 0) rcs[i] = krc, waiting[i] = false;
        }
        int64_t until = backmux_monotonic_ms() + 1000;
        for (int i = 0; i < n; i++) {
            int64_t left = until - backmux_monotonic_ms();
            if (!waiting[i] || left <= 0) continue;
            if (have[i] && is_local_record(&before[i])) {
                if (backmux_target_session_live(&before[i])) (void)backmux_kill_target_session(&before[i], (int)left);
            } else {
                struct backmux_run_record r;
                char path[BACKMUX_PATH_MAX];
                if (backmux_load_record_by_id(targets[i].store.record_dir, targets[i].id, &r, path, sizeof(path)) == 0) {
                    if (backmux_same_execution(&r, &before[i])) (void)backmux_wait_target_group_gone(&r, (int)left);
                    backmux_free_run_record(&r);
                }
            }
        }
    }
    for (int i = 0; i < n; i++) {
        if (!waiting[i]) continue;
        if (target_still_live(&targets[i], &before[i], have[i])) {
            rcs[i] = 4; /* still there after SIGKILL */
            if (have[i] && is_local_record(&before[i])) backmux_report_session_escapees(&before[i]);
        }
    }
out:
    for (int i = 0; before && have && i < n; i++) {
        if (have[i]) backmux_free_run_record(&before[i]);
    }
    free(waiting);
    free(before);
    free(have);
}

/* Signals each target and says what became of it. Returns the worst of
 * their exit codes. */
int backmux_signal_targets(const struct backmux_invocation *inv, struct backmux_resolved_target *targets, int ntargets,
                        const char *command, int sig, bool graceful, bool print_cmd) {
    int worst = 0;
    size_t n = ntargets > 0 ? (size_t)ntargets : 1;
    /* What each process is known by, read before it is signalled: an --rm process's
     * record is gone by the time there is something to say about it. */
    char (*labels)[ALIAS_MAX_LEN + 1] = calloc(n, sizeof(*labels));
    char (*executions)[33] = calloc(n, sizeof(*executions));
    int *rcs = calloc(n, sizeof(*rcs));
    bool *done = calloc(n, sizeof(*done));
    if (!labels || !executions || !rcs || !done) {
        worst = 3;
        goto out;
    }
    for (int i = 0; i < ntargets; i++) {
        struct backmux_run_record r;
        char path[BACKMUX_PATH_MAX];
        snprintf(labels[i], sizeof(labels[i]), "%.12s", targets[i].id);
        if (backmux_load_record_by_id(targets[i].store.record_dir, targets[i].id, &r, path, sizeof(path)) == 0) {
            memcpy(executions[i], r.execution_id, sizeof(*executions));
            if (r.has_name && r.name[0]) snprintf(labels[i], sizeof(labels[i]), "%s", r.name);
            backmux_free_run_record(&r);
        }
    }
    if (graceful && !print_cmd && ntargets > 1) {
        end_together(targets, ntargets, sig, executions, rcs, done);
    } else {
        for (int i = 0; i < ntargets; i++) {
            rcs[i] = backmux_signal_one_timeout(&targets[i].store, targets[i].id, executions[i], sig,
                                       graceful ? BACKMUX_SIGNAL_GRACE : BACKMUX_SIGNAL_NOW, print_cmd, STOP_TIMEOUT_MS, &done[i]);
        }
    }
    for (int i = 0; i < ntargets; i++) {
        /* --rm: removed before we return, so the name is free for a rerun. */
        if (!print_cmd && rcs[i] == 0) backmux_auto_remove_settle(&targets[i].store, targets[i].id, executions[i], 3000);
        if (!print_cmd && rcs[i] == 0) {
            if (done[i]) {
                backmux_sig_note(inv, "backmux: %s already exited\n", labels[i]);
            } else {
                backmux_sig_note(inv, "%s %s.\n", !strcmp(command, "kill") ? "Killed" : "Stopped", labels[i]);
            }
        }
        if (rcs[i] > worst) worst = rcs[i];
    }
out:
    free(executions);
    free(labels);
    free(rcs);
    free(done);
    return worst;
}
