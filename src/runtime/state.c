#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/runtime.h"
#include "backmux/runtime_internal.h"
#include "backmux/core.h"
#include "backmux/platform.h"
#include "backmux/store.h"
#include "backmux/console.h"
#include "backmux/access.h"

static bool target_group_gone(const struct backmux_run_record *r);

void backmux_report_session_escapees(const struct backmux_run_record *r) {
    int escaped = backmux_count_session_escapees(r->sid, r->pgid);
    if (escaped > 0) {
        fprintf(stderr,
                "backmux: warning: %d process(es) outside process group %ld remain in session %ld\n",
                escaped, (long)r->pgid, (long)r->sid);
    }
}

static enum run_state eval_local_state(const struct backmux_run_record *r, const char *current_boot) {
    if ((r->has_state && strcmp(r->state, "failed") == 0) || (r->has_launch_error && r->launch_error[0] != '\0')) {
        return STATE_FAILED;
    }
    /* A shell can exit while jobs in other process groups keep its session alive.
     * A new leader with the same PID cannot belong to the recorded session. */
    if (r->has_exit_code || r->has_term_signal) {
        if (r->sid <= 1 || r->pid != r->sid || r->recipe.has_host ||
            !r->has_boot || !current_boot || strcmp(r->boot_id, current_boot) != 0)
            return STATE_EXITED;
        char state;
        uint64_t ticks;
        if (backmux_read_proc_stat_tokens(r->pid, &state, &ticks) == 0 &&
            (!r->proc_starttime_ticks || ticks != r->proc_starttime_ticks))
            return STATE_EXITED;
        enum group_liveness jobs = backmux_session_liveness(r->sid);
        if (jobs == GROUP_SCAN_ERROR) return STATE_UNKNOWN;
        return jobs == GROUP_LIVE ? STATE_RUNNING : STATE_EXITED;
    }
    if (r->pgid <= 1 || r->sid <= 0) {
        return STATE_UNKNOWN;
    }
    if (r->has_boot && current_boot && strcmp(r->boot_id, current_boot) != 0) {
        return STATE_STALE;
    }

    char state = 0;
    uint64_t now_starttime = 0;
    bool has_stat = backmux_read_proc_stat_tokens(r->pid, &state, &now_starttime) == 0;
    bool present = has_stat || backmux_leader_present(r->pid);
    enum group_liveness gl = r->pid == r->sid ? backmux_session_liveness(r->sid)
                                               : backmux_group_session_liveness(r->pgid, r->sid);

    if (has_stat && state == 'Z') {
        if (gl == GROUP_LIVE) {
            return STATE_RUNNING;
        }
        if (gl == GROUP_EMPTY || gl == GROUP_ZOMBIE_ONLY) {
            return STATE_EXITED;
        }
        return STATE_UNKNOWN;
    }

    if (present) {
        if (r->proc_starttime_ticks && has_stat) {
            if (now_starttime != r->proc_starttime_ticks) {
                return STATE_STALE;
            }
        } else if (r->exe_dev && r->exe_ino) {
            uint64_t d, i;
            if (backmux_read_proc_exe(r->pid, &d, &i) == 0 && (d != r->exe_dev || i != r->exe_ino)) {
                return STATE_STALE;
            }
        }
        return STATE_RUNNING;
    }

    if (gl == GROUP_LIVE) {
        return STATE_RUNNING;
    }
    if (gl == GROUP_EMPTY || gl == GROUP_ZOMBIE_ONLY) {
        return STATE_EXITED;
    }

    int g = backmux_group_exists(r->pgid);
    if (g == 0) {
        return STATE_EXITED;
    }
    return STATE_UNKNOWN;
}

/* Under the socket-denied fallback, a process's broker or waiter holds a shared
 * lock on the process's log for as long as it lives. A process in another PID
 * namespace (some sandboxes give each shell its own) cannot see the process's
 * pid, but it shares the filesystem, and the lock is in the kernel: held
 * means the process is alive somewhere. A failed observation is not a released
 * lock: the log may be missing or unreadable while the supervisor runs. */
enum log_lock_state { LOG_LOCK_UNKNOWN, LOG_LOCK_HELD, LOG_LOCK_RELEASED };

