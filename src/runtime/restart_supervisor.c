/* runtime/restart_supervisor.c - restart policy supervision loop.
 * Keeps one output-capture state across worker restarts so old background
 * children's pipes continue draining in the supervisor's own poll set without
 * spawning any untracked helper processes. */
#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/runtime_internal.h"
#include "backmux/core.h"
#include "backmux/store.h"
#include "backmux/term.h"
#include "backmux/output.h"

static volatile sig_atomic_t g_restart_stop = 0;
static int g_restart_stop_pipe[2] = {-1, -1};

static _Noreturn void supervisor_fail_errno(int handshake_fd) {
    int e = errno;
    (void)backmux_write_all(handshake_fd, &e, sizeof(e));
    _exit(127);
}

static void handle_restart_signal(int signo) {
    (void)signo;
    g_restart_stop = 1;
    if (g_restart_stop_pipe[1] >= 0) {
        char b = 1;
        ssize_t r = write(g_restart_stop_pipe[1], &b, 1);
        (void)r;
    }
}

static void close_stop_pipe(void) {
    for (int i = 0; i < 2; i++) {
        if (g_restart_stop_pipe[i] >= 0) {
            close(g_restart_stop_pipe[i]);
            g_restart_stop_pipe[i] = -1;
        }
    }
}

static void supervisor_note(struct backmux_output_capture *capture, bool use_capture,
                            const char *fmt, ...) {
    char msg[BACKMUX_PATH_MAX + 128];
    va_list ap;
    va_start(ap, fmt);
    int mn = vsnprintf(msg, sizeof(msg), fmt, ap);
    va_end(ap);
    if (mn <= 0) return;
    size_t mlen = (size_t)mn < sizeof(msg) ? (size_t)mn : sizeof(msg) - 1;
    if (use_capture) backmux_output_capture_write(capture, BACKMUX_OUTPUT_STDERR, msg, mlen);
    else (void)backmux_write_all(STDERR_FILENO, msg, mlen);
}

static void sleep_restart_delay(int seconds, struct backmux_output_capture *capture, bool use_capture) {
    if (seconds <= 0 || g_restart_stop) return;
    if (use_capture) {
        backmux_output_capture_sleep(capture, seconds, &g_restart_stop);
        return;
    }
    int64_t deadline = backmux_monotonic_ms() + (int64_t)seconds * 1000;
    while (!g_restart_stop) {
        int64_t rem = deadline - backmux_monotonic_ms();
        if (rem <= 0) break;
        struct pollfd pfd = {.fd = g_restart_stop_pipe[0], .events = POLLIN};
        int n = poll(&pfd, g_restart_stop_pipe[0] >= 0 ? 1 : 0, (int)(rem > INT_MAX ? INT_MAX : rem));
        if (n < 0 && errno == EINTR) continue;
        if (n > 0 && g_restart_stop_pipe[0] >= 0) {
            char drain[16];
            while (read(g_restart_stop_pipe[0], drain, sizeof(drain)) > 0) continue;
        }
        break;
    }
}

