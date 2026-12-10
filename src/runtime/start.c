#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/runtime.h"
#include "backmux/runtime_internal.h"
#include "backmux/core.h"
#include "backmux/platform.h"
#include "backmux/store.h"
#include "backmux/term.h"
#include "backmux/console.h"
#include "backmux/access.h"
#include "backmux/output.h"
#include "backmux/sandbox.h"

/* runtime/start: launch orchestration — hashed-id reservation (via the store
 * reserve API), name generation, recipe capture, transactional record+index
 * write, redial reuse, restart supervision, docker-run exit parity. */

static volatile sig_atomic_t g_restart_stop = 0;
static int g_restart_stop_pipe[2] = {-1, -1};
/* Decided once by the launcher, before it forks, and inherited: whether this
 * -d process's supervisor (waiter or restart supervisor) holds the lifetime log
 * lock - only under the fallback. The record says the same (liveness_lock). */
static bool g_liveness_lock = false;

/* Plain -d under the fallback: no supervisor, so the program's own output
 * descriptors carry the lock (lock held = it runs; gone proves nothing). */
static bool g_output_lock = false;

static void free_launch_and_observed_argv(char **launch_argv, char **observed_argv, int argc) {
    backmux_free_argv_alloc(launch_argv, argc);
    backmux_free_argv_alloc(observed_argv, argc);
}

static int enter_privileged_exec_cwd(void) {
    struct stat st;
    if (lstat("/", &st) != 0) return -1;
    if (!S_ISDIR(st.st_mode) || st.st_uid != 0 || (st.st_mode & 0022) != 0) {
        errno = EPERM;
        return -1;
    }
    return chdir("/");
}

static void kill_supervisor_if_distinct(pid_t supervisor_pid, pid_t target_pid) {
    if (supervisor_pid > 1 && supervisor_pid != target_pid) {
        kill(supervisor_pid, SIGKILL);
        int st = 0;
        while (waitpid(supervisor_pid, &st, 0) < 0 && errno == EINTR) continue;
    }
}

static const char *child_home;

/* ---- the child-side handshake and session preamble ---- */

/* THE errno-write handshake tail: any pre-exec failure rides the handshake
 * pipe as an errno, then _exit(127) — never a return into the caller. */
static _Noreturn void child_fail_errno(int handshake_fd) {
    int e = errno;
    (void)backmux_write_all(handshake_fd, &e, sizeof(e));
    _exit(127);
}

/* The program's stdout and stderr go straight into the log (the spec's direct
 * redirection; no copying process in between). */
static void redirect_output_to_log(const char *log_path, int handshake_fd, bool lock) {
    int fd = backmux_open_append_no_symlink(log_path);
    if (fd < 0) child_fail_errno(handshake_fd);
    if (lock) (void)flock(fd, LOCK_SH | LOCK_NB);
    if (dup2(fd, STDOUT_FILENO) < 0 || dup2(fd, STDERR_FILENO) < 0) child_fail_errno(handshake_fd);
    if (fd > STDERR_FILENO) close(fd);
}

/* THE spawn preamble, shared by the direct target and the restart
 * supervisor: new session, optionally pinned privileged cwd, child env,
 * optionally /dev/null stdin. */
static void child_session_setup(int handshake_fd,
                                bool pin_privileged_cwd,
                                int envc, char **env, bool clean_base,
                                bool null_stdin) {
    if (setsid() < 0) child_fail_errno(handshake_fd);
    /* A program starts with default Ctrl-C and Ctrl-\ handling, as a
     * container does: a shell starts background jobs with SIGINT and SIGQUIT
     * ignored, and an ignored-at-start signal cannot even be trapped - Ctrl-C
     * passed on to the program would do nothing. */
    signal(SIGINT, SIG_DFL);
    signal(SIGQUIT, SIG_DFL);
    if (pin_privileged_cwd && enter_privileged_exec_cwd() != 0) child_fail_errno(handshake_fd);
    if (backmux_apply_child_env(envc, env, clean_base, child_home) != 0) child_fail_errno(handshake_fd);
    if (null_stdin) {
        int nullfd = open("/dev/null", O_RDONLY);
        if (nullfd < 0 || dup2(nullfd, STDIN_FILENO) < 0) child_fail_errno(handshake_fd);
        if (nullfd > STDERR_FILENO) close(nullfd);
    }
}

/* ---- restart policy ---- */

static void handle_restart_signal(int signo) {
    (void)signo;
    g_restart_stop = 1;
    if (g_restart_stop_pipe[1] >= 0) { char b = 1; ssize_t r = write(g_restart_stop_pipe[1], &b, 1); (void)r; }
}

static void sleep_restart_delay(int seconds) {
    if (seconds <= 0) return;
    struct timespec sl = {.tv_sec = seconds, .tv_nsec = 0};
    while (!g_restart_stop && nanosleep(&sl, &sl) != 0 && errno == EINTR) {
        continue;
    }
}

