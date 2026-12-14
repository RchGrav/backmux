#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/runtime.h"
#include "backmux/runtime_internal.h"
#include "backmux/core.h"
#include "backmux/platform.h"
#include "backmux/store.h"
#include "backmux/term.h"

void backmux_record_watch_init(struct backmux_record_watch *rw, const char *record_dir) {
    backmux_event_watch_init(&rw->w);
    rw->record_dir = record_dir;
    rw->pid = 0;
    rw->armed = false;
    rw->pid_unwatched = false;
}

pid_t backmux_record_watch_pid(const struct backmux_run_record *r) {
    uint64_t here = backmux_current_pid_ns();
    return r->pid > 0 && (r->pid_ns == 0 || here == 0 || r->pid_ns == here) ? r->pid : 0;
}

bool backmux_record_watch_arm(struct backmux_record_watch *rw, pid_t pid) {
    if (rw->armed && pid == rw->pid) return false;
    /* First call, or a restart that runs the program under a new pid. */
    backmux_event_watch_close(&rw->w);
    backmux_event_watch_init(&rw->w);
    (void)backmux_event_watch_add_dir(&rw->w, rw->record_dir);
    /* ESRCH, or EINVAL from Linux when the pid still names the process group
     * or session of processes it left: the process is gone; nothing to watch. */
    rw->pid_unwatched = pid > 0 && !backmux_event_watch_add_pid(&rw->w, pid) && errno != ESRCH && errno != EINVAL;
    rw->pid = pid;
    rw->armed = true;
    return true;
}

unsigned backmux_record_watch_wait(struct backmux_record_watch *rw, int64_t left_ms) {
    int ms = left_ms < 0 || left_ms > INT_MAX ? -1 : (int)left_ms;
    /* A record folder the system cannot watch, or a pid it cannot (Linux
     * before 5.3 has no pidfd): look again every 100 ms. */
    if ((!rw->w.watching_path || rw->pid_unwatched) && (ms < 0 || ms > 100)) ms = 100;
    return backmux_event_watch_wait(&rw->w, ms);
}

/* Returns once the program has exited and every other process of its session
 * has too. The program's exit comes first (it may have left its group), then
 * each member's (backmux_wait_target_session_gone); both are events. With no
 * watch for the program (Linux before 5.3 has no pidfd), it returns after
 * 200 ms for the caller to look again. */
void backmux_wait_program_gone(const struct backmux_run_record *r) {
    pid_t pid = backmux_record_watch_pid(r);
    struct backmux_event_watch w;
    backmux_event_watch_init(&w);
    bool watched = pid > 0 && backmux_event_watch_add_pid(&w, pid);
    bool gone = !watched && pid > 0 && (errno == ESRCH || errno == EINVAL); /* as in arm */
    if (watched) (void)backmux_event_watch_wait(&w, -1);
    backmux_event_watch_close(&w);
    if ((watched || gone) && r->pgid > 1 && r->sid > 0) {
        (void)backmux_wait_target_session_gone(r, -1);
        return;
    }
    struct timespec sl = {.tv_sec = 0, .tv_nsec = 200 * 1000000L};
    while (nanosleep(&sl, &sl) != 0 && errno == EINTR) continue;
}

void backmux_record_watch_close(struct backmux_record_watch *rw) {
    backmux_event_watch_close(&rw->w);
    rw->armed = false;
}

/* docker wait for any process (no console needed): read the record again when
 * it changes or its program exits. */
