#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/runtime.h"
#include "backmux/runtime_internal.h"
#include "backmux/core.h"
#include "backmux/platform.h"
#include "backmux/store.h"
#include "backmux/console.h"
#include "backmux/console_internal.h"
#include "backmux/term.h"
#include "indexed_log.h"

/* ---- signal-target safety chain -------------------------------------- */

enum signal_validation_state { SIGNAL_TARGET_RUNNING, SIGNAL_TARGET_EXITED };

static int refuse_signal(const char *id, const char *why) {
    fprintf(stderr, "backmux: error: process %s %s\n", id, why);
    return 2;
}

/* The safety chain: boot-id -> starttime -> exe dev/ino -> pgid/sid. A process
 * is signaled only when the live process tree still matches the recorded
 * identity; a record with no identity token is refused outright. */
static int validate_signal_target(const char *id,
                                  const struct backmux_run_record *r,
                                  bool require_live,
                                  enum signal_validation_state *state_out) {
    if (state_out) *state_out = SIGNAL_TARGET_RUNNING;
    if (r->pgid <= 1) {
        fprintf(stderr, "backmux: error: invalid pgid %ld in record file\n", (long)r->pgid);
        return 5;
    }
    if (r->sid <= 0) {
        fprintf(stderr, "backmux: error: invalid sid %ld in record file\n", (long)r->sid);
        return 5;
    }

    char boot[128];
    const char *boot_id = backmux_boot_id_or_null(boot);
    if ((r->has_state && !strcmp(r->state, "lost")) || (r->has_boot && boot_id && strcmp(r->boot_id, boot_id) != 0))
        return refuse_signal(id, "is lost: its process is gone, so there is nothing to signal");

    bool have_identity_token = r->proc_starttime_ticks != 0 || (r->exe_dev != 0 && r->exe_ino != 0);
    char leader_state = 0;
    uint64_t leader_starttime = 0;
    bool have_leader_stat = backmux_read_proc_stat_tokens(r->pid, &leader_state, &leader_starttime) == 0;
    if (have_leader_stat && leader_state != 'Z') {
        if (r->proc_starttime_ticks != 0 && leader_starttime != r->proc_starttime_ticks)
            return refuse_signal(id, "process identity differs from the record and cannot be signaled");
        if (r->proc_starttime_ticks == 0 && r->exe_dev != 0 && r->exe_ino != 0) {
            uint64_t exe_dev = 0;
            uint64_t exe_ino = 0;
            if (backmux_read_proc_exe(r->pid, &exe_dev, &exe_ino) == 0 &&
                (exe_dev != r->exe_dev || exe_ino != r->exe_ino))
                return refuse_signal(id, "process identity differs from the record and cannot be signaled");
        }
        pid_t current_pgid = getpgid(r->pid);
        pid_t current_sid = getsid(r->pid);
        if ((current_pgid >= 0 && current_pgid != r->pgid) ||
            (current_sid >= 0 && current_sid != r->sid))
            return refuse_signal(id, "process group/session differs from the record and cannot be signaled");
        if (current_pgid >= 0 && current_sid >= 0) {
            if (!have_identity_token)
                return refuse_signal(id, "has no recorded process identity token and cannot be signaled");
            return 0;
        }
    }
    if (have_leader_stat && r->proc_starttime_ticks != 0 && leader_starttime != r->proc_starttime_ticks)
        return refuse_signal(id, "process identity differs from the record and cannot be signaled");

    /* Leader gone, group live: there is nothing left to compare the recorded
     * identity against, and no atomic verify-and-signal exists for a process
     * group. Matching the recorded pgid+sid within the same boot is the
     * deliberate best effort SPEC.md states; the zombie-leader test pins it. */
    enum group_liveness gl = backmux_group_session_liveness(r->pgid, r->sid);
    if (gl == GROUP_LIVE) {
        if (!have_identity_token)
            return refuse_signal(id, "has no recorded process identity token and cannot be signaled");
        return 0;
    }
    if (gl == GROUP_EMPTY || gl == GROUP_ZOMBIE_ONLY) {
        if (require_live)
            return refuse_signal(id, "is not running and cannot be printed as a signal command");
        if (state_out) *state_out = SIGNAL_TARGET_EXITED;
        return 0;
    }

    return refuse_signal(id, "could not be tied to its recorded process group/session and cannot be signaled");
}

/* ---- end/stop/kill ---------------------------------------------------- */

