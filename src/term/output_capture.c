/* Pipe capture lifecycle and event-driven poll loops for non-PTY processes. */
#include "backmux/config.h"
#include "backmux/core.h"
#include "backmux/output.h"
#include "backmux/platform.h"
#include "backmux/term.h"
#include "backmux_core.h"
#include "output_internal.h"

static void close_fd(int *fd) {
    if (*fd >= 0) close(*fd);
    *fd = -1;
}

static volatile sig_atomic_t g_capture_chld_wfd = -1;

static void handle_capture_sigchld(int signo) {
    (void)signo;
    int saved = errno;
    int wfd = (int)g_capture_chld_wfd;
    if (wfd >= 0) {
        char b = 1;
        ssize_t r = write(wfd, &b, 1);
        (void)r;
    }
    errno = saved;
}

static void drain_signal_fd(int fd) {
    char drain[16];
    while (read(fd, drain, sizeof(drain)) > 0) continue;
}

static bool chld_watch_open(int chld_pipe[2], struct sigaction *old_chld) {
    chld_pipe[0] = chld_pipe[1] = -1;
    if (backmux_cloexec_pipe(chld_pipe) != 0) return false;
    for (int i = 0; i < 2; i++) {
        int fl = fcntl(chld_pipe[i], F_GETFL);
        if (fl >= 0) (void)fcntl(chld_pipe[i], F_SETFL, fl | O_NONBLOCK);
    }
    g_capture_chld_wfd = chld_pipe[1];
    struct sigaction sa = {0};
    sa.sa_handler = handle_capture_sigchld;
    sigemptyset(&sa.sa_mask);
    sa.sa_flags = SA_NOCLDSTOP;
    if (sigaction(SIGCHLD, &sa, old_chld) != 0) {
        g_capture_chld_wfd = -1;
        close_fd(&chld_pipe[0]);
        close_fd(&chld_pipe[1]);
        return false;
    }
    return true;
}

static void chld_watch_close(int chld_pipe[2], bool installed, const struct sigaction *old_chld) {
    if (installed) (void)sigaction(SIGCHLD, old_chld, NULL);
    g_capture_chld_wfd = -1;
    close_fd(&chld_pipe[0]);
    close_fd(&chld_pipe[1]);
}

void backmux_output_capture_close(struct backmux_output_capture *capture) {
    close_fd(&capture->log);
    close_fd(&capture->index);
    for (int stream = 0; stream < 2; stream++)
        for (int end = 0; end < 2; end++) close_fd(&capture->pipe[stream][end]);
    for (int i = 0; i < capture->nold_pipes; i++) {
        close_fd(&capture->old_pipes[i].fd);
        if (capture->old_pipes[i].mask_stream) {
            bm_mask_stream_free(capture->old_pipes[i].mask_stream);
            capture->old_pipes[i].mask_stream = NULL;
        }
    }
    capture->nold_pipes = 0;
    for (int i = 0; i < 2; i++) {
        if (capture->mask_stream[i]) {
            bm_mask_stream_free(capture->mask_stream[i]);
            capture->mask_stream[i] = NULL;
        }
    }
    if (capture->meta_mask_stream) {
        bm_mask_stream_free(capture->meta_mask_stream);
        capture->meta_mask_stream = NULL;
    }
    backmux_output_live_drop(capture);
    free(capture->live_q);
    capture->live_q = NULL;
    capture->live_q_cap = 0;
    capture->masker = NULL;
    capture->stop_fd = -1;
}

void backmux_output_capture_set_masker(struct backmux_output_capture *capture, struct bm_masker *masker) {
    if (capture) capture->masker = masker;
}

void backmux_output_capture_set_live(struct backmux_output_capture *capture, int fd) {
    if (!capture) return;
    capture->live_fd = fd;
    if (fd >= 0) {
        int fl = fcntl(fd, F_GETFL);
        if (fl >= 0) (void)fcntl(fd, F_SETFL, fl | O_NONBLOCK);
    }
}

void backmux_output_capture_set_stop_fd(struct backmux_output_capture *capture, int fd) {
    if (capture) capture->stop_fd = fd;
}