static void run_restart_supervisor(const struct backmux_store *store, const char *id, int handshake_fd,
                                   bool interactive_stdin, int envc, char **env, bool clean_child_env,
                                   const char *resolved_exec_path, char **launch_argv,
                                   const char *restart_policy, int restart_delay_seconds,
                                   bool pin_privileged_cwd, bool split_output,
                                   const struct backmux_sandbox_cfg *sandbox_cfg,
                                   struct bm_masker *secret_masker, int record_ready_fd, int done_fd, int live_fd) {
    child_session_setup(handshake_fd, pin_privileged_cwd, envc, env, clean_child_env, !interactive_stdin);
    char log_path[BACKMUX_PATH_MAX];
    if (backmux_checked_snprintf(log_path, sizeof(log_path), "%s/%s.log", store->log_dir, id) != 0) {
        errno = ENAMETOOLONG;
        child_fail_errno(handshake_fd);
    }
    redirect_output_to_log(log_path, handshake_fd, false);
    if (backmux_cloexec_pipe(g_restart_stop_pipe) == 0) {
        for (int i = 0; i < 2; i++) {
            int fl = fcntl(g_restart_stop_pipe[i], F_GETFL);
            if (fl >= 0) (void)fcntl(g_restart_stop_pipe[i], F_SETFL, fl | O_NONBLOCK);
        }
    }
    struct sigaction sa = {0};
    sa.sa_handler = handle_restart_signal;
    sigemptyset(&sa.sa_mask);
    sigaction(SIGTERM, &sa, NULL); sigaction(SIGINT, &sa, NULL); sigaction(SIGHUP, &sa, NULL);
    int failures = 0, status = 0, backoff = BACKMUX_RESTART_BACKOFF_FIRST_S;
    bool have_status = false, use_capture = split_output || secret_masker != NULL;
    signal(SIGPIPE, SIG_IGN);
    while (!g_restart_stop) {
        struct timespec run_start;
        clock_gettime(CLOCK_MONOTONIC, &run_start);
        /* The first worker completes the launch handshake. */
        bool first = handshake_fd >= 0;
        struct backmux_output_capture capture;
        if (use_capture && backmux_output_capture_open(&capture, log_path) != 0) {
            if (first) child_fail_errno(handshake_fd);
            fprintf(stderr, "backmux: could not capture restarted process output: %s\n", strerror(errno));
            break;
        }
        if (use_capture) {
            backmux_output_capture_set_masker(&capture, secret_masker);
            backmux_output_capture_set_live(&capture, live_fd >= 0 ? fcntl(live_fd, F_DUPFD_CLOEXEC, 0) : -1);
            backmux_output_capture_set_stop_fd(&capture, g_restart_stop_pipe[0]);
            backmux_output_capture_set_detach_on_exit(&capture, true);
        }
        int exec_pipe[2] = {-1, -1};
        if (first && backmux_cloexec_pipe(exec_pipe) != 0) child_fail_errno(handshake_fd);
        pid_t worker = fork();
        if (worker < 0) {
            if (first) child_fail_errno(handshake_fd);
            fprintf(stderr, "backmux: restart supervisor failed to fork: %s\n", strerror(errno));
            backmux_mark_finished_and_notify(store, id, 127 << 8, getpid(), record_ready_fd, done_fd);
            _exit(127);
        }
        if (worker == 0) {
            if (record_ready_fd >= 0) close(record_ready_fd);
            if (done_fd >= 0) close(done_fd);
            if (live_fd >= 0) close(live_fd);
            for (int i = 0; i < 2; i++) if (g_restart_stop_pipe[i] >= 0) close(g_restart_stop_pipe[i]);
            backmux_child_secrets_free_masker(secret_masker);
            signal(SIGPIPE, SIG_DFL);
            signal(SIGTERM, SIG_DFL);
            signal(SIGINT, SIG_DFL);
            signal(SIGHUP, SIG_DFL);
            if (use_capture && backmux_output_capture_child(&capture) != 0) {
                if (first) child_fail_errno(exec_pipe[1]);
                _exit(125);
            }
            backmux_sandbox_exec_or_fail(sandbox_cfg, first ? exec_pipe[1] : -1, resolved_exec_path, launch_argv);
        }
        if (first) {
            close(exec_pipe[1]);
            int worker_errno = 0;
            char worker_err[512] = {0};
            int hs = backmux_read_exec_handshake_msg(exec_pipe[0], &worker_errno, worker_err, sizeof(worker_err));
            close(exec_pipe[0]);
            if (hs != 0) {
                /* hs < 0: the worker's fate is unknown - do not leave it */
                if (hs < 0) kill(worker, SIGKILL);
                while (waitpid(worker, NULL, 0) < 0 && errno == EINTR) continue;
                backmux_write_exec_handshake_msg(handshake_fd, hs > 0 && worker_errno ? worker_errno : EIO, worker_err);
                _exit(127);
            }
            close(handshake_fd);
            handshake_fd = -1;
            /* Advertise liveness across PID namespaces when using FIFOs. */
            if (g_liveness_lock) backmux_supervisor_lock_log(log_path);
        }
        if (use_capture) {
            if (backmux_output_capture_wait(&capture, worker, &status, &g_restart_stop) != 0) status = 127 << 8;
            backmux_output_capture_close(&capture);
        } else while (waitpid(worker, &status, 0) < 0) {
            if (errno == EINTR) {
                if (g_restart_stop) kill(worker, SIGTERM);
                continue;
            }
            status = 127 << 8;
            break;
        }
        have_status = true;
        if (g_restart_stop) break;
        if (backmux_restart_status_failed(status)) failures++;
        else failures = 0;
        if (!backmux_restart_should_run_again(restart_policy, status, failures)) break;
        if (WIFSIGNALED(status))
            fprintf(stderr, "backmux: restarting %s after signal %d\n", resolved_exec_path, WTERMSIG(status));
        else
            fprintf(stderr, "backmux: restarting %s after exit status %d\n", resolved_exec_path,
                    WIFEXITED(status) ? WEXITSTATUS(status) : status);
        if (restart_delay_seconds != BACKMUX_RESTART_BACKOFF) {
            sleep_restart_delay(restart_delay_seconds);
        } else {
            struct timespec run_end;
            clock_gettime(CLOCK_MONOTONIC, &run_end);
            if (run_end.tv_sec - run_start.tv_sec >= BACKMUX_RESTART_BACKOFF_RESET_S) backoff = BACKMUX_RESTART_BACKOFF_FIRST_S;
            sleep_restart_delay(backoff);
            backoff = backoff * 2 > BACKMUX_RESTART_BACKOFF_MAX_S ? BACKMUX_RESTART_BACKOFF_MAX_S : backoff * 2;
        }
    }
    if (have_status) backmux_mark_finished_and_notify(store, id, status, getpid(), record_ready_fd, done_fd);
    else {
        if (record_ready_fd >= 0) close(record_ready_fd);
        if (done_fd >= 0) close(done_fd);
    }
    if (live_fd >= 0) close(live_fd);
    for (int i = 0; i < 2; i++) if (g_restart_stop_pipe[i] >= 0) close(g_restart_stop_pipe[i]);
    backmux_child_secrets_free_masker(secret_masker);
    _exit(0);
}

/* fork() for a helper that must outlive the caller's process group: the
 * child moves to its own session before the parent returns, so an agent
 * harness that kills the caller's group the moment the command finishes
 * cannot take it along (a plain fork leaves a gap before the child's setsid). */
static pid_t fork_detached(void) {
    int sync[2];
    if (pipe(sync) != 0) sync[0] = sync[1] = -1;
    pid_t pid = fork();
    if (pid != 0) {
        if (sync[1] >= 0) close(sync[1]);
        if (pid > 0 && sync[0] >= 0) {
            char c;
            while (read(sync[0], &c, 1) < 0 && errno == EINTR) continue;
        }
        if (sync[0] >= 0) close(sync[0]);
        return pid;
    }
    (void)setsid();
    if (sync[0] >= 0) close(sync[0]);
    if (sync[1] >= 0) close(sync[1]); /* EOF: detached */
    return 0;
}

static void spawn_auto_remove_watcher(const struct backmux_store *store, const struct backmux_run_record *record) {
    if (!store || !record || !backmux_valid_id(record->id)) {
        return;
    }
    pid_t watcher = fork_detached();
    if (watcher != 0) {
        return;
    }
    backmux_close_stdio_to_devnull();
    struct backmux_store watch_store = *store;
    struct backmux_run_record watch_record = *record;
    for (;;) {
        char boot[128];
        const char *boot_id = backmux_boot_id_or_null(boot);
        enum run_state st = backmux_eval_state(&watch_record, boot_id);
        if (st == STATE_EXITED || st == STATE_FAILED || st == STATE_STALE) {
            /* The process can be gone a moment before its reaper stamps the
             * exit code; settle waits for the stamp so the exit note left
             * for `backmux wait` carries it. */
            backmux_auto_remove_settle(&watch_store, watch_record.id, 2000);
            _exit(0);
        }
        struct timespec sl = {.tv_sec = 0, .tv_nsec = 200 * 1000000L};
        while (nanosleep(&sl, &sl) != 0 && errno == EINTR) {
            continue;
        }
    }
}

struct waiter_exit_ctx {
    const struct backmux_store *store;
    const char *id;
    pid_t target;
    int rr_fd, done_fd;
};

static void waiter_on_child_exit(void *vctx, int status) {
    struct waiter_exit_ctx *c = vctx;
    backmux_mark_finished_and_notify(c->store, c->id, status, c->target, c->rr_fd, c->done_fd);
    c->rr_fd = c->done_fd = -1;
}

/* ---- sudo-home store routing ----
 * A root or sudo start of something under the invoking user's home goes into
 * that user's store: the user started it, and people keep track of what they
 * start in their own store. */