/* A console process running where this shell cannot see its pid (another PID
 * namespace): follow the chain of command and ask its broker - which can see
 * its program - to signal it. 0 when asked, -1 when no broker answers. */
static int signal_through_broker(const struct backmux_run_record *r, int sig) {
    char req[32];
    snprintf(req, sizeof(req), "signal sig=%d", sig);
    unsigned char *reply = NULL;
    size_t len = 0;
    bool ok = backmux_console_request(r->console_sock, req, strlen(req), &reply, &len) == 0 && reply &&
              strncmp((const char *)reply, "ok", 2) == 0;
    free(reply);
    return ok ? 0 : -1;
}

/* Why this shell cannot end a process it can see in the store but not as a
 * process: it runs (or ran) in another PID namespace. */
static void not_running_here(const struct backmux_run_record *r, bool can_tell) {
    const char *label = r->has_name && r->name[0] ? r->name : r->id;
    if (can_tell)
        fprintf(stderr,
                "backmux: %s is not running in this environment: it runs in another PID namespace (the shell that "
                "started it), and can be ended only from there. Processes started with -dt can be ended from any shell.\n",
                label);
    else
        fprintf(stderr,
                "backmux: %s is not running in this environment, and this shell cannot tell whether it still runs in "
                "the one that started it (no exit was recorded). End it from there; to drop the record, "
                "backmux delete %s.\n", label, label);
}

/* Whether the process has stopped running, as this shell can tell, now. *pid is
 * the program's pid when it runs in this PID namespace, else 0. */
static bool call_ended_now(const struct backmux_store *store, const char *id, pid_t *pid) {
    struct backmux_run_record cur;
    char path[BACKMUX_PATH_MAX], boot[128];
    *pid = 0;
    if (backmux_load_record_by_id(store->record_dir, id, &cur, path, sizeof(path)) != 0) {
        int code;
        return backmux_auto_removed_exit(store, id, &code);
    }
    enum run_state st = backmux_eval_state(&cur, backmux_boot_id_or_null(boot));
    uint64_t here = backmux_current_pid_ns();
    if (cur.pid > 0 && (cur.pid_ns == 0 || here == 0 || cur.pid_ns == here)) *pid = cur.pid;
    backmux_free_run_record(&cur);
    return st == STATE_EXITED || st == STATE_FAILED || st == STATE_STALE;
}

/* Whether the process has stopped running, as this shell can tell, within ms.
 * The record is read again when the record folder changes (the exit stamp) or
 * the program's pid exits. */
static bool call_ended_within(const struct backmux_store *store, const char *id, int ms) {
    int64_t until = backmux_monotonic_ms() + (ms > 0 ? ms : 0);
    struct backmux_event_watch watch;
    backmux_event_watch_init(&watch);
    bool armed = false, ended = false;
    for (;;) {
        pid_t pid;
        if ((ended = call_ended_now(store, id, &pid))) break;
        int64_t left = until - backmux_monotonic_ms();
        if (left <= 0) break;
        if (!armed) {
            (void)backmux_event_watch_add_dir(&watch, store->record_dir);
            if (pid > 0) (void)backmux_event_watch_add_pid(&watch, pid);
            armed = true;
            continue; /* read again: a change before the watch was set is not missed */
        }
        /* A record folder the system cannot watch: look again every 100 ms. */
        int wait_ms = watch.watching_path ? (int)left : left < 100 ? (int)left : 100;
        (void)backmux_event_watch_wait(&watch, wait_ms);
    }
    backmux_event_watch_close(&watch);
    return ended;
}

/* One target: load, validate, then either print the equivalent kill command
 * (--print revalidates with require_live) or deliver sig with the graceful
 * TERM -> revalidate -> KILL escalation. */