_Noreturn void backmux_run_restart_supervisor(const struct backmux_restart_supervisor_cfg *cfg) {
    int handshake_fd = cfg->handshake_fd;
    int fd = backmux_open_append_no_symlink(cfg->log_path);
    if (fd < 0) supervisor_fail_errno(handshake_fd);
    if (dup2(fd, STDOUT_FILENO) < 0 || dup2(fd, STDERR_FILENO) < 0) supervisor_fail_errno(handshake_fd);
    if (fd > STDERR_FILENO) close(fd);

    if (backmux_cloexec_pipe(g_restart_stop_pipe) != 0) {
        int e = errno;
        char msg[128];
        snprintf(msg, sizeof(msg), "failed to create restart stop pipe: %s", strerror(e ? e : EIO));
        backmux_write_exec_handshake_msg(handshake_fd, e ? e : EIO, msg);
        _exit(127);
    }
    for (int i = 0; i < 2; i++) {
        int fl = fcntl(g_restart_stop_pipe[i], F_GETFL);
        if (fl >= 0) (void)fcntl(g_restart_stop_pipe[i], F_SETFL, fl | O_NONBLOCK);
    }
    struct sigaction sa = {0};
    sa.sa_handler = handle_restart_signal;
    sigemptyset(&sa.sa_mask);
    sigaction(SIGTERM, &sa, NULL);
    sigaction(SIGINT, &sa, NULL);
    sigaction(SIGHUP, &sa, NULL);
    signal(SIGPIPE, SIG_IGN);

    int failures = 0;
    int status = 0;
    int backoff = BACKMUX_RESTART_BACKOFF_FIRST_S;
    bool have_status = false;
    bool use_capture = cfg->split_output || cfg->secret_masker != NULL;
    bool capture_open = false;
    struct backmux_output_capture capture;

    if (use_capture) {
        if (backmux_output_capture_open(&capture, cfg->log_path) != 0) supervisor_fail_errno(handshake_fd);
        capture_open = true;
        backmux_output_capture_set_masker(&capture, cfg->secret_masker);
        backmux_output_capture_set_live(&capture, cfg->live_fd);
        backmux_output_capture_set_stop_fd(&capture, g_restart_stop_pipe[0]);
        backmux_output_capture_set_return_on_exit(&capture, true);
    }

    while (!g_restart_stop) {
        struct timespec run_start;
        clock_gettime(CLOCK_MONOTONIC, &run_start);
        bool first = handshake_fd >= 0;
        if (use_capture && !first && backmux_output_capture_next_worker(&capture) != 0) {
            supervisor_note(&capture, capture_open, "backmux: could not capture restarted process output: %s\n",
                            strerror(errno));
            break;
        }
        int exec_pipe[2] = {-1, -1};
        if (first && backmux_cloexec_pipe(exec_pipe) != 0) supervisor_fail_errno(handshake_fd);
        pid_t worker = fork();
        if (worker < 0) {
            if (first) supervisor_fail_errno(handshake_fd);
            supervisor_note(&capture, capture_open, "backmux: restart supervisor failed to fork: %s\n",
                            strerror(errno));
            if (capture_open) {
                backmux_output_capture_finish(&capture);
                backmux_output_capture_close(&capture);
            }
            backmux_mark_finished_and_notify(cfg->store, cfg->id, 127 << 8, getpid(),
                                             cfg->record_ready_fd, cfg->done_fd);
            close_stop_pipe();
            backmux_child_secrets_free_masker(cfg->secret_masker);
            _exit(127);
        }
        if (worker == 0) {
            if (cfg->record_ready_fd >= 0) close(cfg->record_ready_fd);
            if (cfg->done_fd >= 0) close(cfg->done_fd);
            close_stop_pipe();
            backmux_child_secrets_free_masker(cfg->secret_masker);
            signal(SIGPIPE, SIG_DFL);
            signal(SIGTERM, SIG_DFL);
            signal(SIGINT, SIG_DFL);
            signal(SIGHUP, SIG_DFL);
            if (use_capture && backmux_output_capture_child(&capture) != 0) {
                if (first) supervisor_fail_errno(exec_pipe[1]);
                _exit(125);
            }
            execv(cfg->resolved_exec_path, cfg->launch_argv);
            int e = errno ? errno : EIO;
            if (first) {
                (void)backmux_write_all(exec_pipe[1], &e, sizeof(e));
            } else {
                fprintf(stderr, "backmux: cannot restart '%s': %s\n", cfg->resolved_exec_path, strerror(e));
            }
            _exit(127);
        }
        if (first) {
            close(exec_pipe[1]);
            int worker_errno = 0;
            char worker_err[512] = {0};
            int hs = backmux_read_exec_handshake_msg(exec_pipe[0], &worker_errno, worker_err, sizeof(worker_err));
            close(exec_pipe[0]);
            if (hs != 0) {
                if (hs < 0) kill(worker, SIGKILL);
                while (waitpid(worker, NULL, 0) < 0 && errno == EINTR) continue;
                backmux_write_exec_handshake_msg(handshake_fd, hs > 0 && worker_errno ? worker_errno : EIO, worker_err);
                if (capture_open) backmux_output_capture_close(&capture);
                close_stop_pipe();
                backmux_child_secrets_free_masker(cfg->secret_masker);
                _exit(127);
            }
            close(handshake_fd);
            handshake_fd = -1;
            if (cfg->liveness_lock) backmux_supervisor_lock_log(cfg->log_path);
        }
        if (use_capture) {
            if (backmux_output_capture_wait(&capture, worker, &status, &g_restart_stop) != 0) status = 127 << 8;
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
        if (!backmux_restart_should_run_again(cfg->restart_policy, status, failures)) break;
        if (WIFSIGNALED(status))
            supervisor_note(&capture, capture_open, "backmux: restarting %s after signal %d\n",
                            cfg->resolved_exec_path, WTERMSIG(status));
        else
            supervisor_note(&capture, capture_open, "backmux: restarting %s after exit status %d\n",
                            cfg->resolved_exec_path, WIFEXITED(status) ? WEXITSTATUS(status) : status);
        if (cfg->restart_delay_seconds != BACKMUX_RESTART_BACKOFF) {
            sleep_restart_delay(cfg->restart_delay_seconds, &capture, use_capture);
        } else {
            struct timespec run_end;
            clock_gettime(CLOCK_MONOTONIC, &run_end);
            if (run_end.tv_sec - run_start.tv_sec >= BACKMUX_RESTART_BACKOFF_RESET_S)
                backoff = BACKMUX_RESTART_BACKOFF_FIRST_S;
            sleep_restart_delay(backoff, &capture, use_capture);
            backoff = backoff * 2 > BACKMUX_RESTART_BACKOFF_MAX_S ? BACKMUX_RESTART_BACKOFF_MAX_S : backoff * 2;
        }
    }
    if (capture_open) {
        backmux_output_capture_finish(&capture);
        backmux_output_capture_close(&capture);
    } else if (cfg->live_fd >= 0) {
        close(cfg->live_fd);
    }
    if (have_status)
        backmux_mark_finished_and_notify(cfg->store, cfg->id, status, getpid(), cfg->record_ready_fd, cfg->done_fd);
    else {
        if (cfg->record_ready_fd >= 0) close(cfg->record_ready_fd);
        if (cfg->done_fd >= 0) close(cfg->done_fd);
    }
    close_stop_pipe();
    backmux_child_secrets_free_masker(cfg->secret_masker);
    _exit(0);
}
