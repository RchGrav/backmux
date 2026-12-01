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