void backmux_output_capture_set_return_on_exit(struct backmux_output_capture *capture, bool on) {
    if (capture) capture->return_on_exit = on;
}

void backmux_output_capture_set_on_exit(struct backmux_output_capture *capture,
                                        void (*cb)(void *ctx, int status), void *ctx) {
    if (!capture) return;
    capture->on_child_exit = cb;
    capture->on_child_exit_ctx = ctx;
}

int backmux_output_capture_open(struct backmux_output_capture *capture, const char *path) {
    *capture = (struct backmux_output_capture){.log = -1, .index = -1, .pipe = {{-1, -1}, {-1, -1}},
                                               .run_num = 1, .live_fd = -1, .stop_fd = -1};
    capture->log = backmux_open_append_no_symlink(path);
    if (capture->log < 0) goto fail;
    capture->index = backmux_output_index_for_writer(path, capture->log);
    if (capture->index < 0) goto fail;
    struct stat log;
    if (fstat(capture->log, &log) != 0) goto fail;
    capture->end = log.st_size;
    for (int stream = 0; stream < 2; stream++)
        if (backmux_cloexec_pipe(capture->pipe[stream]) != 0) goto fail;
    return 0;
fail: {
    int error = errno;
    backmux_output_capture_close(capture);
    errno = error;
    return -1;
}
}

static void adopt_old_pipe(struct backmux_output_capture *capture, int *fdp,
                           struct bm_mask_stream **msp, unsigned stream) {
    if (*fdp < 0) {
        backmux_output_flush_stream(capture, msp, stream);
        return;
    }
    int fd = *fdp;
    *fdp = -1;
    struct bm_mask_stream *ms = *msp;
    *msp = NULL;
    if (capture->nold_pipes >= BACKMUX_CAPTURE_MAX_OLD_PIPES) {
        unsigned old_run = capture->old_pipes[0].run_num;
        unsigned old_stream = capture->old_pipes[0].stream;
        backmux_output_flush_stream(capture, &capture->old_pipes[0].mask_stream, old_stream);
        close_fd(&capture->old_pipes[0].fd);
        memmove(capture->old_pipes, capture->old_pipes + 1,
                (size_t)(BACKMUX_CAPTURE_MAX_OLD_PIPES - 1) * sizeof(capture->old_pipes[0]));
        capture->nold_pipes--;
        char msg[128];
        int mn = snprintf(msg, sizeof(msg),
                          "backmux: closing oldest background pipe (run %u %s); limit of %d reached\n",
                          old_run, old_stream == BACKMUX_OUTPUT_STDERR ? "stderr" : "stdout",
                          BACKMUX_CAPTURE_MAX_OLD_PIPES);
        if (mn > 0) {
            size_t mlen = (size_t)mn < sizeof(msg) ? (size_t)mn : sizeof(msg) - 1;
            backmux_output_capture_write(capture, BACKMUX_OUTPUT_STDERR, msg, mlen);
        }
    }
    capture->old_pipes[capture->nold_pipes++] = (struct backmux_capture_old_pipe){
        .fd = fd, .stream = stream, .run_num = capture->run_num, .mask_stream = ms,
    };
}

int backmux_output_capture_next_worker(struct backmux_output_capture *capture) {
    for (int i = 0; i < 2; i++) {
        close_fd(&capture->pipe[i][1]);
        adopt_old_pipe(capture, &capture->pipe[i][0], &capture->mask_stream[i],
                       BACKMUX_OUTPUT_STDOUT + (unsigned)i);
    }
    capture->run_num++;
    for (int i = 0; i < 2; i++)
        if (backmux_cloexec_pipe(capture->pipe[i]) != 0) return -1;
    return 0;
}

int backmux_output_capture_child(struct backmux_output_capture *capture) {
    if (dup2(capture->pipe[0][1], STDOUT_FILENO) < 0 ||
        dup2(capture->pipe[1][1], STDERR_FILENO) < 0)
        return -1;
    backmux_output_capture_close(capture);
    return 0;
}

