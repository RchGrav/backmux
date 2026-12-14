#include "backmux/config.h"
#include "backmux/core.h"
#include "backmux/platform.h"
#include "backmux/runtime_internal.h"
#include "backmux/store.h"
#include "screen_saved.h"

#include <regex.h>

static bool stamped(const struct backmux_run_record *r) {
    return r->has_exit_code || r->has_term_signal || r->has_ended_at;
}

/* The broker publishes its final frames before the exit stamp. A process
 * exit event alone does not tell us whether the broker has drained the PTY. */
int backmux_await_final_frame(const struct backmux_store *store, const struct backmux_run_record *wanted,
                              long timeout_ms, int wake) {
    if (stamped(wanted) || !wanted->has_broker) return 0;
    struct backmux_record_watch watch;
    backmux_record_watch_init(&watch, store->record_dir);
    pid_t pid = backmux_record_watch_pid(wanted) ? wanted->broker_pid : 0;
    backmux_record_watch_arm(&watch, pid);
    int rc = 0;
    if (wake >= 0 && backmux_event_watch_add_fd(&watch.w, wake) < 0) rc = EIO;
    /* Use the same two-second limit as an exit wait without a stamp. */
    bool shorter = timeout_ms > 0 && timeout_ms <= 2000;
    int64_t deadline = backmux_monotonic_ms() + (shorter ? timeout_ms : 2000);
    while (!rc) {
        struct backmux_run_record current;
        char path[BACKMUX_PATH_MAX];
        if (backmux_load_record_by_id(store->record_dir, wanted->id, &current, path, sizeof(path)) != 0) break;
        bool done = stamped(&current);
        if (!backmux_same_execution(&current, wanted)) rc = ESTALE;
        backmux_free_run_record(&current);
        if (rc || done || (pid && !watch.w.watching_pid && !watch.pid_unwatched)) break;
        int64_t left = deadline - backmux_monotonic_ms();
        if (left <= 0) {
            if (shorter) rc = ETIMEDOUT;
            break;
        }
        unsigned events = backmux_record_watch_wait(&watch, left);
        if (events & BACKMUX_EVENT_FD) rc = ECANCELED;
        else if (events & BACKMUX_EVENT_ERROR) rc = EIO;
        else if (events & BACKMUX_EVENT_PID) break;
    }
    backmux_record_watch_close(&watch);
    return rc;
}

int backmux_saved_frame(const struct backmux_store *store, const struct backmux_run_record *wanted,
                        bool alt, struct backmux_snapshot *snap) {
    char path[BACKMUX_PATH_MAX], record[BACKMUX_PATH_MAX];
    const char *suffix = alt ? ".altscreen" : ".screen";
    if (backmux_checked_snprintf(path, sizeof(path), "%s/%s%s", store->log_dir, wanted->id, suffix) != 0)
        return EINVAL;
    char *buf = NULL;
    size_t len = 0;
    /* A recall reuses the file name. Read the bytes and check the
     * execution under the same lock as record replacement. */
    int lock = backmux_store_lock(store->record_dir);
    struct backmux_run_record current;
    int rc = ENOENT;
    if (backmux_load_record_by_id(store->record_dir, wanted->id, &current, record, sizeof(record)) == 0) {
        if (!backmux_same_execution(&current, wanted)) rc = ESTALE;
        else if (!backmux_read_owned_file_capped(path, MAX_SCREEN_FILE_BYTES, &buf, &len) && buf) rc = 0;
        backmux_free_run_record(&current);
    }
    backmux_store_unlock(lock);
    if (!rc && backmux_snapshot_parse((unsigned char *)buf, len, snap) != 0) rc = EPROTO;
    free(buf);
    return rc;
}

bool backmux_saved_match(const struct backmux_snapshot *snap, const char *match, bool regex, const char *since) {
    if (!match || (since && snap->meta.output_seq <= strtoull(since, NULL, 10))) return false;
    char *text = NULL;
    size_t n = 0;
    FILE *f = open_memstream(&text, &n);
    if (!f) return false;
    bool ok = backmux_snapshot_write_text(snap, f, false) == 0;
    if (fclose(f) || !text) ok = false;
    bool hit = false;
    if (ok && !regex) hit = strstr(text, match) != NULL;
    if (ok && regex) {
        regex_t re;
        if (regcomp(&re, match, REG_EXTENDED | REG_NOSUB | REG_NEWLINE) == 0) {
            hit = regexec(&re, text, 0, NULL, 0) == 0;
            regfree(&re);
        }
    }
    free(text);
    return hit;
}