bool backmux_start_target_is_within_invoking_home(const struct backmux_invocation *inv,
                                                 bool owned,
                                                 const char *command,
                                                 int argc,
                                                 char **argv) {
    /* Only launch targets are inspected; management commands do not select
     * a store from their program arguments. */
    if (argc <= 0 || !argv || !argv[0] || !*argv[0] ||
        (owned && !(command && strcmp(command, "start") == 0))) {
        return false;
    }
    const char *target = argv[0];

    const char *home = NULL;
    if (inv && inv->euid_root && inv->have_sudo_user && inv->invoking_home[0]) {
        home = inv->invoking_home;
    } else {
        home = getenv("HOME");
    }
    if (!home || !*home) {
        return false;
    }

    char resolved[BACKMUX_PATH_MAX];
    if (backmux_resolve_binary_path(target, resolved, sizeof(resolved)) != 0) {
        return false;
    }
    if (backmux_path_is_within_dir(resolved, home)) {
        return true;
    }

    char cwd[BACKMUX_PATH_MAX] = {0};
    if (!getcwd(cwd, sizeof(cwd))) {
        cwd[0] = '\0';
    }
    for (int i = 1; i < argc; i++) {
        const char *arg = argv ? argv[i] : NULL;
        if (!arg || !*arg) {
            continue;
        }
        if (arg[0] == '-') {
            const char *eq = strchr(arg, '=');
            if (!eq || !eq[1]) {
                continue;
            }
            arg = eq + 1;
        }
        char path[BACKMUX_PATH_MAX];
        if (backmux_resolve_existing_path_from_cwd(arg, cwd[0] ? cwd : NULL, path, sizeof(path)) == 0 &&
            backmux_path_is_within_dir(path, home)) {
            return true;
        }
    }
    return false;
}

/* ---- the one launch unwind ---- */

/* Every launch failure rolls back through here: close what is open, kill and
 * reap the spawned group, then remove creation material (record, reserve,
 * owned log, console socket) and free the argv copies. Preserves errno. */
struct launch_undo {
    const struct backmux_store *store;
    const char *id;           /* reserve to abort once reserved */
    bool reserved;
    int claim_fd;             /* a redial's claim on the process (-1: none) */
    const char *log_path;
    bool unlink_log;          /* owns_new_log, once launch material exists */
    const char *console_sock; /* unlinked when nonempty */
    const char *record_path;  /* unlinked when nonempty */
    int *fds;                 /* fd slots to close; -1 = already closed */
    int nfds;
    pid_t reap_pid;           /* rollback: pid to waitpid */
    pid_t group;              /* rollback: SIGKILL -group when > 0 */
    pid_t supervisor;
    char **launch_argv;
    char **observed_argv;
    int argc;
    struct backmux_sandbox_cfg *sandbox_cfg;
};

static void launch_undo(struct launch_undo *u) {
    int saved = errno;
    for (int i = 0; i < u->nfds; i++) {
        if (u->fds[i] >= 0) {
            close(u->fds[i]);
            u->fds[i] = -1;
        }
    }
    if (u->group > 0) {
        backmux_rollback_spawned_group(u->reap_pid, u->group);
        kill_supervisor_if_distinct(u->supervisor, u->group);
    }
    if (u->record_path && u->record_path[0]) unlink(u->record_path);
    if (u->reserved) backmux_abort_run_reservation(u->store, u->id);
    /* after the rollback above, so a waiting redial finds this launch gone */
    backmux_release_existing_run(u->store, u->id, u->claim_fd);
    u->claim_fd = -1;
    if (u->unlink_log && u->log_path[0]) backmux_unlink_log_artifacts(u->log_path);
    if (u->console_sock[0]) unlink(u->console_sock);
    free_launch_and_observed_argv(u->launch_argv, u->observed_argv, u->argc);
    if (u->sandbox_cfg && u->sandbox_cfg->life_fd >= 0) close(u->sandbox_cfg->life_fd);
    free(u->sandbox_cfg);
    u->launch_argv = u->observed_argv = NULL;
    u->sandbox_cfg = NULL;
    errno = saved;
}

static _Noreturn void launch_die(struct launch_undo *u, const char *msg) {
    launch_undo(u);
    backmux_die_errno(msg);
}

static void copy_field(struct launch_undo *u, char *dst, size_t n, const char *src, const char *msg) {
    if (backmux_checked_snprintf(dst, n, "%s", src) != 0) launch_die(u, msg);
}

/* ---- launch orchestration ---- */

