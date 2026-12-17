#include "backmux/config.h"
#include <signal.h>
#include "backmux/types.h"
#include "backmux/runtime.h"
#include "backmux/runtime_internal.h"
#include "backmux/core.h"
#include "backmux/platform.h"
#include "backmux/store.h"
#include "backmux/console.h"
#include "backmux/access.h"
#include "backmux/observe.h"

#include "backmux/app.h"

static const char *const transient[] = {".screen", ".altscreen", ".msgs", ".acp.queue", ".acp.queue.lock", NULL};

static void unlink_public_index(const struct backmux_store *store, const char *id) {
    if (store->kind != STORE_SYSTEM_MANAGED || !id || !*id) return;
    char path[BACKMUX_PATH_MAX];
    if (backmux_checked_snprintf(path, sizeof(path), "%s/%s.json", store->public_dir, id) == 0) unlink(path);
}

/* Purge derives its unlink targets from the store layout and the process id;
 * a path string stored inside a record is never followed for deletion. */
static void unlink_call_artifacts(const struct backmux_store *store, const struct backmux_run_record *r, bool purge, FILE *diagnostics) {
    char log_path[BACKMUX_PATH_MAX], sock_path[BACKMUX_PATH_MAX];
    if (backmux_checked_snprintf(log_path, sizeof(log_path), "%s/%s.log", store->log_dir, r->id) == 0) {
        if (r->has_log && strcmp(r->log_path, log_path) != 0)
            fprintf(diagnostics, "backmux: warning: record %s names a log outside the store; left untouched: %s\n", r->id, r->log_path);
        if (purge) {
            for (size_t i = 0; transient[i]; i++) {
                char path[BACKMUX_PATH_MAX];
                if (backmux_checked_snprintf(path, sizeof(path), "%s/%s%s", store->log_dir, r->id, transient[i]) == 0)
                    unlink(path);
            }
        } else backmux_unlink_log_artifacts(log_path);
    }
    if (backmux_format_console_sock_path(store, r->id, sock_path, sizeof(sock_path)) == 0) {
        if (r->has_console && strcmp(r->console_sock, sock_path) != 0)
            fprintf(diagnostics, "backmux: warning: record %s names a console socket outside the store; left untouched: %s\n", r->id, r->console_sock);
        unlink(sock_path);
        backmux_remove_fifo_exchanges(sock_path); /* a FIFO console's half-made channels */
    }
    if (store->console_dir[0] && backmux_valid_id(r->id)) {
        char acp_path[BACKMUX_PATH_MAX];
        if (backmux_checked_snprintf(acp_path, sizeof(acp_path), "%s/%s.acp.sock", store->console_dir, r->id) == 0)
            (void)unlink(acp_path);
        if (backmux_checked_snprintf(acp_path, sizeof(acp_path), "%s/%s.acp.lock", store->console_dir, r->id) == 0)
            (void)unlink(acp_path);
    }
}

/* Unlink a process's record. A test build fails it on request: the suite
 * cannot make the store refuse an unlink (backmux resets its directory's mode
 * when it starts), and a refused unlink must never read as a removal. */
static int unlink_record(const char *path) {
#ifdef BACKMUX_TESTING
    if (getenv("BACKMUX_TEST_UNLINK_FAILS")) {
        errno = EACCES;
        return -1;
    }
#endif
    return unlink(path);
}

static bool kept_media(const struct backmux_store *store, const char *id) {
    struct backmux_history h;
    if (backmux_history_read(store, id, &h)) return true;
    return (h.log_protected && (backmux_media_exists(store, id, ".log") || backmux_media_exists(store, id, ".output"))) ||
           (h.recording_protected && backmux_recording_exists(store, id));
}