int backmux_signal_one_timeout(const struct backmux_store *store, const char *id, int sig, int graceful, bool print_cmd,
                            int timeout, bool *already_done) {
    struct backmux_run_record r;
    char path[BACKMUX_PATH_MAX];
    *already_done = false;
    if (backmux_load_record_by_id(store->record_dir, id, &r, path, sizeof(path)) != 0) return 5;
    if (sig == BACKMUX_SIG_END) sig = r.recipe.mode_tty ? SIGHUP : SIGTERM; /* runtime.h says why */
    char boot[128];
    int rc = 0;
    uint64_t here = backmux_current_pid_ns();
    bool foreign = r.pid_ns != 0 && here != 0 && r.pid_ns != here;
    bool remote = r.recipe.has_host; /* its broker passes signals to the relay, and the exit comes from the machine */
    if (foreign || remote) {
        enum run_state st = backmux_eval_state(&r, backmux_boot_id_or_null(boot));
        if (st == STATE_STALE) {
            rc = refuse_signal(id, remote ? "is lost: this machine lost track of it; backmux start reconnects to it if it still runs there"
                                          : "is lost: its process is gone, so there is nothing to signal");
            goto out;
        }
        if (st == STATE_EXITED || st == STATE_FAILED) {
            if (print_cmd) rc = refuse_signal(id, "is not running and cannot be printed as a signal command");
            else *already_done = true;
            goto out;
        }
        if (remote && print_cmd) {
            rc = refuse_signal(id, "runs on a remote machine: there is no kill command for it here");
            goto out;
        }
        if (!r.has_console || print_cmd) {
            /* A -d process has no broker to ask (it stays the minimal mode), and
             * there is no kill command to print for a pid that means nothing
             * here. */
            not_running_here(&r, st == STATE_RUNNING);
            rc = 3;
            goto out;
        }
        if (signal_through_broker(&r, sig) != 0) {
            if (call_ended_within(store, id, 0)) *already_done = true;
            else {
                fprintf(stderr, "backmux: cannot reach %s's console to signal it; its exit is not confirmed\n",
                        r.has_name ? r.name : r.id);
                rc = 3;
            }
            goto out;
        }
        if (graceful != BACKMUX_SIGNAL_GRACE) {
            if (remote && sig == SIGKILL && !call_ended_within(store, id, BACKMUX_REMOTE_CONFIRM_MS))
                backmux_remote_unconfirmed(&r), rc = 4;
            goto out;
        }
        if (call_ended_within(store, id, timeout)) goto out;
        if (signal_through_broker(&r, SIGKILL) != 0) {
            if (!call_ended_within(store, id, 0)) {
                fprintf(stderr, "backmux: cannot reach %s's console to finish stopping it; its exit is not confirmed\n",
                        r.has_name ? r.name : r.id);
                rc = 3;
            }
            goto out;
        }
        if (call_ended_within(store, id, remote ? BACKMUX_REMOTE_CONFIRM_MS : 1000)) goto out;
        if (remote) backmux_remote_unconfirmed(&r);
        rc = 4;
        goto out;
    }
    enum signal_validation_state state = SIGNAL_TARGET_RUNNING;
    rc = validate_signal_target(id, &r, print_cmd, &state);
    if (rc != 0) goto out;
    if (print_cmd) {
        if (sig == SIGKILL || sig == SIGHUP || sig == SIGTERM)
            printf("kill -%s -- -%ld\n", sig == SIGKILL ? "KILL" : sig == SIGHUP ? "HUP" : "TERM", (long)r.pgid);
        else printf("kill -%d -- -%ld\n", sig, (long)r.pgid);
        goto out;
    }
    if (state == SIGNAL_TARGET_EXITED) { *already_done = true; goto out; }
    if (kill(-r.pgid, sig) != 0) {
        if (errno == ESRCH) *already_done = true;
        else rc = errno == EPERM ? 3 : 4;
        goto out;
    }
    if (graceful != BACKMUX_SIGNAL_GRACE) { if (graceful == BACKMUX_SIGNAL_NOW) backmux_report_session_escapees(&r); goto out; }
    if (backmux_wait_target_group_gone(&r, timeout)) { backmux_report_session_escapees(&r); goto out; }
    state = SIGNAL_TARGET_RUNNING;
    rc = validate_signal_target(id, &r, false, &state);
    if (rc != 0) goto out;
    if (state == SIGNAL_TARGET_EXITED) { *already_done = true; goto out; }
    if (kill(-r.pgid, SIGKILL) != 0 && errno != ESRCH) {
        rc = errno == EPERM ? 3 : 4;
        goto out;
    }
    if (backmux_wait_target_group_gone(&r, 1000)) { backmux_report_session_escapees(&r); goto out; }
    rc = 4;
out:
    backmux_free_run_record(&r);
    return rc;
}

int backmux_signal_one(const struct backmux_store *store, const char *id, int sig, int graceful, bool print_cmd,
                    bool *already_done) {
    return backmux_signal_one_timeout(store, id, sig, graceful, print_cmd, STOP_TIMEOUT_MS, already_done);
}