int backmux_wait_record_exit(const struct backmux_store *store, const struct backmux_run_record *wanted,
                             const char *label, long timeout_ms) {
    const char *id = wanted->id;
    int64_t start = backmux_monotonic_ms(), unstamped_since = -1;
    struct backmux_record_watch rw;
    backmux_record_watch_init(&rw, store->record_dir);
    int rc;
    for (;;) {
        struct backmux_run_record cur;
        char path[BACKMUX_PATH_MAX];
        if (backmux_load_record_by_id(store->record_dir, id, &cur, path, sizeof(path)) != 0) {
            /* --rm removed it as it ended: report the exit it left behind. */
            int code;
            if (backmux_removed_execution(store, id, wanted->execution_id, &code, NULL)) {
                printf("%d\n", code);
                rc = 0;
                break;
            }
            fprintf(stderr, "backmux: %s was removed while waiting\n", label);
            rc = 5;
            break;
        }
        char boot[128];
        enum run_state st = backmux_eval_state(&cur, backmux_boot_id_or_null(boot));
        int code;
        bool has = backmux_execution_code(&cur, wanted, &code);
        bool replaced = !backmux_same_execution(&cur, wanted);
        bool records = backmux_call_records_exit(&cur);
        pid_t pid = backmux_record_watch_pid(&cur);
        backmux_free_run_record(&cur);
        if (has) {
            printf("%d\n", code);
            rc = 0;
            break;
        }
        if (replaced) {
            fprintf(stderr, "backmux wait: %s: another execution started and the previous exit status is unavailable\n", label);
            rc = 1;
            break;
        }
        if (st == STATE_STALE || st == STATE_FAILED || st == STATE_CREATED) {
            fprintf(stderr, "backmux wait: %s: exit status unavailable\n", label);
            rc = 1;
            break;
        }
        /* A plain -d process leaves nothing behind to record its exit code. */
        if (st == STATE_EXITED && !records) {
            fprintf(stderr, "backmux: %s has ended; started without -w, it records no exit code (start it "
                            "with backmux server -w to record one)\n", label);
            rc = 1;
            break;
        }
        /* A confirmed exit can precede its stamp. An unknown state supplies
         * no such evidence: keep waiting for an exit or the requested timeout. */
        int64_t now = backmux_monotonic_ms(), left = -1;
        if (st == STATE_EXITED && !has) {
            if (unstamped_since < 0) unstamped_since = now;
            if (now - unstamped_since >= 2000) {
                fprintf(stderr, "backmux: %s has ended; its exit code was not recorded within 2 seconds of detecting the exit\n", label);
                rc = 1;
                break;
            }
            left = 2000 - (now - unstamped_since);
        } else {
            unstamped_since = -1;
        }
        if (timeout_ms > 0) {
            int64_t timeout_left = timeout_ms - (now - start);
            if (timeout_left <= 0) {
                fprintf(stderr, "backmux: %s: wait timed out\n", label);
                rc = 7;
                break;
            }
            if (left < 0 || timeout_left < left) left = timeout_left;
        }
        if (backmux_record_watch_arm(&rw, pid)) continue; /* read again with the watch set */
        backmux_record_watch_wait(&rw, left);
    }
    backmux_record_watch_close(&rw);
    return rc;
}

void backmux_auto_remove_settle(const struct backmux_store *store, const char *id, const char *execution,
                                int timeout_ms) {
    int64_t until = backmux_monotonic_ms() + timeout_ms;
    struct backmux_record_watch rw;
    backmux_record_watch_init(&rw, store->record_dir);
    for (;;) {
        struct backmux_run_record r;
        char path[BACKMUX_PATH_MAX];
        if (backmux_load_record_by_id(store->record_dir, id, &r, path, sizeof(path)) != 0) break; /* already gone */
        char boot[128];
        const char *boot_id = backmux_boot_id_or_null(boot);
        bool auto_remove = r.auto_remove && !strcmp(r.execution_id, execution), stamped = r.has_exit_code;
        enum run_state st = backmux_eval_state(&r, boot_id);
        pid_t pid = backmux_record_watch_pid(&r);
        int64_t left = until - backmux_monotonic_ms();
        /* Prefer the reaper's stamp (it carries the exit code into the note);
         * past the timeout, a dead process is removed without one. */
        bool ended = st != STATE_RUNNING && (stamped || left <= 0);
        if (auto_remove && ended) {
            bool removed = false;
            (void)backmux_prune_execution(store, &r, boot_id, &removed);
        }
        backmux_free_run_record(&r);
        if (!auto_remove || ended || left <= 0) break; /* still running: the watcher keeps watching */
        if (backmux_record_watch_arm(&rw, pid)) continue;
        backmux_record_watch_wait(&rw, left);
    }
    backmux_record_watch_close(&rw);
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
    rc = backmux_wait_record_exit(&t.store, &r, label, timeout_ms);
    if (rc == 0) backmux_auto_remove_settle(&t.store, r.id, r.execution_id, 2000);
    backmux_free_run_record(&r);
    return rc;
}

int backmux_signal_pipe_open(int fds[2]) {
    fds[0] = fds[1] = -1;
    if (socketpair(AF_UNIX, SOCK_STREAM | SOCK_CLOEXEC, 0, fds) == 0) {
#ifdef BACKMUX_NEED_SOCKET_CLOEXEC
        (void)fcntl(fds[0], F_SETFD, FD_CLOEXEC);
        (void)fcntl(fds[1], F_SETFD, FD_CLOEXEC);
#endif
#ifdef SO_NOSIGPIPE
        int one = 1;
        (void)setsockopt(fds[1], SOL_SOCKET, SO_NOSIGPIPE, &one, sizeof(one));
#endif
        return 0;
    }
    return backmux_cloexec_pipe(fds);
}