static int prune_record(const struct backmux_store *store, const char *id, const char *boot, bool allow_stale,
                        bool allow_unknown, const char *op, bool *removed, const struct backmux_run_record *wanted, bool grid) {
    if (removed) *removed = false;
    struct backmux_run_record r;
    char path[BACKMUX_PATH_MAX];
    if (backmux_load_record_by_id(store->record_dir, id, &r, path, sizeof(path)) != 0) return 5;
    if (wanted && !backmux_same_execution(wanted, &r)) {
        backmux_free_run_record(&r);
        return BACKMUX_SIGNAL_CHANGED;
    }
    /* Diagnostics name the operation that was run (purge, delete, remove):
     * a refusal worded for purge read wrong under delete. op NULL: the
     * caller reports (the Docker-style rm speaks Docker's words). */
    const char *label = r.has_name && r.name[0] ? r.name : id;
    enum run_state st = backmux_eval_state(&r, boot ? boot : NULL);
    uint64_t here = backmux_current_pid_ns();
    int rc = 0;
    if (st == STATE_UNKNOWN && !allow_unknown && r.pid_ns != 0 && here != 0 && r.pid_ns != here) {
        if (op)
            fprintf(stderr,
                    "backmux: error: cannot %s %s: it was started in another PID namespace and this shell cannot tell "
                    "whether it ended (no exit was recorded, and no supervisor answers); %s it from the shell that "
                    "started it, or remove its record anyway with backmux delete %s\n", op, label, op, label);
        rc = 2;
    } else if (st == STATE_UNKNOWN && !allow_unknown) {
        if (op) fprintf(stderr, "backmux: error: cannot %s %s: its state is unknown\n", op, label);
        rc = 2;
    } else if (st != STATE_EXITED && st != STATE_FAILED && st != STATE_UNKNOWN && st != STATE_CREATED && !(allow_stale && st == STATE_STALE)) {
        if (op) fprintf(stderr, "backmux: error: cannot %s %s: it is %s: backmux end %s first\n", op, label, backmux_state_str(st), label);
        rc = 2;
    }
    if (rc != 0) {
        backmux_free_run_record(&r);
        return rc;
    }
    /* Under the store lock so a racing exit stamp cannot recreate the
     * record after this unlink (see backmux_mark_run_finished). */
    int lock_fd = backmux_store_lock(store->record_dir);
    if (lock_fd < 0) { backmux_free_run_record(&r); return 4; }
    /* A redial launching it, or one that finished since the look above:
     * the process is starting or running, not ended. */
    struct backmux_run_record cur;
    char cur_path[BACKMUX_PATH_MAX];
    bool purge = op && !strcmp(op, "purge");
    if (backmux_load_record_by_id(store->record_dir, id, &cur, cur_path, sizeof(cur_path)) != 0) {
        int err = errno;
        backmux_store_unlock(lock_fd);
        backmux_free_run_record(&r);
        errno = err;
        return err == ENOENT ? 5 : 4;
    }
    bool replaced = !backmux_same_execution(&cur, &r);
    backmux_free_run_record(&r);
    /* An exit stamp or rename can precede the lock. Use the latest
     * fields when retaining the exit note. */
    r = cur;
    label = r.has_name && r.name[0] ? r.name : id;
    if (replaced || backmux_eval_state(&r, boot ? boot : NULL) == STATE_RUNNING || backmux_existing_run_claimed(store, id)) {
        backmux_store_unlock(lock_fd);
        if (op && !(wanted && replaced))
            fprintf(stderr, "backmux: error: cannot %s %s: it is being redialed\n", op, label);
        backmux_free_run_record(&r);
        return wanted && replaced ? BACKMUX_SIGNAL_CHANGED : 2;
    }
    if ((grid && (r.saved || kept_media(store, id))) ||
        (purge && (r.saved || backmux_acp_msg_has_pending(store, &r)))) {
        backmux_store_unlock(lock_fd);
        backmux_free_run_record(&r);
        return 0;
    }
    if (purge && backmux_history_retain_name(store, &r) != 0) {
        backmux_store_unlock(lock_fd);
        backmux_free_run_record(&r);
        return 4;
    }
    if (r.auto_remove && r.has_exit_code) backmux_write_exit_note(store, &r);
    /* The record is what the removal is: if it stays, nothing was removed,
     * and its log and screens stay with it. */
    if (unlink_record(cur_path) != 0 && errno != ENOENT) {
        int err = errno;
        backmux_store_unlock(lock_fd);
        if (op) fprintf(stderr, "backmux: error: cannot %s %s: its record could not be removed: %s\n", op, label, strerror(err));
        backmux_free_run_record(&r);
        errno = err;
        return 4;
    }
    unlink_call_artifacts(store, &r, purge, stderr);
    unlink_public_index(store, id);
    backmux_store_unlock(lock_fd);
    if (removed) *removed = true;
    backmux_free_run_record(&r);
    return 0;
}