int backmux_cmd_signal_action(const struct backmux_invocation *inv,
                             const struct backmux_store *user_store,
                             const struct backmux_store *system_store,
                             const char *command,
                             int argc,
                             char **argv,
                             int sig,
                             bool graceful,
                             bool all,
                             bool print_cmd) {
    if (argc <= 0) {
        fprintf(stderr, "usage: backmux %s <target>...\n", command);
        return BACKMUX_EXIT_USAGE;
    }
    struct backmux_resolved_target *targets = NULL;
    int ntargets = 0;
    /* Each target on its own, as docker stop a b c does: one that cannot be
     * resolved (or reached) is reported and skipped, the rest are still
     * ended, and the exit code is the worst of them. Why: `backmux end a b
     * c` with one mistyped name used to end none, leaving the others running
     * while it looked like a typo. */
    int worst = 0;
    bool noted_ended = false; /* said "already exited": not also "nothing to" */
    for (int i = 0; i < argc; i++) {
        struct backmux_resolved_target *one = NULL;
        int none = 0;
        /* A process from another PID namespace that this shell cannot judge does
         * not match a running-only target; say why instead of "no match". */
        if (!print_cmd && !backmux_token_resolves(inv, user_store, system_store, command, argv[i]) &&
            backmux_token_resolves(inv, user_store, system_store, "inspect", argv[i])) {
            struct backmux_resolved_target t;
            bool hit = false;
            if (backmux_resolve_single(inv, user_store, system_store, "inspect", "inspect", argv[i], &t, &hit) == 0 && hit) {
                struct backmux_run_record r;
                char path[BACKMUX_PATH_MAX], boot[128];
                if (backmux_load_record_by_id(t.store.record_dir, t.id, &r, path, sizeof(path)) == 0) {
                    uint64_t here = backmux_current_pid_ns();
                    bool foreign = r.pid_ns != 0 && here != 0 && r.pid_ns != here;
                    enum run_state st = backmux_eval_state(&r, backmux_boot_id_or_null(boot));
                    bool unknown = st == STATE_UNKNOWN;
                    /* A known process that has already ended: nothing to do,
                     * which is success (backmux help scripting: "includes
                     * known name with nothing to do"). Why: "no process
                     * matches" denied a process that list -a and purge find, and
                     * exit 5 failed a cleanup step whose goal already held. */
                    bool ended = st == STATE_EXITED || st == STATE_FAILED || st == STATE_STALE;
                    if (foreign && unknown) not_running_here(&r, false);
                    if (ended) {
                        char display[ID_DISPLAY_HEX_LEN + 1];
                        backmux_run_id_display(r.id, display);
                        backmux_sig_note(inv, "backmux: %s already exited\n", r.has_name ? r.name : display);
                    }
                    backmux_free_run_record(&r);
                    if (foreign && unknown) {
                        if (3 > worst) worst = 3;
                        continue;
                    }
                    if (ended) {
                        noted_ended = true;
                        continue;
                    }
                }
            }
        }
        int rc = backmux_resolve_action_token(inv, user_store, system_store, command, argv[i], all, &one, &none);
        if (rc != 0) {
            free(one);
            if (rc > worst) worst = rc;
            continue;
        }
        if (none > 0) {
            struct backmux_resolved_target *next = realloc(targets, (size_t)(ntargets + none) * sizeof(*targets));
            if (!next) {
                free(one);
                free(targets);
                return 3;
            }
            targets = next;
            memcpy(targets + ntargets, one, (size_t)none * sizeof(*targets));
            ntargets += none;
        }
        free(one);
    }
    if (ntargets == 0) {
        free(targets);
        if (worst == 0 && !noted_ended) backmux_sig_note(inv, "backmux: nothing to %s\n", command);
        return worst;
    }
    /* Root-managed targets a non-root caller cannot signal: reported, and
     * dropped from the list, the rest still ended. */
    int kept = 0;
    for (int i = 0; i < ntargets; i++) {
        if (targets[i].requires_root) {
            int rc = backmux_report_requires_root(targets[i].id);
            if (rc > worst) worst = rc;
            continue;
        }
        targets[kept++] = targets[i];
    }
    ntargets = kept;
    int rc = backmux_signal_targets(inv, targets, ntargets, command, sig, graceful, print_cmd);
    free(targets);
    return rc > worst ? rc : worst;
}