int backmux_perform_start_options(const struct backmux_invocation *inv,
                                 const struct backmux_store *store,
                                 const struct backmux_start_options *opts) {
    if (!opts) {
        backmux_usage();
        return BACKMUX_EXIT_USAGE;
    }
    if (opts->host) return backmux_start_remote(inv, store, opts);
    bool tail = opts->tail;
    bool console_mode = opts->console_mode;
    bool interactive_stdin = opts->interactive_stdin;
    int argc = opts->argc;
    char **argv = opts->argv;
    int envc = opts->envc;
    char **env = opts->env;
    const char *restart_policy = opts->restart_policy;
    const char *existing_id = opts->existing_id;
    if (argc <= 0 || !argv || !argv[0] ||
        envc < 0 || (envc > 0 && !env) ||
        opts->restart_delay_seconds < BACKMUX_RESTART_BACKOFF) {
        backmux_usage();
        return BACKMUX_EXIT_USAGE;
    }
    bool restart_enabled = backmux_restart_policy_enabled(restart_policy);
    /* -i without -t: the program runs on pipes under a broker that relays its
     * input, so the program never holds the person's terminal, Ctrl-Space ]
     * can detach, and backmux attach can reconnect. (--restart's supervisor
     * still hands its workers stdin directly.) */
    bool pipe_mode = interactive_stdin && !console_mode && !restart_enabled;
    bool brokered = console_mode || pipe_mode;
    if (restart_enabled && console_mode) {
        fprintf(stderr, "backmux: error: --restart cannot be combined with --tty/-t\n");
        return BACKMUX_EXIT_USAGE;
    }
    /* backmux shell requires an attached interactive terminal. */
    if (opts->shell && (!console_mode || !tail)) {
        fprintf(stderr, "backmux: error: a backmux shell runs attached, on its PTY; -d does not apply\n");
        return BACKMUX_EXIT_USAGE;
    }
    if (opts->shell && !(isatty(STDIN_FILENO) && isatty(STDOUT_FILENO))) {
        fprintf(stderr, "backmux: error: backmux shell requires interactive terminal input and output "
                        "(use backmux detach <program> for a detached terminal process)\n");
        return BACKMUX_EXIT_USAGE;
    }
    /* --size is for a PTY process; one is never allocated just because a size
     * was given. */
    if (opts->size_cols && !console_mode) {
        fprintf(stderr, "backmux: error: --size sets a PTY process's terminal size; add -t "
                        "(for example: backmux -dt --size 120 40 -- <cmd>)\n");
        return BACKMUX_EXIT_USAGE;
    }
    /* The terminal the program starts on, settled before anything exists (an
     * unusable size starts nothing): --size, or the size a redialed recipe
     * was placed with; else, for a detached launch, the saved detach-size;
     * else the invoking terminal, when it reports a usable size; else 80x24.
     * The broker runs with /dev/null stdio and cannot ask a terminal, so the
     * launcher samples it here, while the real one is still on its stdio. */
    struct backmux_console_options console_options = {.chat = opts->chat, .pipe = pipe_mode, .program = !opts->shell,
                                                   .split_output = opts->split_output && pipe_mode,
                                                   .initial_input = opts->initial_input, .relay = opts->relay};
    if (opts->chat) {
        /* Broker-composited chat requires a two-key detach sequence. */
        unsigned char keys[8];
        if (backmux_console_get_detach_keys(keys, sizeof(keys)) != 2) {
            fprintf(stderr, "backmux: error: broker-composited chat requires two detach keys: the prefix, then the key that "
                            "detaches (the default is ctrl-space,])\n");
            return BACKMUX_EXIT_USAGE;
        }
        console_options.lead_key = keys[0];
        console_options.detach_key = keys[1];
        console_options.chat_key = opts->chat_key ? opts->chat_key : BACKMUX_CHAT_KEY_DEFAULT;
        if (console_options.chat_key == keys[0] || console_options.chat_key == keys[1]) {
            fprintf(stderr, "backmux: error: the recorded chat key must differ from the prefix and the "
                            "detach key\n");
            return BACKMUX_EXIT_USAGE;
        }
    }
    if (console_mode) {
        int cols = opts->size_cols, rows = opts->size_rows;
        if (cols && !backmux_term_size_valid(cols, rows)) {
            fprintf(stderr, "backmux: error: --size: invalid size '%d %d': columns and rows are whole numbers from 1 to %d\n",
                    cols, rows, BACKMUX_TERM_MAX_DIM);
            return BACKMUX_EXIT_USAGE;
        }
        if (!cols && !tail) {
            int saved = backmux_saved_detach_size(inv, &cols, &rows);
            if (saved < 0) return BACKMUX_EXIT_USAGE;
            if (saved != 0) cols = rows = 0;
        }
        if (!cols) {
            struct winsize ws;
            memset(&ws, 0, sizeof(ws));
            if ((ioctl(STDIN_FILENO, TIOCGWINSZ, &ws) == 0 || ioctl(STDOUT_FILENO, TIOCGWINSZ, &ws) == 0) &&
                backmux_term_size_valid(ws.ws_col, ws.ws_row)) {
                cols = ws.ws_col;
                rows = ws.ws_row;
            } else {
                cols = BACKMUX_TERM_DEFAULT_COLS;
                rows = BACKMUX_TERM_DEFAULT_ROWS;
            }
        }
        console_options.cols = (unsigned short)cols;
        console_options.rows = (unsigned short)rows;
        /* A fresh launch attached on the person's terminal starts where
         * their cursor is, not on a cleared alternate screen: a TUI clears
         * the screen itself if it wants to, and a shell goes on below. */
        /* backmux shell is not inline: it starts on a cleared screen of its
         * own, with the bar (attach.c). */
        if (tail && !pipe_mode && !opts->shell && isatty(STDIN_FILENO) && isatty(STDOUT_FILENO)) {
            backmux_term_ask_cursor(&console_options.start_row, &console_options.start_col);
            if (console_options.start_row > console_options.rows) console_options.start_row = console_options.rows;
        }
    }

    /* Launched as named (symlinks intact: a venv's python finds its venv by
     * its own path); the realpath is recorded only as observed_exe. */
    char resolved_exec_path[BACKMUX_PATH_MAX];
    const char *path_to_resolve = opts->exec_argv ? opts->exec_argv[0] : (opts->exec_path && *opts->exec_path) ? opts->exec_path : argv[0];
    if (backmux_find_binary_path(path_to_resolve, resolved_exec_path, sizeof(resolved_exec_path)) != 0) {
        return backmux_report_start_failure(argv[0], errno, NULL);
    }

    char id[ID_STR_LEN] = {0}, log_path[BACKMUX_PATH_MAX] = {0}, console_sock[BACKMUX_PATH_MAX] = {0};
    char run_name[ALIAS_MAX_LEN + 1] = {0}, boot_id[128] = {0};
    /* Handshake, target-pid, parent->waiter record-ready, waiter->parent done,
     * and raw live-output pipes; adjacent R/W pairs so backmux_cloexec_pipe
     * fills them in place and the unwind closes whatever is still open. */
    enum { HS_R, HS_W, TP_R, TP_W, RR_R, RR_W, DONE_R, DONE_W, LIVE_R, LIVE_W, IO_N };
    int io[IO_N] = {-1, -1, -1, -1, -1, -1, -1, -1, -1, -1};
    struct launch_undo u = {
        .store = store,
        .id = id,
        .log_path = log_path,
        .console_sock = console_sock,
        .fds = io,
        .nfds = IO_N,
        .argc = argc,
        .claim_fd = -1,
    };

    bool pin_privileged_cwd = inv && inv->euid_root && inv->have_sudo_user && !opts->working;
    char observed_cwd[BACKMUX_PATH_MAX] = {0};
    if (pin_privileged_cwd) {
        memcpy(observed_cwd, "/", 2);
    } else if (!getcwd(observed_cwd, sizeof(observed_cwd))) {
        observed_cwd[0] = '\0';
    }
    int sb_rc = backmux_policy_prepare_launch(inv, store, opts, observed_cwd, &argc,
                                              &u.observed_argv, &u.launch_argv, &u.sandbox_cfg);
    if (sb_rc != 0) return sb_rc;
    u.argc = argc;
    console_options.sandbox = u.sandbox_cfg;
    char **observed_argv = u.observed_argv;
    char **launch_argv = u.launch_argv;

    struct timespec start_ts;
    clock_gettime(CLOCK_REALTIME, &start_ts);
    int64_t start_unix_ns = (int64_t)start_ts.tv_sec * 1000000000LL + start_ts.tv_nsec;
    bool has_boot = backmux_current_boot_id(boot_id, sizeof(boot_id));
    bool restarting_existing = existing_id && *existing_id;
    bool owns_new_log = !restarting_existing;
    off_t previous_compressed_start = -1;

    if (restarting_existing) {
        if (!backmux_valid_id(existing_id) || !opts->existing_log_path || !*opts->existing_log_path) {
            errno = EINVAL;
            launch_die(&u, "backmux: invalid restart record");
        }
        copy_field(&u, id, sizeof(id), existing_id, "backmux: restart metadata too long");
        copy_field(&u, log_path, sizeof(log_path), opts->existing_log_path, "backmux: restart metadata too long");
        if (opts->existing_run_name && *opts->existing_run_name) {
            copy_field(&u, run_name, sizeof(run_name), opts->existing_run_name, "backmux: process name too long");
        }
        /* Hold the claim across stopping and replacing the process. */
        u.claim_fd = backmux_claim_existing_run(store, id);
        if (u.claim_fd < 0) launch_die(&u, "backmux: failed to claim the process for redial");
        /* sudo-routed user-local redial: the claim is the user's, like the
         * log, so a launcher that died holding it leaves the user a file
         * they can claim again. */
        if (store->kind == STORE_USER_LOCAL && inv && inv->euid_root && inv->have_sudo_user &&
            fchown(u.claim_fd, inv->invoking_uid, inv->invoking_gid) != 0) {
            launch_die(&u, "backmux: failed to set user-local ownership");
        }
        struct backmux_run_record cur;
        char cur_path[BACKMUX_PATH_MAX];
        if (backmux_load_record_by_id(store->record_dir, id, &cur, cur_path, sizeof(cur_path)) != 0) {
            char display[ID_DISPLAY_HEX_LEN + 1];
            backmux_run_id_display(id, display);
            fprintf(stderr, "backmux: error: process %s is gone (purged while redialing)\n", display);
            launch_undo(&u);
            return BACKMUX_EXIT_NO_TARGET;
        }
        char boot_now[128];
        enum run_state state = backmux_eval_state(&cur, backmux_boot_id_or_null(boot_now));
        if (cur.recipe.compressed_output) previous_compressed_start = cur.log_start;
        backmux_free_run_record(&cur);
        if (opts->restart_signal && (state == STATE_RUNNING || state == STATE_UNKNOWN)) {
            bool ended;
            int rc = backmux_signal_one_timeout(store, id, opts->restart_signal, BACKMUX_SIGNAL_GRACE,
                                             false, opts->restart_timeout_ms, &ended);
            if (rc) {
                launch_undo(&u);
                return rc;
            }
        } else if (state == STATE_RUNNING) {
            char display[ID_DISPLAY_HEX_LEN + 1];
            backmux_run_id_display(id, display);
            fprintf(stderr, "backmux: error: process %s is already running\n", display);
            launch_undo(&u);
            return 6; /* as the caller's own check: already running */
        }
    } else {
        if (backmux_reserve_run_id(store, resolved_exec_path, argc, launch_argv,
                                observed_cwd[0] ? observed_cwd : NULL,
                                start_unix_ns, id) != 0) {
            launch_die(&u, "backmux: failed to generate id");
        }
        u.reserved = true;
        int name_rc = backmux_generate_run_name_for_id(store, id, opts->run_name, run_name);
        if (name_rc != 0) {
            launch_undo(&u);
            return name_rc;
        }
        if (backmux_checked_snprintf(log_path, sizeof(log_path), "%s/%s.log", store->log_dir, id) != 0) {
            launch_die(&u, "backmux: log path too long");
        }
    }
    if (brokered && backmux_format_console_sock_path(store, id, console_sock, sizeof(console_sock)) != 0) {
        console_sock[0] = '\0';
        launch_die(&u, "backmux: console socket path too long");
    }
    int log_preflight_fd = backmux_open_append_no_symlink(log_path);
    if (log_preflight_fd < 0) launch_die(&u, "backmux: failed to open log");
    int64_t run_log_start = backmux_output_resume(log_path, log_preflight_fd, previous_compressed_start);
    if (run_log_start < 0) {
        close(log_preflight_fd);
        launch_die(&u, "backmux: failed to locate output boundary");
    }
    /* sudo-routed user-local launch: the log is the user's from the start,
     * before the broker exists - it gives what it writes beside the log the
     * log's owner, and a fast program can end before the lchown below. */
    if (store->kind == STORE_USER_LOCAL && inv && inv->euid_root && inv->have_sudo_user &&
        fchown(log_preflight_fd, inv->invoking_uid, inv->invoking_gid) != 0) {
        close(log_preflight_fd);
        launch_die(&u, "backmux: failed to set user-local ownership");
    }
    close(log_preflight_fd);

    uid_t console_owner_uid = geteuid();
    bool console_have_allowed_peer_uid = inv && inv->euid_root && inv->have_sudo_user && inv->invoking_uid != console_owner_uid;
    uid_t console_allowed_peer_uid = console_have_allowed_peer_uid ? inv->invoking_uid : (uid_t)0;
    bool clean_child_env = inv && inv->euid_root && store && store->kind == STORE_SYSTEM_MANAGED;

    if (backmux_cloexec_pipe(io + HS_R) != 0) {
        launch_die(&u, "backmux: pipe failed");
    }
    /* A waiter stays behind as the program's parent to record its exit code:
     * foreground, -w, --rm, --restart (whose supervisor is the waiter), and
     * --secret (so saved output is masked on write). Plain -d leaves nothing
     * behind; a TTY or pipe-brokered process's broker is its parent. */
    bool waiter = !brokered && (opts->wait || tail || opts->auto_remove || restart_enabled || opts->secretc > 0);
    bool capture_output = waiter && (opts->split_output || opts->secretc > 0);
    if (!restart_enabled && (brokered || waiter) && backmux_cloexec_pipe(io + TP_R) != 0) launch_die(&u, "backmux: pipe failed");
    if (waiter && backmux_signal_pipe_open(io + RR_R) != 0) launch_die(&u, "backmux: pipe failed");
    if (waiter && tail && backmux_cloexec_pipe(io + DONE_R) != 0) launch_die(&u, "backmux: pipe failed");
    if (capture_output && tail && opts->secretc > 0 && backmux_cloexec_pipe(io + LIVE_R) != 0) launch_die(&u, "backmux: pipe failed");

    child_home = opts->inherited_home;
    backmux_child_identity_prepare(id, run_name, console_mode);
    bool fallback = !brokered && backmux_console_fallback_selected();
    g_liveness_lock = fallback && waiter;
    g_output_lock = fallback && !waiter;
    if (u.sandbox_cfg && backmux_sandbox_proxy_start(store, id, u.sandbox_cfg) != 0) { launch_undo(&u); return 1; }
    struct bm_masker *secret_masker = NULL;
    if (backmux_child_secrets_prepare(inv, store, opts->secretc, opts->secrets, &secret_masker) != 0) { launch_undo(&u); return 1; }
    console_options.secret_masker = secret_masker;
    console_options.secret_specs = opts->secrets;
    console_options.secret_spec_count = opts->secretc;
    pid_t pid = fork();
    if (pid < 0) { backmux_child_secrets_clear(); backmux_child_secrets_free_masker(secret_masker); launch_die(&u, "backmux: fork failed"); }
    if (pid == 0) {
        close(io[HS_R]);
        if (io[TP_R] >= 0) close(io[TP_R]);
        if (io[RR_W] >= 0) close(io[RR_W]);
        if (io[DONE_R] >= 0) close(io[DONE_R]);
        if (io[LIVE_R] >= 0) close(io[LIVE_R]);
        /* The claim is the launcher's alone: a broker, waiter or supervisor
         * that kept it would hold every later redial for the process's life. */
        if (u.claim_fd >= 0) close(u.claim_fd);
        if (restart_enabled) {
            run_restart_supervisor(store, id, io[HS_W], interactive_stdin,
                                   envc, env, clean_child_env,
                                   resolved_exec_path, launch_argv,
                                   restart_policy, opts->restart_delay_seconds,
                                   pin_privileged_cwd, opts->split_output, u.sandbox_cfg,
                                   secret_masker, io[RR_R], io[DONE_W], io[LIVE_W]);
        }
        if (waiter) {
            /* Double-fork: this middle process becomes the waiter; the record
             * pid/pgid/sid are the TARGET's. Its own session first, so killing
             * the caller's process group cannot leave the exit unrecorded (the
             * launcher returns only after the target has exec'd, after this). */
            (void)setsid();
            struct backmux_output_capture capture;
            if (capture_output && backmux_output_capture_open(&capture, log_path) != 0)
                child_fail_errno(io[HS_W]);
            if (capture_output) {
                backmux_output_capture_set_masker(&capture, secret_masker);
                backmux_output_capture_set_live(&capture, io[LIVE_W]);
                io[LIVE_W] = -1;
            }
            pid_t target = fork();
            if (target < 0) child_fail_errno(io[HS_W]);
            if (target != 0) {
                backmux_child_secrets_clear();
                if (g_liveness_lock) backmux_supervisor_lock_log(log_path);
                if (io[TP_W] >= 0) { (void)backmux_write_all(io[TP_W], &target, sizeof(target)); close(io[TP_W]); }
                close(io[HS_W]);
                backmux_close_stdio_to_devnull();
                signal(SIGTERM, SIG_IGN); signal(SIGINT, SIG_IGN); signal(SIGHUP, SIG_IGN); signal(SIGPIPE, SIG_IGN);
                int status = 0;
                struct waiter_exit_ctx wctx = {store, id, target, io[RR_R], io[DONE_W]};
                if (capture_output) {
                    backmux_output_capture_set_on_exit(&capture, waiter_on_child_exit, &wctx);
                    if (backmux_output_capture_wait(&capture, target, &status, NULL) != 0) status = 127 << 8;
                    backmux_output_capture_close(&capture);
                } else while (waitpid(target, &status, 0) < 0) {
                    if (errno == EINTR) continue;
                    status = 127 << 8;
                    break;
                }
                backmux_child_secrets_free_masker(secret_masker);
                if (wctx.rr_fd >= 0 || wctx.done_fd >= 0 || !capture_output) waiter_on_child_exit(&wctx, status);
                if (WIFEXITED(status)) _exit(WEXITSTATUS(status));
                if (WIFSIGNALED(status)) _exit(128 + WTERMSIG(status));
                _exit(255);
            }
            if (io[TP_W] >= 0) close(io[TP_W]);
            if (io[RR_R] >= 0) close(io[RR_R]);
            if (io[DONE_W] >= 0) close(io[DONE_W]);
            if (io[LIVE_W] >= 0) close(io[LIVE_W]);
            backmux_child_secrets_free_masker(secret_masker);
            if (capture_output && backmux_output_capture_child(&capture) != 0) child_fail_errno(io[HS_W]);
        }
        child_session_setup(io[HS_W], pin_privileged_cwd, envc, env, clean_child_env,
                            !console_mode && !interactive_stdin);
        if (brokered) {
            int nullfd = open("/dev/null", O_RDWR);
            if (nullfd < 0 || dup2(nullfd, STDIN_FILENO) < 0 || dup2(nullfd, STDOUT_FILENO) < 0 || dup2(nullfd, STDERR_FILENO) < 0)
                child_fail_errno(io[HS_W]);
            if (nullfd > STDERR_FILENO) close(nullfd);
            backmux_run_console_broker(io[HS_W], io[TP_W], store, id, log_path, console_sock, console_owner_uid,
                                       console_have_allowed_peer_uid, console_allowed_peer_uid,
                                       opts->exec_argv ? opts->exec_argc : argc, opts->exec_argv ? opts->exec_argv : launch_argv,
                                       resolved_exec_path, &console_options);
            _exit(127);
        }
        if (!capture_output) redirect_output_to_log(log_path, io[HS_W], g_output_lock);
        backmux_sandbox_exec_or_fail(u.sandbox_cfg, io[HS_W], resolved_exec_path, launch_argv);
    }

    backmux_child_secrets_clear();
    backmux_child_secrets_free_masker(secret_masker);
    secret_masker = NULL;
    if (u.sandbox_cfg && u.sandbox_cfg->life_fd >= 0) { close(u.sandbox_cfg->life_fd); u.sandbox_cfg->life_fd = -1; }
    u.reap_pid = pid;
    u.group = pid;
    u.supervisor = pid;
    u.unlink_log = owns_new_log;
    pid_t broker_pid = brokered ? pid : 0; /* the forked child is the broker itself */
    const int child_ends[] = {HS_W, TP_W, RR_R, DONE_W, LIVE_W};
    for (size_t i = 0; i < sizeof(child_ends) / sizeof(child_ends[0]); i++) {
        int slot = child_ends[i];
        if (io[slot] >= 0) { close(io[slot]); io[slot] = -1; }
    }
    int child_errno = 0;
    char child_err[512] = {0};
    int handshake = backmux_read_exec_handshake_msg(io[HS_R], &child_errno, child_err, sizeof(child_err));
    int handshake_errno = errno;
    close(io[HS_R]);
    io[HS_R] = -1;
    if (handshake < 0) {
        errno = handshake_errno;
        launch_die(&u, "backmux: exec handshake failed");
    }
    if (handshake > 0) {
        /* Close record-ready pipe without writing 'R' before reaping the waiter
         * so it sees launch abort immediately and does not block waiting for a record. */
        if (io[RR_W] >= 0) { close(io[RR_W]); io[RR_W] = -1; }
        int st;
        while (waitpid(pid, &st, 0) < 0 && errno == EINTR) continue;
        /* (reported before the undo, which frees launch_argv) */
        int start_rc = backmux_report_start_failure(launch_argv[0], child_errno, child_err);
        u.group = 0; /* the child exited and is reaped — nothing to roll back */
        launch_undo(&u);
        return start_rc;
    }
    if (io[TP_R] >= 0) {
        pid_t target_pid = -1;
        /* All of it, through signals (a resize during launch is one). */
        ssize_t n = 0;
        while ((size_t)n < sizeof(target_pid)) {
            ssize_t r = read(io[TP_R], (char *)&target_pid + n, sizeof(target_pid) - (size_t)n);
            if (r > 0) n += r;
            else if (r < 0 && errno == EINTR) continue;
            else break;
        }
        close(io[TP_R]);
        io[TP_R] = -1;
        if (n != (ssize_t)sizeof(target_pid) || target_pid <= 1) {
            errno = EIO;
            launch_die(&u, "backmux: failed to read target pid");
        }
        pid = target_pid;
        backmux_child_secrets_clear();
    if (u.sandbox_cfg && u.sandbox_cfg->life_fd >= 0) { close(u.sandbox_cfg->life_fd); u.sandbox_cfg->life_fd = -1; }
    u.reap_pid = pid;
        u.group = pid;
    }

    /* The target's identity, read first: a leader that exits at once (its
     * group living on, as in `sh -c 'worker & exit'`) leaves nothing to read
     * a moment later. */
    uint64_t id_starttime = 0, id_exe_dev = 0, id_exe_ino = 0;
    backmux_read_proc_stat_tokens(pid, NULL, &id_starttime);
    backmux_read_proc_exe(pid, &id_exe_dev, &id_exe_ino);

    struct backmux_run_record r;
    backmux_record_init_running(&r, id, log_path, pid, pid, pid, start_unix_ns,
                             opts->existing_created_unix_ns > 0 ? opts->existing_created_unix_ns : start_unix_ns);
    if (u.sandbox_cfg && u.sandbox_cfg->sandbox_dir_name[0]) { r.has_sandbox_dir = true; snprintf(r.sandbox_dir, sizeof(r.sandbox_dir), "%s", u.sandbox_cfg->sandbox_dir_name); }
    if (opts->existing_created_at && *opts->existing_created_at) {
        copy_field(&u, r.created_at, sizeof(r.created_at), opts->existing_created_at, "backmux: created timestamp too long");
    }
    if (store->kind == STORE_SYSTEM_MANAGED) {
        r.has_invocation = true;
        bool via_sudo = inv && inv->have_sudo_user;
        r.invoked_by_uid = via_sudo ? inv->invoking_uid : 0;
        r.invoked_by_gid = via_sudo ? inv->invoking_gid : 0;
        r.invoked_via_sudo = via_sudo;
        copy_field(&u, r.invoked_by_user, sizeof(r.invoked_by_user),
                   via_sudo ? inv->invoking_user : "root", "backmux: invoking user too long");
    }
    if (run_name[0]) {
        r.has_name = true;
        copy_field(&u, r.name, sizeof(r.name), run_name, "backmux: process name too long");
    }
    r.auto_remove = opts->auto_remove;
    const char *home = child_home ? child_home : getenv("HOME");
    for (int i = 0; i < envc; i++) if (!strncmp(env[i], "HOME=", 5)) home = env[i] + 5;
    if (home && *home == '/') snprintf(r.effective_home, sizeof(r.effective_home), "%s", home);
    r.pid_ns = backmux_current_pid_ns();
    /* Whether a supervisor holds the lifetime log lock - a waiter under the
     * fallback, or a broker whose endpoint came up as a FIFO - so that the
     * lock going away means the process has ended. (A plain -d process's output
     * lock says only that it runs: a program may close its output.) */
    struct stat ep;
    r.liveness_lock = brokered ? (console_sock[0] && lstat(console_sock, &ep) == 0 && S_ISFIFO(ep.st_mode))
                                   : g_liveness_lock;
    if (console_sock[0]) {
        r.has_console = true;
        copy_field(&u, r.console_sock, sizeof(r.console_sock), console_sock, "backmux: console socket path too long");
    }
    r.recipe.mode_interactive = interactive_stdin;
    r.recipe.mode_tty = console_mode;
    r.recipe.mode_detach = !tail; /* how it ran: -dt redials detached too */
    r.recipe.mode_wait = waiter;
    r.recipe.split_output = opts->split_output;
    r.recipe.compressed_output = brokered;
    r.recipe.explicit_working = opts->working != NULL;
    const struct backmux_run_record *previous = opts->existing_record;
    const struct backmux_recipe *prior = previous ? &previous->recipe : NULL;
    r.recipe.explicit_command = prior && prior->explicit_command;
    /* A process on a remote machine has no executable here. */
    const char *launch_executable = opts->exec_argv ? NULL : !prior ? resolved_exec_path : prior->has_executable ?
                                    prior->executable : prior->argv[0][0] == '/' ? prior->argv[0] : NULL;
    r.recipe.has_executable = launch_executable != NULL;
    if (launch_executable) snprintf(r.recipe.executable, sizeof(r.recipe.executable), "%s", launch_executable);
    r.recipe.allow_multi = false;
    r.log_start = run_log_start;
    r.recipe.mode_chat = opts->chat || opts->user_mode;
    r.recipe.mode_shell = opts->shell || (prior && prior->mode_shell);
    if (opts->env_source && backmux_checked_snprintf(r.recipe.env_source, sizeof(r.recipe.env_source), "%s", opts->env_source) == 0)
        r.recipe.has_env_source = true;
    /* Record the launch working directory for recall, unless the profile's
     * working setting was explicitly unset. */
    const char *recipe_dir = prior ? prior->working : observed_cwd;
    if (!opts->no_working && recipe_dir[0] &&
        backmux_checked_snprintf(r.recipe.working, sizeof(r.recipe.working), "%s", recipe_dir) == 0)
        r.recipe.has_working = true;
    r.recipe.has_chat_key = opts->chat;
    r.recipe.chat_key = console_options.chat_key;
    r.recipe.has_keys = opts->chat;
    r.recipe.lead_key = console_options.lead_key;
    r.recipe.detach_key = console_options.detach_key;
    r.recipe.has_size = console_mode && opts->size_cols > 0;
    r.recipe.size_cols = opts->size_cols;
    r.recipe.size_rows = opts->size_rows;
    if ((r.recipe.has_host = opts->shown_host != NULL)) snprintf(r.recipe.host, sizeof(r.recipe.host), "%s", opts->shown_host);
    /* The broker is its own session's leader; a message it sends for the
     * process (a backmux shell's chat) is verified against this. */
    r.has_broker = broker_pid > 1;
    r.broker_pid = broker_pid;
    if (envc > 0 && backmux_copy_argv(&r.recipe.env, envc, env) != 0) launch_die(&u, "backmux: failed to copy env metadata");
    r.recipe.envc = envc;
    if (opts->secretc > 0 && backmux_copy_argv(&r.recipe.secrets, opts->secretc, opts->secrets) != 0) launch_die(&u, "backmux: failed to copy secret metadata");
    r.recipe.secretc = opts->secretc;
    if (backmux_recipe_copy_sandbox(&r.recipe, opts) != 0) launch_die(&u, "backmux: failed to copy sandbox metadata");
    r.recipe.sandbox = (u.sandbox_cfg && u.sandbox_cfg->enabled);
    if (restart_enabled) {
        copy_field(&u, r.recipe.restart_policy, sizeof(r.recipe.restart_policy), restart_policy, "backmux: restart policy too long");
        r.recipe.has_restart_policy = true;
    }
    /* Recorded only when given, so a redial replays an explicit delay (0
     * too) and otherwise backs off again. */
    r.recipe.has_restart_delay = opts->restart_delay_seconds >= 0;
    r.recipe.restart_delay_seconds = r.recipe.has_restart_delay ? opts->restart_delay_seconds : 0;
    r.has_boot = has_boot;
    if (r.has_boot) {
        snprintf(r.boot_id, sizeof(r.boot_id), "%s", boot_id);
    }
    r.proc_starttime_ticks = id_starttime;
    r.exe_dev = id_exe_dev;
    r.exe_ino = id_exe_ino;
    if (backmux_format_argv_human(r.cmdline, sizeof(r.cmdline), argc, launch_argv) != 0) {
        snprintf(r.cmdline, sizeof(r.cmdline), "?");
    }
    r.has_observed = true;
    if (previous && previous->has_term) r.term = previous->term, r.has_term = true;
    char real_exe[BACKMUX_PATH_MAX];
    if (backmux_resolve_binary_path(resolved_exec_path, real_exe, sizeof(real_exe)) != 0)
        snprintf(real_exe, sizeof(real_exe), "%s", resolved_exec_path);
    copy_field(&u, r.observed_exe, sizeof(r.observed_exe), real_exe, "backmux: observed executable path too long");
    copy_field(&u, r.observed_cwd, sizeof(r.observed_cwd), observed_cwd, "backmux: observed cwd too long");
    r.observed_argc = argc;
    r.observed_argv = observed_argv;
    int recipe_argc = prior ? prior->argc : opts->argc;
    char **recipe_argv = prior ? prior->argv : opts->argv;
    if (previous) r.initial = previous->initial;
    else backmux_record_initial_launch(&r, recipe_argc, recipe_argv, observed_cwd);

    char record_path[BACKMUX_PATH_MAX] = {0};
#ifdef BACKMUX_TESTING
    if (getenv("BACKMUX_TEST_FAIL_RECORD_WRITE")) {
        errno = EIO;
        launch_die(&u, "backmux: failed to write record");
    }
#endif
    int record_lock = -1;
    if (restarting_existing) {
        /* A redial replaces the record, but what the person set on the process
         * (backmux save, rename) is the process's, not the run's: carried over
         * from the record as it is now, under the lock save and rename
         * write under, so one made during this launch is kept too. Keep
         * Running belongs to the run, so a relaunch starts with its default. */
        record_lock = backmux_store_lock(store->record_dir);
        struct backmux_run_record cur;
        char cur_path[BACKMUX_PATH_MAX];
        if (backmux_load_record_by_id(store->record_dir, id, &cur, cur_path, sizeof(cur_path)) == 0) {
            r.saved = cur.saved;
            r.recipe.allow_multi = cur.recipe.allow_multi;
            r.dynamic_home = cur.dynamic_home;
            r.has_name = cur.has_name;
            r.name[0] = '\0';
            if (cur.has_name) snprintf(r.name, sizeof(r.name), "%s", cur.name);
            backmux_free_run_record(&cur);
        }
    }
    if (backmux_argv_is_acp_broker(recipe_argc, recipe_argv)) {
        r.acp_broker = true;
        r.has_acp_broker = true;
    }
    int write_rc = backmux_write_record_atomic(store->record_dir, &r, recipe_argc, recipe_argv,
                                            record_path, sizeof(record_path));
    backmux_store_unlock(record_lock);
    if (write_rc != 0) {
        launch_die(&u, "backmux: failed to write record");
    }
    char history_path[BACKMUX_PATH_MAX] = "";
    if (!restarting_existing) {
        u.record_path = record_path;
        /* A new process's log and recordings start not kept. Media with no
         * history file stay kept, as everything was before this rule. */
        struct backmux_history fresh = {.created_ns = r.created_unix_ns};
        if (backmux_history_write(store, id, &fresh) == 0)
            (void)backmux_checked_snprintf(history_path, sizeof(history_path), "%s/%s.history", store->log_dir, id);
    }
    if (u.reserved) backmux_abort_run_reservation(store, id);
    backmux_release_existing_run(store, id, u.claim_fd);
    u.claim_fd = -1;

    if (store->kind == STORE_USER_LOCAL && inv && inv->euid_root && inv->have_sudo_user) {
        /* sudo-routed user-local launch: hand the artifacts back. */
        int chown_rc = 0;
        if (record_path[0] &&
            lchown(record_path, inv->invoking_uid, inv->invoking_gid) != 0) {
            chown_rc = -1;
        }
        if (lchown(log_path, inv->invoking_uid, inv->invoking_gid) != 0 ||
            (history_path[0] && lchown(history_path, inv->invoking_uid, inv->invoking_gid) != 0)) {
            chown_rc = -1;
        }
        if (console_sock[0] && backmux_path_exists(console_sock) &&
            lchown(console_sock, inv->invoking_uid, inv->invoking_gid) != 0) {
            chown_rc = -1;
        }
        if (chown_rc != 0) {
            if (errno == 0) errno = EIO;
            launch_die(&u, "backmux: failed to set user-local ownership");
        }
    }
    if (store->kind == STORE_SYSTEM_MANAGED) {
        int public_rc = 0;
#ifdef BACKMUX_TESTING
        if (getenv("BACKMUX_TEST_FAIL_PUBLIC_INDEX_WRITE")) {
            errno = EIO;
            public_rc = -1;
        } else
#endif
        if (backmux_write_public_index_atomic(store, &r, NULL) != 0) {
            public_rc = -1;
        }
        if (public_rc != 0) {
            int saved = errno ? errno : EIO;
            char public_path[BACKMUX_PATH_MAX];
            if (backmux_checked_snprintf(public_path, sizeof(public_path), "%s/%s.json", store->public_dir, r.id) == 0) {
                unlink(public_path);
            }
            errno = saved;
            launch_die(&u, "backmux: failed to write public index");
        }
    }

    if (io[RR_W] >= 0) {
        backmux_signal_pipe_send(io[RR_W], 'R');
        close(io[RR_W]);
        io[RR_W] = -1;
    }

    char display_id[ID_DISPLAY_HEX_LEN + 1];
    backmux_run_id_display(r.id, display_id);
    /* Preserve the full ID on stdout for detached launches. */
    if (!tail) {
        if (!opts->suppress_launch_id) printf("%s\n", r.id);
        fflush(stdout);
        if (!opts->split_output) {
            const char *type = console_mode ? "terminal" : pipe_mode ? "pipe process" : "service";
            backmux_sig_note(inv, "%s %s %s (%s)%s%s, PID %ld.\n", opts->existing_id ? "Relaunched" : "Started", type,
                          r.has_name ? r.name : display_id, display_id, opts->shown_host ? " on " : "",
                          opts->shown_host ? opts->shown_host : "", (long)r.pid);
        }
    }
    fflush(stdout);

    if (tail) {
        free_launch_and_observed_argv(launch_argv, observed_argv, argc);
        int tail_rc = 0;
        if (brokered) {
            /* placed from inside another process: this attach is nested in it */
            struct backmux_store home_store;
            const char *home = getenv("HOME");
            bool have_home = home && *home && backmux_init_user_store_from_home(home, &home_store) == 0;
            backmux_note_enclosing_call(store, have_home ? &home_store : NULL);
            backmux_console_set_composited(opts->chat);
            backmux_console_set_line_mode(pipe_mode, opts->split_output);
            backmux_console_set_stream(!(isatty(STDIN_FILENO) && isatty(STDOUT_FILENO)));
            backmux_console_set_forward_term(true);
            backmux_prepare_mux(inv, store);
            backmux_console_set_inline(console_options.start_row > 0);
            backmux_console_set_resident(opts->shell);
            tail_rc = backmux_run_native_console(r.console_sock);
            if (backmux_console_reader_gone()) {
                /* `backmux foo | head`: the reader has what it wanted. foo is
                 * not ours to end; say where it is, then end as a writer to
                 * a closed pipe does (141). */
                const char *label = r.has_name ? r.name : display_id;
                if (backmux_call_still_running(store, id))
                    backmux_sig_note(inv, "backmux: %s keeps running; end it with: backmux end %s\n", label, label);
                signal(SIGPIPE, SIG_DFL);
                raise(SIGPIPE);
            }
            /* A program that is over before the attach gets there is not an
             * error: it ran, and what it printed and how it exited follow. */
            /* From a script, a process that was over before the stream reached
             * it (it sent nothing) is shown from the log, too. */
            /* Inline is a stream too: a program over before the attach got
             * there can leave it with nothing (seen on macOS over FIFOs), and
             * nothing is reprinted inline - so it is shown from the log. Not
             * when the person detached: a quiet program has said nothing yet. */
            bool streamed = !(isatty(STDIN_FILENO) && isatty(STDOUT_FILENO)) ||
                            (backmux_console_was_inline() && !backmux_console_was_detached(NULL));
            bool unseen = backmux_console_was_gone() || (streamed && tail_rc == 0 && !backmux_console_heard_output());
            if (unseen) tail_rc = 0;
            /* Detached, or over (an attach that failed has said so itself).
             * An ended process's exit status is backmux's own, as for a launch
             * without -t. */
            if (tail_rc == 0 && backmux_after_attach(inv, store, &r, r.has_name ? r.name : display_id, unseen))
                tail_rc = backmux_foreground_exit_status(store, r.id);
        } else {
            tail_rc = backmux_follow_launched_call(inv, store, &r, r.has_name ? r.name : display_id, io[DONE_R], io[LIVE_R]);
            if (io[DONE_R] >= 0) { close(io[DONE_R]); io[DONE_R] = -1; }
            if (io[LIVE_R] >= 0) { close(io[LIVE_R]); io[LIVE_R] = -1; }
            if (tail_rc == 0) tail_rc = backmux_foreground_exit_status(store, r.id);
        }
        if (opts->auto_remove && backmux_call_still_running(store, r.id)) {
            /* Detached (Ctrl-Space ]) or interrupted while it runs on: it
             * is removed when it ends, as a -d --rm process is. */
            spawn_auto_remove_watcher(store, &r);
        } else if (opts->auto_remove) {
            char boot[128];
            const char *watch_boot = backmux_boot_id_or_null(boot);
            bool removed = false;
            int prune_rc = backmux_prune_one_run(store, r.id, watch_boot, true, &removed);
            /* 5: already gone (removed meanwhile) - what --rm wanted */
            if (tail_rc == 0 && prune_rc != 0 && prune_rc != 5) tail_rc = prune_rc;
        }
        backmux_recipe_free_launch_lists(&r.recipe);
        free(u.sandbox_cfg);
        return tail_rc;
    }
    if (opts->auto_remove) {
        spawn_auto_remove_watcher(store, &r);
    }
    backmux_recipe_free_launch_lists(&r.recipe);
    free(u.sandbox_cfg);
    free_launch_and_observed_argv(launch_argv, observed_argv, argc);
    return 0;
}

int backmux_ensure_start_store_for_command(const struct backmux_invocation *inv,
                                          bool requested_system,
                                          bool owned,
                                          const char *command,
                                          int argc,
                                          char **argv,
                                          struct backmux_store *store) {
    bool wants_system_store = (inv && inv->euid_root) || requested_system;

    if (wants_system_store &&
        backmux_start_target_is_within_invoking_home(inv, owned, command, argc, argv)) {
        if (inv && inv->euid_root && inv->have_sudo_user) {
            return backmux_ensure_invoking_user_store(inv, store);
        }
        return backmux_ensure_user_store_for_current_user(store);
    }

    if (wants_system_store) {
        return backmux_ensure_system_store(store);
    }
    return backmux_ensure_user_store_for_current_user(store);
}