int backmux_prune_named(const struct backmux_store *store, const struct backmux_run_record *wanted,
                        const char *boot, bool allow_unknown, const char *op, bool *removed) {
    return prune_record(store, wanted->id, boot, true, allow_unknown, op, removed, wanted, false);
}

int backmux_prune_execution(const struct backmux_store *store, const struct backmux_run_record *wanted,
                            const char *boot, bool *removed) {
    int rc = backmux_prune_named(store, wanted, boot, false, NULL, removed);
    /* Automatic cleanup treats a replaced execution as already gone. */
    return rc == BACKMUX_SIGNAL_CHANGED ? 5 : rc;
}

int backmux_prune_one_run_ex(const struct backmux_store *store, const char *id, const char *boot, bool allow_stale,
                             bool allow_unknown, const char *op, bool *removed) {
    return prune_record(store, id, boot, allow_stale, allow_unknown, op, removed, NULL, false);
}

/* A young .<id>.reserve marks a process mid-creation (log and socket exist
 * before the record JSON); the sweep must not eat it. A stale reserve is a
 * dead start's litter: clear it and let the orphan collection proceed. */
static bool orphan_creation_reserved(const struct backmux_store *store, const char *id) {
    char reserve[BACKMUX_PATH_MAX];
    struct stat st;
    if (backmux_checked_snprintf(reserve, sizeof(reserve), "%s/.%s.reserve", store->record_dir, id) != 0) return false;
    if (lstat(reserve, &st) != 0 || !S_ISREG(st.st_mode)) return false;
    if (time(NULL) - st.st_mtime < 600) return true;
    unlink(reserve);
    return false;
}

/* A row can outlive its record. Never follow a reused name or kill a
 * process that started after the manager showed an ended row. */
int bm_grid_delete(const struct backmux_store *store, const char *home, const char *id, bool record, bool running) {
    if (!backmux_valid_id(id) || (store->kind == STORE_SYSTEM_MANAGED && geteuid() != 0)) return -1;
    char path[BACKMUX_PATH_MAX], boot_buf[128];
    if (!record) {
        int lock = backmux_store_lock(store->record_dir);
        if (lock < 0) return -1;
        struct stat st;
        int result = 1;
        if (!backmux_checked_snprintf(path, sizeof(path), "%s/%s.json", store->record_dir, id) &&
            lstat(path, &st) && errno == ENOENT && !orphan_creation_reserved(store, id) &&
            !backmux_existing_run_claimed(store, id) &&
            !kept_media(store, id) && !backmux_checked_snprintf(path, sizeof(path), "%s/%s.log", store->log_dir, id)) {
            backmux_unlink_log_artifacts(path);
            result = backmux_media_exists(store, id, ".log") || backmux_media_exists(store, id, ".output") ||
                     backmux_recording_exists(store, id) ? -1 : 0;
        }
        backmux_store_unlock(lock);
        return result;
    }
    struct backmux_run_record r;
    if (backmux_load_record_by_id(store->record_dir, id, &r, path, sizeof(path))) return -1;
    const char *boot = backmux_boot_id_or_null(boot_buf);
    bool live = backmux_eval_state(&r, boot) == STATE_RUNNING;
    bool removed = false;
    int rc = 0;
    if (!strcmp(id, r.id) && !r.saved && !kept_media(store, id) &&
        (!live || (running && !backmux_process_keep_running(&r)))) {
        bool done;
        if (live) rc = backmux_signal_one_timeout(store, id, r.execution_id, SIGKILL, BACKMUX_SIGNAL_GRACE,
                                                   false, STOP_TIMEOUT_MS, &done);
        if (!rc) rc = prune_record(store, id, boot, true, true, NULL, &removed, &r, true);
    }
    backmux_free_run_record(&r);
    if (rc) return -1;
    if (!removed) return 1;
    char layouts[512];
    int failures = 0;
    backmux_layouts_forget(home, id, layouts, sizeof(layouts), &failures);
    return failures ? -1 : 0;
}