/* ---- single-target prologue (tail / inspect / logs) ------------------- */

/* Resolve a single-target token; on a hit the target is copied out and the
 * list freed. *hit false means the caller returns rc as its exit status
 * (covers resolve errors and the friendly "nothing to <verb>" no-op). */
int backmux_resolve_single(const struct backmux_invocation *inv,
                          const struct backmux_store *user_store,
                          const struct backmux_store *system_store,
                          const char *command,
                          const char *verb,
                          const char *token,
                          struct backmux_resolved_target *out,
                          bool *hit) {
    struct backmux_resolved_target *targets = NULL;
    int ntargets = 0;
    *hit = false;
    int rc = backmux_resolve_action_token(inv, user_store, system_store, command, token, false, &targets, &ntargets);
    if (rc == 0 && ntargets == 0) {
        backmux_sig_note(inv, "backmux: nothing to %s\n", verb);
    } else if (rc == 0) {
        *out = targets[0];
        *hit = true;
    }
    free(targets);
    return rc;
}

/* Requires-root gate + record load; *ok false means the caller returns rc. */
int backmux_load_target_record(const struct backmux_resolved_target *target,
                              bool need_log,
                              struct backmux_run_record *r,
                              char *path,
                              size_t path_len,
                              bool *ok) {
    *ok = false;
    if (target->requires_root) return backmux_report_requires_root(target->id);
    (void)backmux_refresh_terminal(target->store.record_dir, target->id);
    if (backmux_load_record_by_id(target->store.record_dir, target->id, r, path, path_len) != 0) return 5;
    if (need_log && !r->has_log) {
        fprintf(stderr, "backmux: record has no log path: %s\n", target->id);
        backmux_free_run_record(r);
        return 5;
    }
    *ok = true;
    return 0;
}

/* ---- raw tail ---------------------------------------------------------- */

struct tail_state {
    const struct backmux_store *store;
    const struct backmux_run_record *r;
    const char *boot_id;
    int64_t stopped_ms;
    dev_t rec_dev;
    ino_t rec_ino;
    off_t rec_size;
};

static bool record_stamped_or_gone(const struct backmux_store *store, const struct backmux_run_record *r,
                                   dev_t *dev, ino_t *ino, off_t *size) {
    char rec_path[BACKMUX_PATH_MAX];
    if (backmux_checked_snprintf(rec_path, sizeof(rec_path), "%s/%s.json", store->record_dir, r->id) != 0)
        return false;
    struct stat st;
    if (stat(rec_path, &st) != 0) return errno == ENOENT;
    if (*ino != 0 && st.st_dev == *dev && st.st_ino == *ino && st.st_size == *size) return false;
    struct backmux_run_record current;
    char path[BACKMUX_PATH_MAX];
    if (backmux_load_record_by_id(store->record_dir, r->id, &current, path, sizeof(path)) != 0) return true;
    bool published = current.has_exit_code || current.has_term_signal || strcmp(current.run_id, r->run_id) != 0;
    backmux_free_run_record(&current);
    *dev = st.st_dev;
    *ino = st.st_ino;
    *size = st.st_size;
    return published;
}

static int tail_call_ended(void *ctx, int *deadline_ms) {
    struct tail_state *t = ctx;
    if (deadline_ms) *deadline_ms = -1;
    if (t->store && backmux_call_records_exit(t->r) &&
        record_stamped_or_gone(t->store, t->r, &t->rec_dev, &t->rec_ino, &t->rec_size))
        return BACKMUX_FILE_DONE;
    if (backmux_eval_state(t->r, t->boot_id) == STATE_RUNNING) return BACKMUX_FILE_RUNNING;
    if (!t->store || !backmux_call_records_exit(t->r)) return BACKMUX_FILE_DONE;
    int64_t now = backmux_monotonic_ms();
    if (!t->stopped_ms) t->stopped_ms = now;
    int64_t elapsed = now - t->stopped_ms;
    if (elapsed >= 2000) return BACKMUX_FILE_DONE;
    if (deadline_ms) *deadline_ms = (int)(2000 - elapsed);
    return BACKMUX_FILE_STAMPING;
}

/* This run's output, from where it starts in the log (redials append to one
 * log; the earlier runs are not this run's). */