static enum log_lock_state probe_log_lock(const struct backmux_run_record *r) {
    if (!r->has_log || !r->log_path[0]) return LOG_LOCK_UNKNOWN;
    int fd = open(r->log_path, O_RDONLY | O_CLOEXEC | O_NOFOLLOW);
    if (fd < 0) return LOG_LOCK_UNKNOWN;
    enum log_lock_state state = LOG_LOCK_UNKNOWN;
    if (flock(fd, LOCK_EX | LOCK_NB) == 0) {
        state = LOG_LOCK_RELEASED;
        (void)flock(fd, LOCK_UN);
    } else if (errno == EWOULDBLOCK) {
        state = LOG_LOCK_HELD;
    }
    close(fd);
    return state;
}

/* What this process can tell about a process. Launched in another PID namespace,
 * the process's pid means nothing here - it may even name an unrelated process -
 * so it is never consulted: an exit stamp says the process ended, and otherwise
 * its supervisor's lock on the log says whether it still runs (*elsewhere).
 * In the launching namespace (and where there are none, macOS) local
 * evidence decides, as always: a process that just exited is ended even before
 * its waiter stamps it. */
static enum run_state eval_state(const struct backmux_run_record *r, const char *current_boot, bool *elsewhere) {
    if (elsewhere) *elsewhere = false;
    if (r->has_state && !strcmp(r->state, "created")) return STATE_CREATED;
    /* How the run ended is not known (a remote process its relay lost). */
    if (r->has_state && !strcmp(r->state, "lost")) return STATE_STALE;
    uint64_t here = backmux_current_pid_ns();
    bool foreign = r->pid_ns != 0 && here != 0 && r->pid_ns != here;
    if (!foreign) {
        enum run_state st = eval_local_state(r, current_boot);
        /* A remote process whose broker here ended unstamped (a power cut):
         * only its machine knows how it ended. */
        return st == STATE_EXITED && r->recipe.has_host && !r->has_exit_code ? STATE_STALE : st;
    }
    if ((r->has_state && strcmp(r->state, "failed") == 0) || (r->has_launch_error && r->launch_error[0] != '\0'))
        return STATE_FAILED;
    if (r->has_exit_code || r->has_term_signal) return STATE_EXITED;
    if (r->has_boot && current_boot && strcmp(r->boot_id, current_boot) != 0) return STATE_STALE;
    enum log_lock_state lock = probe_log_lock(r);
    if (lock == LOG_LOCK_HELD) {
        if (elsewhere) *elsewhere = true;
        return STATE_RUNNING;
    }
    /* Only a successfully observed release of a lifetime lock proves exit.
     * An unavailable probe, or a plain -d process closing its own output, tells
     * this namespace nothing about whether the program is still running. */
    return lock == LOG_LOCK_RELEASED && r->liveness_lock ? STATE_EXITED : STATE_UNKNOWN;
}

enum run_state backmux_eval_state(const struct backmux_run_record *r, const char *current_boot) {
    return eval_state(r, current_boot, NULL);
}

bool backmux_call_records_exit(const struct backmux_run_record *r) {
    return r->has_console || r->recipe.mode_wait;
}

bool backmux_call_elsewhere(const struct backmux_run_record *r, const char *current_boot) {
    bool elsewhere = false;
    (void)eval_state(r, current_boot, &elsewhere);
    return elsewhere;
}

void backmux_rollback_spawned_group(pid_t pid, pid_t pgid) {
    if (pgid > 1) {
        kill(-pgid, SIGKILL);
    }
    if (pid > 0) {
        int st = 0;
        while (waitpid(pid, &st, 0) < 0 && errno == EINTR) {
            continue;
        }
    }
}

static bool target_group_gone(const struct backmux_run_record *r) {
    enum group_liveness gl = backmux_group_session_liveness(r->pgid, r->sid);
    if (gl == GROUP_EMPTY || gl == GROUP_ZOMBIE_ONLY) {
        return true;
    }
    if (gl == GROUP_LIVE) {
        return false;
    }
    return backmux_group_exists(r->pgid) == 0;
}

static int first_member_cb(pid_t pid, void *ctx) {
    pid_t *member = ctx;
    if (*member <= 0) *member = pid;
    return 0;
}

/* The group is gone once every member has exited, and each exit is an event
 * (pidfd on Linux, kqueue on macOS): watch one running member, then check the
 * group, and check again when that member exits. */