/* Collect abandoned dot-prefixed temp files (left by a writer that died
 * mid-write); a 60s age gate protects any live writer's window. */
static void sweep_tmp_litter(const char *dir) {
    DIR *d = opendir(dir);
    if (!d) return;
    struct dirent *e;
    while ((e = readdir(d))) {
        bool is_tmp = backmux_has_suffix(e->d_name, ".tmp") || !strncmp(e->d_name, ".acp-queue.tmp.", 15);
        if (e->d_name[0] != '.' || !is_tmp) continue;
        char path[BACKMUX_PATH_MAX];
        struct stat st;
        if (backmux_checked_snprintf(path, sizeof(path), "%s/%s", dir, e->d_name) != 0) continue;
        if (lstat(path, &st) == 0 && S_ISREG(st.st_mode) && time(NULL) - st.st_mtime > 60) unlink(path);
    }
    closedir(d);
}

static bool artifact_id(const char *name, const char *const *suffixes, char id[ID_STR_LEN]) {
    if (strlen(name) <= ID_HEX_LEN) return false;
    for (; *suffixes; suffixes++) {
        if (strcmp(name + ID_HEX_LEN, *suffixes)) continue;
        memcpy(id, name, ID_HEX_LEN);
        id[ID_HEX_LEN] = 0;
        return backmux_valid_id(id);
    }
    return false;
}

static void sweep_orphaned_artifacts(const struct backmux_store *store, const char *dir,
                                     const char *const *suffixes, struct bm_purge_counts *stats) {
    if (!*dir) return;
    DIR *d = opendir(dir);
    if (!d) {
        if (errno != ENOENT) stats->artifact_failures++;
        return;
    }
    for (;;) {
        errno = 0;
        const struct dirent *e = readdir(d);
        if (!e) {
            if (errno) stats->artifact_failures++;
            break;
        }
        char id[ID_STR_LEN], json_path[BACKMUX_PATH_MAX];
        if (!artifact_id(e->d_name, suffixes, id)) continue;
        if (backmux_checked_snprintf(json_path, sizeof(json_path), "%s/%s.json", store->record_dir, id) != 0) {
            stats->artifact_failures++;
            continue;
        }
        int lock = backmux_store_lock(store->record_dir);
        if (lock < 0) { stats->artifact_failures++; continue; }
        struct stat st;
        if (lstat(json_path, &st) != 0) {
            if (errno != ENOENT) stats->artifact_failures++;
            else if (!orphan_creation_reserved(store, id)) {
                if (!unlinkat(dirfd(d), e->d_name, 0)) stats->orphaned++;
                else if (errno != ENOENT) stats->artifact_failures++;
            }
        }
        backmux_store_unlock(lock);
    }
    closedir(d);
}

struct prune_walk {
    const struct backmux_store *store;
    const char *boot_id;
    bool include_stale;
    bool only_stale; /* purge lost: nothing but the lost ones */
    struct bm_purge_counts *stats;
    FILE *diagnostics;
};

static void failed(struct bm_purge_counts *stats, int error) {
    stats->failed++;
    stats->failed_errno = error ? error : EIO;
}

/* The first scan cannot distinguish malformed records from read errors.
 * Recheck under the writer lock before removing a malformed file. */
static void check_invalid(struct prune_walk *w, const char *id, const char *path) {
    int lock = backmux_store_lock(w->store->record_dir);
    if (lock < 0) { failed(w->stats, errno); return; }
    char *json = NULL;
    if (backmux_read_owned_file_no_symlink(path, &json) != 0) {
        if (errno != ENOENT) failed(w->stats, errno);
    } else {
        struct backmux_run_record current;
        errno = 0;
        bool loaded = backmux_parse_record_json(json, &current) == 0;
        bool valid = loaded && backmux_valid_record(&current) && !strcmp(current.id, id);
        if (!loaded && errno == ENOMEM) failed(w->stats, ENOMEM);
        else if (valid || backmux_existing_run_claimed(w->store, id)) w->stats->kept_changed++;
        else if (!unlink_record(path)) w->stats->corrupt_removed++;
        else if (errno != ENOENT) failed(w->stats, errno);
        if (loaded) backmux_free_run_record(&current);
        free(json);
    }
    backmux_store_unlock(lock);
}