int backmux_print_run_log(const struct backmux_run_record *r) {
    struct backmux_indexed_log indexed;
    if (backmux_indexed_log_open(&indexed, r->log_path, r->log_start) == 0) {
        indexed.compressed = r->recipe.compressed_output;
        char buf[4096];
        ssize_t n;
        int rc = 0;
        while ((n = read(indexed.index, buf, sizeof(buf))) > 0 &&
               (rc = backmux_indexed_log_consume(&indexed, buf, (size_t)n)) == 0) continue;
        if (n < 0) rc = -1;
        if (!rc) rc = backmux_indexed_log_drain_legacy(&indexed);
        backmux_indexed_log_close(&indexed);
        return rc;
    }
    if (r->recipe.compressed_output) return -1;
    int fd = open(r->log_path, O_RDONLY | O_CLOEXEC | O_NOFOLLOW);
    if (fd < 0) return -1;
    if (r->log_start > 0) (void)lseek(fd, (off_t)r->log_start, SEEK_SET);
    char buf[4096];
    ssize_t n;
    while ((n = read(fd, buf, sizeof(buf))) > 0)
        if (backmux_write_all(STDOUT_FILENO, buf, (size_t)n) != 0) break;
    close(fd);
    return 0;
}

int backmux_tail_log_until_exit(const struct backmux_store *store, const struct backmux_run_record *r,
                                bool from_end, bool follow_until_exit) {
    int fd = open(r->log_path, O_RDONLY | O_CLOEXEC | O_NOFOLLOW);
    if (fd < 0) backmux_die_errno("backmux: failed to open log for tail");
    char boot[128] = {0};
    struct tail_state t = {.store = store, .r = r, .boot_id = r->has_boot ? backmux_boot_id_or_null(boot) : NULL};
    if (from_end) lseek(fd, 0, SEEK_END);
    uint64_t here = backmux_current_pid_ns();
    bool foreign = r->pid_ns != 0 && here != 0 && r->pid_ns != here;
    struct backmux_file_events ev = {
        .notify_fd = -1,
        .out_path = r->log_path,
        .record_dir = store ? store->record_dir : NULL,
        .pid = foreign ? 0 : r->pid,
    };
    /* Logs are the raw bytes the program wrote; following is a straight copy
     * to stdout, through the one client loop. Ctrl-C (SIGINT) stops following,
     * never the process: a follower is watching a log, not on the process. */
    struct backmux_client c = {
        .out_fd = fd,
        .out_is_file = true,
        .file_done = follow_until_exit ? tail_call_ended : NULL,
        .file_events = follow_until_exit ? &ev : NULL,
        .in_fd = -1,
        .want_sigint = true,
        .ctx = &t,
    };
    enum backmux_client_end end = backmux_client_run(&c);
    int run_errno = errno;
    close(fd);
    if (end == BACKMUX_CLIENT_ERROR && run_errno == EPIPE) {
        /* The reader went away (`backmux logs x | head`): end quietly, as a
         * writer to a closed pipe does. */
        signal(SIGPIPE, SIG_DFL);
        raise(SIGPIPE);
    }
    errno = run_errno;
    if (end == BACKMUX_CLIENT_ERROR) backmux_die_errno("backmux: failed while tailing log");
    if (end == BACKMUX_CLIENT_SIGNALED) backmux_term_reraise_stop();
    return 0;
}

/* Follow foreground output while forwarding interrupts and handling detach. */

struct live_stream_decoder {
    unsigned char hdr[BACKMUX_LIVE_HDR_SIZE];
    size_t used, remaining;
    int fd;
    bool split_output;
    uint64_t log_pos;
    bool have_pos, resumed;
};

struct launch_follow {
    struct tail_state t;
    struct backmux_indexed_log indexed;
    struct live_stream_decoder live_dec;
    bool detached;
};

static uint64_t unpack_be64(const unsigned char *p) {
    uint64_t v = 0;
    for (int i = 0; i < 8; i++) v = (v << 8) | p[i];
    return v;
}

static int follow_output(void *ctx, const char *buf, size_t size) {
    return backmux_indexed_log_consume(&((struct launch_follow *)ctx)->indexed, buf, size);
}