bool backmux_wait_target_group_gone(const struct backmux_run_record *r, int timeout_ms) {
    int64_t until = backmux_monotonic_ms() + (timeout_ms > 0 ? timeout_ms : 0);
    for (;;) {
        pid_t member = 0;
        (void)backmux_for_each_group_process(r->pgid, r->sid, first_member_cb, &member, NULL);
        struct backmux_event_watch watch;
        backmux_event_watch_init(&watch);
        bool watching = member > 0 && backmux_event_watch_add_pid(&watch, member) && getpgid(member) == r->pgid;
        bool gone = target_group_gone(r);
        int64_t left = timeout_ms < 0 ? -1 : until - backmux_monotonic_ms();
        if (!gone && left != 0 && (timeout_ms < 0 || left > 0)) {
            /* No watch on a member (the system gives none for it, or it left
             * the group): look again in 25 ms. */
            int wait_ms = watching ? (int)left : left >= 0 && left < POLL_SLEEP_MS ? (int)left : POLL_SLEEP_MS;
            (void)backmux_event_watch_wait(&watch, wait_ms);
        }
        backmux_event_watch_close(&watch);
        if (gone) return true;
        if (timeout_ms >= 0 && left <= 0) return false;
    }
}

static int first_other_pid_cb(pid_t pid, void *ctx) {
    pid_t *member = ctx;
    if (pid != getpid() && *member <= 0) {
        *member = pid;
        return 1;
    }
    return 0;
}

/* Wait until no live process (other than self) remains in session sid, or
 * timeout_ms expires. Each exit is awaited on a kernel event (pidfd/kqueue). */
void backmux_wait_session_gone(pid_t sid, int timeout_ms) {
    if (sid <= 0) return;
    int64_t until = backmux_monotonic_ms() + (timeout_ms > 0 ? timeout_ms : 0);
    for (;;) {
        pid_t member = 0;
        (void)backmux_for_each_session_process(sid, first_other_pid_cb, &member, NULL);
        if (member <= 0) return;
        int64_t left = until - backmux_monotonic_ms();
        if (left <= 0) return;
        struct backmux_event_watch watch;
        backmux_event_watch_init(&watch);
        bool watching = backmux_event_watch_add_pid(&watch, member) && getsid(member) == sid;
        pid_t still = 0;
        (void)backmux_for_each_session_process(sid, first_other_pid_cb, &still, NULL);
        if (still > 0) {
            /* Fall back to POLL_SLEEP_MS only when the OS provides no event watch. */
            int wait_ms = watching ? (int)left : left < POLL_SLEEP_MS ? (int)left : POLL_SLEEP_MS;
            (void)backmux_event_watch_wait(&watch, wait_ms);
        }
        backmux_event_watch_close(&watch);
        if (still <= 0) return;
    }
}

bool backmux_target_session_live(const struct backmux_run_record *r) {
    if (!target_group_gone(r)) return true;
    return r->sid > 0 && backmux_session_liveness(r->sid) == GROUP_LIVE;
}

static pid_t first_target_session_member(const struct backmux_run_record *r) {
    pid_t member = 0;
    if (r->sid > 0) (void)backmux_for_each_session_process(r->sid, first_other_pid_cb, &member, NULL);
    if (member <= 0 && r->pgid > 1 && r->sid > 0)
        (void)backmux_for_each_group_process(r->pgid, r->sid, first_member_cb, &member, NULL);
    return member;
}

int backmux_deliver_session_signal(const struct backmux_run_record *r, int sig, bool *already_done) {
    int eperm = 0;
    bool pg_ok = r->pgid > 1 && kill(-r->pgid, sig) == 0;
    int pg_err = pg_ok ? 0 : (r->pgid > 1 ? errno : ESRCH);
    int sess = (r->sid > 0) ? backmux_signal_session(r->sid, sig == SIGKILL ? 0 : r->pgid, sig, &eperm) : 0;
    if (!pg_ok && sess == 0) {
        if (pg_err == ESRCH && eperm == 0) {
            if (already_done) *already_done = true;
            return 0;
        }
        return (pg_err == EPERM || eperm > 0) ? 3 : 4;
    }
    return 0;
}

/* Wait until every live process in the managed process group and session has
 * exited, or timeout_ms expires. Each exit is awaited on a kernel event. */
