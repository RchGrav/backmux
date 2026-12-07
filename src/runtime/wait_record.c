#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/runtime.h"
#include "backmux/runtime_internal.h"
#include "backmux/platform.h"
#include "backmux/store.h"

/* docker wait for any process (no console needed): poll the record. */
int backmux_wait_record_exit(const struct backmux_store *store, const char *id, const char *label, long timeout_ms) {
    struct timespec start;
    clock_gettime(CLOCK_MONOTONIC, &start);
    struct timespec unstamped_since = {0, 0};
    for (;;) {
        struct backmux_run_record cur;
        char path[BACKMUX_PATH_MAX];
        if (backmux_load_record_by_id(store->record_dir, id, &cur, path, sizeof(path)) != 0) {
            /* --rm removed it as it ended: report the exit it left behind. */
            int code;
            if (backmux_auto_removed_exit(store, id, &code)) {
                printf("%d\n", code);
                return 0;
            }
            fprintf(stderr, "backmux: %s was removed while waiting\n", label);
            return 5;
        }
        char boot[128];
        enum run_state st = backmux_eval_state(&cur, backmux_boot_id_or_null(boot));
        bool has = cur.has_exit_code || cur.has_term_signal;
        int code = cur.has_exit_code ? cur.exit_code : 128 + cur.term_signal;
        bool records = backmux_call_records_exit(&cur);
        backmux_free_run_record(&cur);
        if (st != STATE_RUNNING && has) {
            printf("%d\n", code);
            return 0;
        }
        if (st == STATE_STALE || st == STATE_FAILED || st == STATE_CREATED) {
            fprintf(stderr, "backmux wait: %s: exit status unavailable\n", label);
            return 1;
        }
        /* A plain -d process leaves nothing behind to record its exit code. */
        if (st == STATE_EXITED && !records) {
            fprintf(stderr, "backmux: %s has ended; started without -w, it records no exit code (start it "
                            "with backmux server -w to record one)\n", label);
            return 1;
        }
        /* A confirmed exit can precede its stamp. An unknown state supplies
         * no such evidence: keep waiting for an exit or the requested timeout. */
        if (st == STATE_EXITED && !has) {
            struct timespec now;
            clock_gettime(CLOCK_MONOTONIC, &now);
            if (unstamped_since.tv_sec == 0) unstamped_since = now;
            long gone_ms = (now.tv_sec - unstamped_since.tv_sec) * 1000 + (now.tv_nsec - unstamped_since.tv_nsec) / 1000000;
            if (gone_ms >= 2000) {
                fprintf(stderr, "backmux: %s has ended; its exit code was not recorded within 2 seconds of detecting the exit\n", label);
                return 1;
            }
        } else {
            unstamped_since = (struct timespec){0, 0};
        }
        struct timespec now;
        clock_gettime(CLOCK_MONOTONIC, &now);
        long elapsed = (now.tv_sec - start.tv_sec) * 1000 + (now.tv_nsec - start.tv_nsec) / 1000000;
        if (timeout_ms > 0 && elapsed >= timeout_ms) {
            fprintf(stderr, "backmux: %s: wait timed out\n", label);
            return 7;
        }
        struct timespec sl = {.tv_sec = 0, .tv_nsec = 100 * 1000000L};
        nanosleep(&sl, NULL);
    }
}

/* Prints the exit code an --rm process left when it was removed, if it left one. */
static bool removed_exit(const struct backmux_store *user_store, const struct backmux_store *system_store,
                         const char *token) {
    int code;
    if (!backmux_auto_removed_exit(user_store, token, &code) &&
        !(system_store && backmux_auto_removed_exit(system_store, token, &code)))
        return false;
    printf("%d\n", code);
    return true;
}

/* backmux wait NAME with no screen condition: docker wait. An --rm process
 * that ended and was removed still reports how it exited (for a minute),
 * also one removed while it is looked up here: so the first lookup is
 * quiet, and what is not found is reported by the usual one. */
int backmux_wait_token_exit(const struct backmux_invocation *inv, const struct backmux_store *user_store,
                            const struct backmux_store *system_store, const char *token, long timeout_ms) {
    struct backmux_resolved_target *found = NULL, t = {0};
    struct backmux_run_record r;
    char path[BACKMUX_PATH_MAX], label[ALIAS_MAX_LEN + 16];
    int n = 0;
    bool ok = false;
    int rc = backmux_resolve_quiet(inv, user_store, system_store, "wait", token, &found, &n);
    if (rc == 0 && n > 0) t = found[0];
    free(found);
    if (rc == 0 && n > 0 && !t.requires_root) rc = backmux_load_target_record(&t, false, &r, path, sizeof(path), &ok);
    if (!ok) {
        if (rc == 5 && removed_exit(user_store, system_store, token)) return 0;
        bool hit = false;
        rc = backmux_resolve_single(inv, user_store, system_store, "wait", "wait", token, &t, &hit);
        if (!hit) return rc == 0 ? 5 : rc;
        rc = backmux_load_target_record(&t, false, &r, path, sizeof(path), &ok);
        if (!ok) return rc;
    }
    if (r.has_name && r.name[0]) snprintf(label, sizeof(label), "%s", r.name);
    else snprintf(label, sizeof(label), "%.12s", r.id);
    rc = backmux_wait_record_exit(&t.store, r.id, label, timeout_ms);
    if (rc == 0) backmux_auto_remove_settle(&t.store, r.id, 2000);
    backmux_free_run_record(&r);
    return rc;
}