static int follow_live_output(void *ctx, const char *buf, size_t size) {
    struct live_stream_decoder *d = &((struct launch_follow *)ctx)->live_dec;
    size_t pos = 0;
    while (pos < size) {
        if (d->remaining == 0) {
            size_t need = BACKMUX_LIVE_HDR_SIZE - d->used;
            size_t take = size - pos < need ? size - pos : need;
            memcpy(d->hdr + d->used, buf + pos, take);
            d->used += take;
            pos += take;
            if (d->used < BACKMUX_LIVE_HDR_SIZE) continue;
            d->used = 0;
            unsigned char tag = d->hdr[0];
            size_t plen = ((size_t)d->hdr[1] << 8) | d->hdr[2];
            uint64_t log_start = unpack_be64(d->hdr + 3);
            if (tag == 'R') {
                if (!d->have_pos) {
                    d->log_pos = log_start;
                    d->have_pos = true;
                }
                d->resumed = true;
                return 1; /* switch to .log catch-up */
            }
            d->log_pos = log_start;
            d->have_pos = true;
            d->fd = (tag == 'E' && d->split_output) ? STDERR_FILENO : STDOUT_FILENO;
            d->remaining = plen;
            continue;
        }
        size_t take = size - pos < d->remaining ? size - pos : d->remaining;
        if (backmux_write_all(d->fd, buf + pos, take) != 0) return -1;
        d->log_pos += take;
        pos += take;
        d->remaining -= take;
    }
    return 0;
}

static int follow_interrupt(void *ctx) {
    struct launch_follow *f = ctx;
    enum signal_validation_state st;
    /* the same safety chain as backmux end: never signal a reused pid */
    if (validate_signal_target(f->t.r->id, f->t.r, false, &st) == 0 && st == SIGNAL_TARGET_RUNNING)
        (void)kill(-f->t.r->pgid, SIGINT);
    return 0;
}

static int follow_detach(void *ctx) {
    ((struct launch_follow *)ctx)->detached = true;
    return 1;
}

static enum backmux_client_end follow_file_from(struct launch_follow *f, const struct backmux_store *store,
                                              const struct backmux_run_record *r, int notify_fd,
                                              bool keyboard, struct backmux_term_detach *keys,
                                              bool have_resume, uint64_t log_pos, int *run_errno_out) {
    off_t start_log = have_resume ? (off_t)log_pos : (off_t)r->log_start;
    bool indexed = (r->recipe.split_output || r->recipe.compressed_output) &&
                   backmux_indexed_log_open(&f->indexed, r->log_path, start_log) == 0;
    f->indexed.compressed = r->recipe.compressed_output;
    int fd = indexed ? f->indexed.index : r->recipe.compressed_output ? -1 :
                                       backmux_open_owned_file_no_symlink(r->log_path, NULL);
    if (fd < 0) backmux_die_errno("backmux: failed to open process output");
    if (!indexed && start_log > 0) (void)lseek(fd, start_log, SEEK_SET);
    char index_path[BACKMUX_PATH_MAX] = {0};
    const char *watch_path = r->log_path;
    if (indexed && backmux_output_index_path(r->log_path, index_path, sizeof(index_path)) == 0)
        watch_path = index_path;
    uint64_t here = backmux_current_pid_ns();
    bool foreign = r->pid_ns != 0 && here != 0 && r->pid_ns != here;
    struct backmux_file_events ev = {
        .notify_fd = notify_fd,
        .out_path = watch_path,
        .record_dir = store ? store->record_dir : NULL,
        .pid = foreign ? 0 : r->pid,
    };
    struct backmux_client c = {
        .out_fd = fd,
        .out_is_file = true,
        .file_done = tail_call_ended,
        .file_events = &ev,
        .on_output = indexed ? follow_output : NULL,
        .in_fd = keyboard ? STDIN_FILENO : -1,
        .keys = keyboard ? keys : NULL,
        .on_detach = follow_detach,
        .on_interrupt = follow_interrupt,
        .want_sigint = true,
        .ctx = f,
    };
    enum backmux_client_end end = backmux_client_run(&c);
    *run_errno_out = errno;
    if (indexed) {
        if (end == BACKMUX_CLIENT_OUTPUT_ENDED && backmux_indexed_log_drain_legacy(&f->indexed) != 0)
            end = BACKMUX_CLIENT_ERROR, *run_errno_out = errno;
        backmux_indexed_log_close(&f->indexed);
    } else close(fd);
    return end;
}