void backmux_output_capture_finish(struct backmux_output_capture *capture) {
    if (!capture) return;
    backmux_output_flush_mask(capture);
    backmux_output_live_flush(capture);
}

static void close_old_pipe_at(struct backmux_output_capture *capture, int idx) {
    backmux_output_flush_stream(capture, &capture->old_pipes[idx].mask_stream, capture->old_pipes[idx].stream);
    close_fd(&capture->old_pipes[idx].fd);
    if (idx + 1 < capture->nold_pipes)
        memmove(capture->old_pipes + idx, capture->old_pipes + idx + 1,
                (size_t)(capture->nold_pipes - idx - 1) * sizeof(capture->old_pipes[0]));
    capture->nold_pipes--;
}

static void read_ready_pipes(struct backmux_output_capture *capture, const struct pollfd *pfds,
                             const int cur_idx[2], int old_start) {
    for (int i = 0; i < 2; i++) {
        if (cur_idx[i] < 0 || !pfds[cur_idx[i]].revents) continue;
        char buf[16384];
        ssize_t bytes = read(capture->pipe[i][0], buf, sizeof(buf));
        unsigned stream = BACKMUX_OUTPUT_STDOUT + (unsigned)i;
        if (bytes > 0) {
            backmux_output_save(capture, &capture->mask_stream[i], stream, buf, (size_t)bytes);
        } else if (bytes == 0 || errno != EINTR) {
            backmux_output_flush_stream(capture, &capture->mask_stream[i], stream);
            close_fd(&capture->pipe[i][0]);
        }
    }
    for (int i = capture->nold_pipes - 1; i >= 0; i--) {
        if (!pfds[old_start + i].revents) continue;
        char buf[16384];
        ssize_t bytes = read(capture->old_pipes[i].fd, buf, sizeof(buf));
        if (bytes > 0) {
            backmux_output_save(capture, &capture->old_pipes[i].mask_stream,
                                capture->old_pipes[i].stream, buf, (size_t)bytes);
        } else if (bytes == 0 || errno != EINTR) {
            close_old_pipe_at(capture, i);
        }
    }
}

static void drain_ready_pipes(struct backmux_output_capture *capture) {
    for (unsigned pass = 0; pass < 64; pass++) {
        struct pollfd r[2 + BACKMUX_CAPTURE_MAX_OLD_PIPES];
        nfds_t nfds = 0;
        int cur_idx[2] = {-1, -1};
        for (int i = 0; i < 2; i++) {
            if (capture->pipe[i][0] >= 0) {
                cur_idx[i] = (int)nfds;
                r[nfds++] = (struct pollfd){.fd = capture->pipe[i][0], .events = POLLIN};
            }
        }
        int old_start = (int)nfds;
        for (int i = 0; i < capture->nold_pipes; i++)
            r[nfds++] = (struct pollfd){.fd = capture->old_pipes[i].fd, .events = POLLIN};
        if (nfds == 0 || poll(r, nfds, 0) <= 0) break;
        read_ready_pipes(capture, r, cur_idx, old_start);
    }
}