bool backmux_wait_target_session_gone(const struct backmux_run_record *r, int timeout_ms) {
    int64_t until = backmux_monotonic_ms() + (timeout_ms > 0 ? timeout_ms : 0);
    for (;;) {
        pid_t member = first_target_session_member(r);
        struct backmux_event_watch watch;
        backmux_event_watch_init(&watch);
        bool watching = member > 0 && backmux_event_watch_add_pid(&watch, member) &&
                        ((r->sid > 0 && getsid(member) == r->sid) || getpgid(member) == r->pgid);
        bool gone = !backmux_target_session_live(r);
        int64_t left = timeout_ms < 0 ? -1 : until - backmux_monotonic_ms();
        if (!gone && left != 0 && (timeout_ms < 0 || left > 0)) {
            /* Fall back to POLL_SLEEP_MS only when the OS provides no event watch. */
            int wait_ms = watching ? (int)left : left >= 0 && left < POLL_SLEEP_MS ? (int)left : POLL_SLEEP_MS;
            (void)backmux_event_watch_wait(&watch, wait_ms);
        }
        backmux_event_watch_close(&watch);
        if (gone) return true;
        if (timeout_ms >= 0 && left <= 0) return false;
    }
}

/* Repeatedly SIGKILL every live process in the managed process group and
 * session (catching any child forked during a pass) until all exit or
 * timeout_ms expires. */
bool backmux_kill_target_session(const struct backmux_run_record *r, int timeout_ms) {
    int64_t until = backmux_monotonic_ms() + (timeout_ms > 0 ? timeout_ms : 0);
    for (;;) {
        int eperm = 0;
        bool pg_ok = r->pgid > 1 && kill(-r->pgid, SIGKILL) == 0;
        int pg_err = pg_ok ? 0 : (r->pgid > 1 ? errno : ESRCH);
        int sess = (r->sid > 0) ? backmux_signal_session(r->sid, 0, SIGKILL, &eperm) : 0;
        pid_t member = first_target_session_member(r);
        struct backmux_event_watch watch;
        backmux_event_watch_init(&watch);
        bool watching = member > 0 && backmux_event_watch_add_pid(&watch, member) &&
                        ((r->sid > 0 && getsid(member) == r->sid) || getpgid(member) == r->pgid);
        bool gone = !backmux_target_session_live(r);
        if (gone) {
            backmux_event_watch_close(&watch);
            return true;
        }
        if (!pg_ok && sess == 0 && (pg_err == EPERM || eperm > 0)) {
            backmux_event_watch_close(&watch);
            return false;
        }
        int64_t left = until - backmux_monotonic_ms();
        if (left <= 0) {
            backmux_event_watch_close(&watch);
            return false;
        }
        /* Fall back to POLL_SLEEP_MS only when the OS provides no event watch. */
        int wait_ms = watching ? (int)left : left < POLL_SLEEP_MS ? (int)left : POLL_SLEEP_MS;
        (void)backmux_event_watch_wait(&watch, wait_ms);
        backmux_event_watch_close(&watch);
    }
}

/* Complete delivery after backmux_deliver_session_signal: for SIGKILL, kill
 * and await the full managed session; for graceful signals, await the full
 * session before escalating. Returns true if the operation is complete. */
bool backmux_after_signal(const struct backmux_run_record *r, int sig, int graceful, int timeout_ms) {
    if (sig == SIGKILL) {
        if (graceful == BACKMUX_SIGNAL_ONLY) return true;
        bool gone = backmux_kill_target_session(r, graceful == BACKMUX_SIGNAL_NOW ? 500 : timeout_ms);
        if (!gone) backmux_report_session_escapees(r);
        return graceful == BACKMUX_SIGNAL_NOW ? true : gone;
    }
    if (graceful == BACKMUX_SIGNAL_ONLY || graceful == BACKMUX_SIGNAL_NOW) return true;
    return backmux_wait_target_session_gone(r, timeout_ms);
}

const char *backmux_state_str(enum run_state s) {
    switch (s) {
    case STATE_CREATED:
        return "created";
    case STATE_RUNNING:
        return "running";
    case STATE_EXITED:
        return "exited";
    case STATE_STALE:
        return "lost"; /* gone with no exit recorded (a restart took it), ended by nobody; "stale" describes the record, not the process, and is not shown */
    case STATE_FAILED:
        return "failed";
    default:
        return "unknown";
    }
}