void backmux_signal_pipe_send(int fd, char b) {
    if (fd < 0) return;
    int flags = 0;
#ifdef MSG_NOSIGNAL
    flags = MSG_NOSIGNAL;
#endif
    ssize_t n;
    do n = send(fd, &b, 1, flags); while (n < 0 && errno == EINTR);
    if (n >= 0 || errno != ENOTSOCK) return;
    /* Fallback when backmux_signal_pipe_open fell back to a pipe (e.g.
     * Unix sockets denied): suppress SIGPIPE for this single-byte write. */
    struct sigaction ign = {0}, old = {0};
    ign.sa_handler = SIG_IGN;
    sigemptyset(&ign.sa_mask);
    bool swapped = sigaction(SIGPIPE, &ign, &old) == 0;
    do n = write(fd, &b, 1); while (n < 0 && errno == EINTR);
    (void)n;
    if (swapped) (void)sigaction(SIGPIPE, &old, NULL);
}

void backmux_mark_finished_and_notify(const struct backmux_store *store, const char *id, int status, pid_t pid,
                                      int record_ready_fd, int done_fd) {
    if (record_ready_fd >= 0) {
        backmux_wait_record_ready(record_ready_fd);
        /* On 'R', the parent has already atomically written the record (and
         * public index). On EOF without 'R', the parent aborted or died before
         * signaling; a single attempt stamps the record if it was written and
         * returns ENOENT immediately if launch rolled back. */
        (void)backmux_mark_run_finished(store, id, status, pid);
    } else {
        /* Fallback when no record-ready pipe was provided: watch record_dir
         * for the parent's atomic record write up to 5 s (polling at 100 ms
         * only when the OS/FS cannot watch record_dir). */
        struct backmux_event_watch watch;
        backmux_event_watch_init(&watch);
        (void)backmux_event_watch_add_dir(&watch, store->record_dir);
        int64_t deadline = backmux_monotonic_ms() + 5000;
        for (;;) {
            int rc = backmux_mark_run_finished(store, id, status, pid);
            if (rc == 0 || rc == 1) break;
            int64_t remain = deadline - backmux_monotonic_ms();
            if (remain <= 0) break;
            int wait_ms = watch.watching_path ? (int)remain : (remain < 100 ? (int)remain : 100);
            (void)backmux_event_watch_wait(&watch, wait_ms);
        }
        backmux_event_watch_close(&watch);
    }
    if (done_fd >= 0) close(done_fd);
}

/* docker run parity: a foreground launch exits with the held process's exit
 * status once it ends. An interrupted tail leaves the process held: exit 0. */
int backmux_foreground_exit_status(const struct backmux_store *store, const struct backmux_run_record *wanted) {
    const char *id = wanted->id;
    char boot[128] = {0};
    bool have_boot = backmux_current_boot_id(boot, sizeof(boot));
    struct backmux_event_watch watch;
    backmux_event_watch_init(&watch);
    bool watching = false;
    int64_t deadline = backmux_monotonic_ms() + 5000;
    for (;;) {
        struct backmux_run_record r = {0};
        char path[BACKMUX_PATH_MAX];
        int code;
        if (backmux_load_record_by_id(store->record_dir, id, &r, path, sizeof(path)) != 0) {
            if (!backmux_removed_execution(store, id, wanted->execution_id, &code, NULL)) break;
            if (watching) backmux_event_watch_close(&watch);
            return code;
        }
        bool replaced = !backmux_same_execution(&r, wanted);
        bool marked = backmux_execution_code(&r, wanted, &code);
        enum run_state st = replaced || marked ? STATE_EXITED : backmux_eval_state(&r, have_boot ? boot : NULL);
        backmux_free_run_record(&r);
        /* The stamp first: an exited program whose background child still
         * holds its process group has ended, with its own exit code. */
        if (marked) {
            if (watching) backmux_event_watch_close(&watch);
            return code;
        }
        if (replaced) break;
        if (st == STATE_RUNNING) {
            if (watching) backmux_event_watch_close(&watch);
            return 0;
        }
        int64_t remain = deadline - backmux_monotonic_ms();
        if (remain <= 0) break;
        if (!watching) {
            (void)backmux_event_watch_add_dir(&watch, store->record_dir);
            watching = true;
            continue; /* re-check after arming watch so a concurrent rename is never missed */
        }
        /* Documented fallback to 100 ms only when the OS/FS cannot watch record_dir. */
        int wait_ms = watch.watching_path ? (int)remain : (remain < 100 ? (int)remain : 100);
        (void)backmux_event_watch_wait(&watch, wait_ms);
    }
    if (watching) backmux_event_watch_close(&watch);
    fprintf(stderr, "backmux: exit status unknown for process %.12s\n", id);
    return 1;
}