void backmux_output_capture_sleep(struct backmux_output_capture *capture, int seconds,
                                  volatile sig_atomic_t *stop) {
    if (seconds <= 0 || (stop && *stop)) return;
    int64_t deadline = backmux_monotonic_ms() + (int64_t)seconds * 1000;
    while (!stop || !*stop) {
        int64_t rem = deadline - backmux_monotonic_ms();
        if (rem <= 0) break;
        struct pollfd pfds[4 + BACKMUX_CAPTURE_MAX_OLD_PIPES];
        nfds_t nfds = 0;
        int stop_idx = -1, live_idx = -1, cur_idx[2] = {-1, -1};
        if (capture->stop_fd >= 0) {
            stop_idx = (int)nfds;
            pfds[nfds++] = (struct pollfd){.fd = capture->stop_fd, .events = POLLIN};
        }
        if (capture->live_fd >= 0 && capture->live_q_len > 0) {
            live_idx = (int)nfds;
            pfds[nfds++] = (struct pollfd){.fd = capture->live_fd, .events = POLLOUT};
        }
        for (int i = 0; i < 2; i++) {
            if (capture->pipe[i][0] >= 0) {
                cur_idx[i] = (int)nfds;
                pfds[nfds++] = (struct pollfd){.fd = capture->pipe[i][0], .events = POLLIN};
            }
        }
        int old_start = (int)nfds;
        for (int i = 0; i < capture->nold_pipes; i++)
            pfds[nfds++] = (struct pollfd){.fd = capture->old_pipes[i].fd, .events = POLLIN};
        int n = poll(pfds, nfds, (int)(rem > INT_MAX ? INT_MAX : rem));
        if (n < 0 && errno == EINTR) continue;
        if (n <= 0) break;
        if (stop_idx >= 0 && pfds[stop_idx].revents) {
            char drain[16];
            while (read(capture->stop_fd, drain, sizeof(drain)) > 0) continue;
            break;
        }
        if (live_idx >= 0 && pfds[live_idx].revents) backmux_output_live_flush(capture);
        read_ready_pipes(capture, pfds, cur_idx, old_start);
    }
}