int backmux_follow_launched_call(const struct backmux_invocation *inv, const struct backmux_store *store,
                                 const struct backmux_run_record *r, const char *label, int notify_fd, int live_fd) {
    char boot[128] = {0};
    struct launch_follow f = {
        .t = {.store = store, .r = r, .boot_id = r->has_boot ? backmux_boot_id_or_null(boot) : NULL},
        .live_dec = {.split_output = r->recipe.split_output},
    };
    /* Only the terminal's foreground job may read its keyboard. */
    bool keyboard = isatty(STDIN_FILENO) && tcgetpgrp(STDIN_FILENO) == getpgrp();
    struct backmux_term_saved saved;
    memset(&saved, 0, sizeof(saved));
    struct backmux_term_detach keys;
    unsigned char dk[BACKMUX_TERM_DETACH_MAX_KEYS];
    size_t ndk = backmux_console_get_detach_keys(dk, sizeof(dk));
    backmux_term_detach_init(&keys, dk, ndk);
    backmux_term_detach_set_interrupt(&keys, 0x03); /* Ctrl-C */
    if (keyboard) (void)backmux_term_input_enter(STDIN_FILENO, BACKMUX_TERM_INPUT_KEYS, &saved);
    int run_errno = 0;
    enum backmux_client_end end;
    if (live_fd >= 0) {
        struct backmux_client c = {
            .out_fd = live_fd,
            .out_is_file = false,
            .on_output = follow_live_output,
            .in_fd = keyboard ? STDIN_FILENO : -1,
            .keys = keyboard ? &keys : NULL,
            .on_detach = follow_detach,
            .on_interrupt = follow_interrupt,
            .want_sigint = true,
            .ctx = &f,
        };
        end = backmux_client_run(&c);
        run_errno = errno;
        /* On live overflow ('R'), EOF while running (e.g. output-capture helper
         * SIGKILLed), or any unread tail past live_dec.log_pos, seamlessly catch
         * up from the store .log/.output using file-watch mode (record_dir + pidfd). */
        if (!f.detached && (f.live_dec.resumed || end == BACKMUX_CLIENT_OUTPUT_ENDED)) {
            int fb_notify = f.live_dec.resumed ? notify_fd : -1;
            end = follow_file_from(&f, store, r, fb_notify, keyboard, &keys,
                                   f.live_dec.have_pos, f.live_dec.log_pos, &run_errno);
        }
    } else {
        end = follow_file_from(&f, store, r, notify_fd, keyboard, &keys, false, 0, &run_errno);
    }
    backmux_term_input_restore(&saved);
    if (end == BACKMUX_CLIENT_SIGNALED) backmux_term_reraise_stop();
    if (end == BACKMUX_CLIENT_ERROR && run_errno == EPIPE) {
        if (backmux_eval_state(f.t.r, f.t.boot_id) == STATE_RUNNING)
            backmux_sig_note(inv, "backmux: %s keeps running; end it with: backmux end %s\n", label, label);
        signal(SIGPIPE, SIG_DFL);
        raise(SIGPIPE);
    }
    errno = run_errno;
    if (end == BACKMUX_CLIENT_ERROR) backmux_die_errno("backmux: failed while tailing log");
    if (f.detached)
        backmux_sig_note(inv, "backmux: %s keeps running; follow it again: backmux --tail %s\n", label, label);
    return 0;
}

int backmux_cmd_tail_action(const struct backmux_invocation *inv,
                           const struct backmux_store *user_store,
                           const struct backmux_store *system_store,
                           const char *id_token) {
    struct backmux_resolved_target target;
    bool hit = false, ok = false;
    int rc = backmux_resolve_single(inv, user_store, system_store, "tail", "tail", id_token, &target, &hit);
    if (!hit) return rc;
    struct backmux_run_record r;
    char path[BACKMUX_PATH_MAX];
    rc = backmux_load_target_record(&target, true, &r, path, sizeof(path), &ok);
    if (!ok) return rc;
    char boot[128];
    const char *boot_id = backmux_boot_id_or_null(boot);
    bool running = backmux_eval_state(&r, boot_id) == STATE_RUNNING;
    rc = backmux_follow_indexed_log(&target.store, &r, running, running);
    if (rc < 0) rc = backmux_tail_log_until_exit(&target.store, &r, running, running);
    backmux_free_run_record(&r);
    return rc;
}

int backmux_cmd_tail_if_call(const struct backmux_invocation *inv,
                          const struct backmux_store *user_store,
                          const struct backmux_store *system_store,
                          const char *word) {
    if (!word || strchr(word, '/') || !backmux_token_resolves(inv, user_store, system_store, "tail", word)) return -1;
    return backmux_cmd_tail_action(inv, user_store, system_store, word);
}