static void prune_locked(struct prune_walk *w, const char *path, struct backmux_run_record *r,
                         const struct backmux_run_record *before) {
    enum run_state state = backmux_eval_state(r, w->boot_id);
    if (!backmux_same_execution(r, before)) w->stats->kept_changed++;
    else if (r->saved) w->stats->kept_saved++;
    else if (state == STATE_RUNNING || backmux_existing_run_claimed(w->store, r->id)) w->stats->kept_live++;
    else if (state != STATE_EXITED && state != STATE_FAILED && state != STATE_STALE) w->stats->kept_other++;
    else if (state == STATE_STALE && !w->include_stale) w->stats->kept_stale++;
    else if (w->only_stale && state != STATE_STALE) w->stats->kept_other++;
    else if (backmux_acp_msg_has_pending(w->store, r)) w->stats->kept_queued++;
    else if (backmux_history_retain_name(w->store, r)) failed(w->stats, errno);
    else if (unlink_record(path)) {
        if (errno != ENOENT) failed(w->stats, errno);
    } else {
        unlink_call_artifacts(w->store, r, true, w->diagnostics);
        unlink_public_index(w->store, r->id);
        w->stats->removed++;
    }
}

static int prune_record_cb(const char *id, const char *path, struct backmux_run_record *r, void *vctx) {
    struct prune_walk *w = vctx;
    if (!r) {
        check_invalid(w, id, path);
        return 0;
    }
    enum run_state st = backmux_eval_state(r, w->boot_id);
    /* The sweep accounts for everything it sees: live processes are end's
     * business, stale needs -a, and housekeeping never removes a saved
     * process record (delete does). */
    if (st == STATE_RUNNING) {
        w->stats->kept_live++;
    } else if (r->saved && (st == STATE_EXITED || st == STATE_FAILED || st == STATE_STALE)) {
        w->stats->kept_saved++;
    } else if (w->only_stale && st != STATE_STALE) {
        w->stats->kept_other++;
    } else if (st == STATE_STALE && !w->include_stale) {
        w->stats->kept_stale++;
    } else if (backmux_acp_msg_has_pending(w->store, r)) {
        w->stats->kept_queued++;
    } else if (st == STATE_EXITED || st == STATE_FAILED || st == STATE_STALE) {
        /* Under the store lock, as a targeted purge: a racing exit stamp
         * must not recreate the record after this unlink. */
        int lock_fd = backmux_store_lock(w->store->record_dir);
        if (lock_fd < 0) { failed(w->stats, errno); return 0; }
        struct backmux_run_record current;
        char current_path[BACKMUX_PATH_MAX];
        errno = 0;
        if (backmux_load_record_by_id(w->store->record_dir, id, &current, current_path, sizeof(current_path))) {
            if (errno != ENOENT) failed(w->stats, errno);
        } else {
            prune_locked(w, current_path, &current, r);
            backmux_free_run_record(&current);
        }
        backmux_store_unlock(lock_fd);
    } else w->stats->kept_other++;
    return 0;
}