int backmux_output_capture_wait(struct backmux_output_capture *capture, pid_t child, int *status,
                              volatile sig_atomic_t *stop) {
    close_fd(&capture->pipe[0][1]);
    close_fd(&capture->pipe[1][1]);
    struct backmux_event_watch watch;
    backmux_event_watch_init(&watch);
    (void)backmux_event_watch_add_pid(&watch, child);
    int chld_pipe[2] = {-1, -1};
    struct sigaction old_chld;
    bool chld_installed = !watch.watching_pid && chld_watch_open(chld_pipe, &old_chld);
    if (!watch.watching_pid && !chld_installed) {
        /* No pidfd or kqueue watch and no SIGCHLD pipe (for example no free descriptors). */
        static const char note[] = "backmux: cannot watch the program's exit; it is recorded when its output closes\n";
        backmux_output_capture_write(capture, BACKMUX_OUTPUT_STDERR, note, sizeof(note) - 1);
    }
    bool ended = false, signaled = false, notified = false;
    for (;;) {
        if (!ended) {
            if (stop && *stop && !signaled) {
                signaled = true;
                (void)kill(child, SIGTERM);
            }
            pid_t rc = waitpid(child, status, WNOHANG);
            if (rc < 0 && errno != EINTR) {
                backmux_output_flush_mask(capture);
                chld_watch_close(chld_pipe, chld_installed, &old_chld);
                backmux_event_watch_close(&watch);
                return -1;
            }
            if (rc == child) {
                ended = true;
                watch.watching_pid = false;
                drain_ready_pipes(capture);
                if (capture->return_on_exit) {
                    chld_watch_close(chld_pipe, chld_installed, &old_chld);
                    backmux_event_watch_close(&watch);
                    return 0;
                }
                if (capture->pipe[0][0] < 0 && capture->pipe[1][0] < 0 && capture->nold_pipes == 0)
                    backmux_output_flush_mask(capture);
                if (capture->on_child_exit && !notified) {
                    notified = true;
                    backmux_output_live_flush(capture);
                    capture->on_child_exit(capture->on_child_exit_ctx, *status);
                    backmux_output_live_drop(capture);
                }
            }
        }
        if (capture->pipe[0][0] < 0 && capture->pipe[1][0] < 0 && capture->nold_pipes == 0) break;
        struct pollfd pfds[5 + BACKMUX_CAPTURE_MAX_OLD_PIPES];
        nfds_t nfds = 0;
        int p_idx[2] = {-1, -1}, live_idx = -1, pid_idx = -1, stop_idx = -1;
        for (int i = 0; i < 2; i++) {
            if (capture->pipe[i][0] >= 0) {
                p_idx[i] = (int)nfds;
                pfds[nfds++] = (struct pollfd){.fd = capture->pipe[i][0], .events = POLLIN};
            }
        }
        int old_start = (int)nfds;
        for (int i = 0; i < capture->nold_pipes; i++)
            pfds[nfds++] = (struct pollfd){.fd = capture->old_pipes[i].fd, .events = POLLIN};
        if (capture->live_fd >= 0 && capture->live_q_len > 0) {
            live_idx = (int)nfds;
            pfds[nfds++] = (struct pollfd){.fd = capture->live_fd, .events = POLLOUT};
        }
        int pid_wfd = -1;
        if (!ended) {
            if (watch.watching_pid) pid_wfd = watch.pid_fd >= 0 ? watch.pid_fd : watch.watch_fd;
            else pid_wfd = chld_pipe[0];
        }
        if (pid_wfd >= 0) {
            pid_idx = (int)nfds;
            pfds[nfds++] = (struct pollfd){.fd = pid_wfd, .events = POLLIN};
        }
        if (!ended && !signaled && capture->stop_fd >= 0) {
            stop_idx = (int)nfds;
            pfds[nfds++] = (struct pollfd){.fd = capture->stop_fd, .events = POLLIN};
        }
        int n = poll(pfds, nfds, -1);
        if (n < 0 && errno == EINTR) continue;
        if (n < 0) {
            backmux_output_flush_mask(capture);
            chld_watch_close(chld_pipe, chld_installed, &old_chld);
            backmux_event_watch_close(&watch);
            return -1;
        }
        if (pid_idx >= 0 && !watch.watching_pid && pfds[pid_idx].revents) drain_signal_fd(chld_pipe[0]);
        if (stop_idx >= 0 && pfds[stop_idx].revents) drain_signal_fd(capture->stop_fd);
        if (live_idx >= 0 && pfds[live_idx].revents) backmux_output_live_flush(capture);
        read_ready_pipes(capture, pfds, p_idx, old_start);
    }
    backmux_output_flush_mask(capture);
    backmux_output_live_flush(capture);
    while (!ended) {
        if (stop && *stop && !signaled) {
            signaled = true;
            (void)kill(child, SIGTERM);
        }
        int pid_wfd = watch.watching_pid ? (watch.pid_fd >= 0 ? watch.pid_fd : watch.watch_fd) : chld_pipe[0];
        if ((!stop && capture->stop_fd < 0) || pid_wfd < 0) {
            pid_t rc = waitpid(child, status, 0);
            if (rc == child) {
                ended = true;
                break;
            }
            if (rc < 0 && errno != EINTR) {
                chld_watch_close(chld_pipe, chld_installed, &old_chld);
                backmux_event_watch_close(&watch);
                return -1;
            }
            continue;
        }
        pid_t rc = waitpid(child, status, WNOHANG);
        if (rc == child) {
            ended = true;
            break;
        }
        if (rc < 0 && errno != EINTR) {
            chld_watch_close(chld_pipe, chld_installed, &old_chld);
            backmux_event_watch_close(&watch);
            return -1;
        }
        if (rc < 0) continue;
        struct pollfd pfds[2];
        nfds_t nfds = 0;
        int pid_idx = -1, stop_idx = -1;
        pid_idx = (int)nfds;
        pfds[nfds++] = (struct pollfd){.fd = pid_wfd, .events = POLLIN};
        if (!signaled && capture->stop_fd >= 0) {
            stop_idx = (int)nfds;
            pfds[nfds++] = (struct pollfd){.fd = capture->stop_fd, .events = POLLIN};
        }
        int n = poll(pfds, nfds, -1);
        if (n < 0 && errno == EINTR) continue;
        if (n < 0) {
            chld_watch_close(chld_pipe, chld_installed, &old_chld);
            backmux_event_watch_close(&watch);
            return -1;
        }
        if (pid_idx >= 0 && !watch.watching_pid && pfds[pid_idx].revents) drain_signal_fd(chld_pipe[0]);
        if (stop_idx >= 0 && pfds[stop_idx].revents) drain_signal_fd(capture->stop_fd);
    }
    chld_watch_close(chld_pipe, chld_installed, &old_chld);
    backmux_event_watch_close(&watch);
    if (capture->on_child_exit && !notified) {
        capture->on_child_exit(capture->on_child_exit_ctx, *status);
        backmux_output_live_drop(capture);
    }
    return 0;
}