static int cmd_prune_store_all(const struct backmux_store *store, int lost, struct bm_purge_counts *stats, FILE *diagnostics) {
    memset(stats, 0, sizeof(*stats));
    backmux_reconcile_prior_boot(store);
    char boot[128];
    struct prune_walk w = { store, backmux_boot_id_or_null(boot), lost != 0, lost == 2, stats, diagnostics };
    if (backmux_walk_records_checked(store->record_dir, prune_record_cb, &w)) {
        stats->scan_failed = true;
        fprintf(diagnostics, "backmux: error: could not finish reading the process store\n");
        return 4;
    }
    sweep_orphaned_artifacts(store, store->log_dir, transient, stats);
    sweep_orphaned_artifacts(store, store->console_dir, (const char *const[]){".sock", ".acp.sock", ".acp.lock", NULL}, stats);
    sweep_orphaned_artifacts(store, store->public_dir, (const char *const[]){".json", NULL}, stats);
    if (stats->artifact_failures)
        fprintf(diagnostics, "backmux: error: orphan cleanup reported %d failure%s\n",
                stats->artifact_failures, stats->artifact_failures == 1 ? "" : "s");
    sweep_tmp_litter(store->record_dir);
    if (strcmp(store->log_dir, store->record_dir) != 0) sweep_tmp_litter(store->log_dir);
    sweep_tmp_litter(store->public_dir);
    stats->history_failed = backmux_collect_history(store, w.boot_id, lost != 0, &stats->history_removed) != 0;
    int collected = stats->history_removed;
    if (collected) fprintf(diagnostics, "Removed %d log or recording file%s that %s not kept.\n", collected,
                           collected == 1 ? "" : "s", collected == 1 ? "was" : "were");
    if (stats->history_failed)
        fprintf(diagnostics, "backmux: error: could not remove every log and recording that is not kept\n");
    return stats->history_failed || stats->artifact_failures ? 4 : 0;
}

static int purge(const struct backmux_store *store, int lost, bool quiet,
                 struct bm_purge_counts *result, FILE *diagnostics) {
    struct bm_purge_counts stats;
    int rc = cmd_prune_store_all(store, lost, &stats, diagnostics);
    *result = stats;
    if (!quiet)
        fprintf(diagnostics, "Removed %d %s, unsaved process%s.\n", stats.removed, lost == 2 ? "lost" : "ended",
                      stats.removed == 1 ? "" : "es");
    if (!quiet && stats.orphaned)
        fprintf(diagnostics, "Removed %d orphaned artifact%s.\n", stats.orphaned, stats.orphaned == 1 ? "" : "s");
    if (!quiet && stats.kept_saved)
        fprintf(diagnostics, "Kept %d saved process%s.\n", stats.kept_saved, stats.kept_saved == 1 ? "" : "es");
    /* A plain purge keeps the lost ones, and says so. Why kept: a lost
     * process is one the person did not end - a restart took it - and its
     * record is what starts it again (recall, the launcher, a layout), so
     * sweeping it with the ended ones would throw away the terminal just
     * when it is wanted back. Why said: the sweep was silent, while the
     * launcher listed them, so a purge after a restart looked as if it had
     * not worked (seen: 6 removed, 24 still listed). */
    if (!quiet && stats.kept_stale > 0)
        fprintf(diagnostics, "Kept %d lost process%s (gone with no exit recorded, as after a restart): backmux purge lost removes %s.\n",
                      stats.kept_stale, stats.kept_stale == 1 ? "" : "es", stats.kept_stale == 1 ? "it" : "them");
    if (!quiet && stats.kept_queued > 0)
        fprintf(diagnostics, "Kept %d ended ACP broker%s with queued messages: backmux rm removes %s.\n",
                         stats.kept_queued, stats.kept_queued == 1 ? "" : "s", stats.kept_queued == 1 ? "it" : "them");
    if (stats.failed > 0) {
        fprintf(diagnostics, "backmux: error: %d process record%s could not be removed: %s\n", stats.failed,
                stats.failed == 1 ? "" : "s", strerror(stats.failed_errno));
        rc = 4;
    }
    return rc;
}

int backmux_cmd_purge_action(const struct backmux_invocation *inv, const struct backmux_store *user_store,
                             const struct backmux_store *system_store, int lost, bool system_scope) {
    struct bm_purge_counts stats;
    return purge(system_scope ? system_store : user_store, lost, inv && inv->quiet, &stats, stderr);
}

int bm_process_purge(const char *directory, bm_record_admit admit, void *context,
                     struct bm_purge_counts *result, char **message) {
    *message = NULL;
    struct backmux_invocation inv;
    struct backmux_store store;
    if (!directory || backmux_detect_invocation(&inv, false) ||
        backmux_init_personal_store(&inv, &store) || strcmp(directory, store.base)) return 3;
    size_t size = 0;
    FILE *stream = open_memstream(message, &size);
    if (!stream) return 2;
    int rc = admit(context) ? purge(&store, 0, false, result, stream) : 10;
    if (fclose(stream) && !rc) rc = 4;
    return rc;
}
