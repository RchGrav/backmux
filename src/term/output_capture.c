/* Pipe capture for non-PTY processes: merged streaming secret masking into
 * <id>.log/.output, non-blocking bounded live output carrying the same masked
 * byte stream, and event-driven drain until all writers close. */
#include "backmux/config.h"
#include "backmux/core.h"
#include "backmux/output.h"
#include "backmux/platform.h"
#include "backmux/term.h"
#include "backmux_core.h"

#define LIVE_QUEUE_MAX (256u * 1024u)

static void close_fd(int *fd) {
    if (*fd >= 0) close(*fd);
    *fd = -1;
}

static void zero_bytes(void *p, size_t n) {
    if (!p || !n) return;
    volatile unsigned char *v = p;
    while (n--) *v++ = 0;
}

static void pack_be64(unsigned char *p, uint64_t v) {
    for (int i = 7; i >= 0; i--) {
        p[i] = (unsigned char)(v & 0xffu);
        v >>= 8;
    }
}

static void live_drop(struct backmux_output_capture *capture) {
    close_fd(&capture->live_fd);
    zero_bytes(capture->live_q, capture->live_q_cap);
    capture->live_q_head = capture->live_q_len = 0;
}

void backmux_output_capture_close(struct backmux_output_capture *capture) {
    close_fd(&capture->log);
    close_fd(&capture->index);
    for (int stream = 0; stream < 2; stream++)
        for (int end = 0; end < 2; end++) close_fd(&capture->pipe[stream][end]);
    if (capture->mask_stream) {
        bm_mask_stream_free(capture->mask_stream);
        capture->mask_stream = NULL;
    }
    live_drop(capture);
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

void backmux_output_capture_set_detach_on_exit(struct backmux_output_capture *capture, bool on) {
    if (capture) capture->detach_on_exit = on;
}

void backmux_output_capture_set_on_exit(struct backmux_output_capture *capture,
                                        void (*cb)(void *ctx, int status), void *ctx) {
    if (!capture) return;
    capture->on_child_exit = cb;
    capture->on_child_exit_ctx = ctx;
}

int backmux_output_capture_open(struct backmux_output_capture *capture, const char *path) {
    *capture = (struct backmux_output_capture){.log = -1, .index = -1, .pipe = {{-1, -1}, {-1, -1}},
                                               .live_fd = -1, .stop_fd = -1};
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

int backmux_output_capture_child(struct backmux_output_capture *capture) {
    if (dup2(capture->pipe[0][1], STDOUT_FILENO) < 0 ||
        dup2(capture->pipe[1][1], STDERR_FILENO) < 0)
        return -1;
    backmux_output_capture_close(capture);
    return 0;
}

static void live_flush_nonblock(struct backmux_output_capture *capture) {
    while (capture->live_fd >= 0 && capture->live_q_len > 0) {
        ssize_t w = write(capture->live_fd, capture->live_q + capture->live_q_head, capture->live_q_len);
        if (w > 0) {
            capture->live_q_head += (size_t)w;
            capture->live_q_len -= (size_t)w;
            if (capture->live_q_len == 0) capture->live_q_head = 0;
        } else if (w < 0 && errno == EINTR) {
            continue;
        } else if (w < 0 && (errno == EAGAIN || errno == EWOULDBLOCK)) {
            return;
        } else {
            live_drop(capture);
            return;
        }
    }
    if (capture->live_q_len == 0 && capture->live_overflow) live_drop(capture);
}

static bool live_q_append(struct backmux_output_capture *capture, const void *data, size_t n) {
    if (capture->live_q_head > 0 && capture->live_q_head + capture->live_q_len + n > capture->live_q_cap) {
        memmove(capture->live_q, capture->live_q + capture->live_q_head, capture->live_q_len);
        capture->live_q_head = 0;
    }
    if (capture->live_q_head + capture->live_q_len + n > capture->live_q_cap) {
        size_t ncap = capture->live_q_cap ? capture->live_q_cap * 2 : 32768u;
        while (ncap < capture->live_q_head + capture->live_q_len + n) ncap *= 2;
        unsigned char *p = malloc(ncap);
        if (!p) return false;
        if (capture->live_q_len > 0)
            memcpy(p, capture->live_q + capture->live_q_head, capture->live_q_len);
        zero_bytes(capture->live_q, capture->live_q_cap);
        free(capture->live_q);
        capture->live_q = p;
        capture->live_q_head = 0;
        capture->live_q_cap = ncap;
    }
    memcpy(capture->live_q + capture->live_q_head + capture->live_q_len, data, n);
    capture->live_q_len += n;
    return true;
}

static void live_enqueue_slice(struct backmux_output_capture *capture, unsigned stream,
                               const char *buf, size_t n, off_t chunk_start) {
    if (capture->live_fd < 0 || capture->live_overflow || n == 0) return;
    live_flush_nonblock(capture);
    if (capture->live_fd < 0 || capture->live_overflow) return;
    unsigned char hdr[BACKMUX_LIVE_HDR_SIZE];
    if (capture->live_q_len + BACKMUX_LIVE_HDR_SIZE + n > LIVE_QUEUE_MAX) {
        hdr[0] = 'R';
        hdr[1] = hdr[2] = 0;
        pack_be64(hdr + 3, (uint64_t)chunk_start);
        if (!live_q_append(capture, hdr, sizeof(hdr))) {
            live_drop(capture);
            return;
        }
        capture->live_overflow = true;
        live_flush_nonblock(capture);
        return;
    }
    hdr[0] = (stream == BACKMUX_OUTPUT_STDERR) ? 'E' : 'O';
    hdr[1] = (unsigned char)((n >> 8) & 0xffu);
    hdr[2] = (unsigned char)(n & 0xffu);
    pack_be64(hdr + 3, (uint64_t)chunk_start);
    if (!live_q_append(capture, hdr, sizeof(hdr)) || !live_q_append(capture, buf, n)) {
        live_drop(capture);
        return;
    }
    live_flush_nonblock(capture);
}

static void write_output_bytes(struct backmux_output_capture *capture, unsigned stream, const char *buf, size_t n) {
    if (n == 0) return;
    off_t at = lseek(capture->log, 0, SEEK_END);
    if (at >= 0) capture->end = at;
    off_t chunk_start = capture->end;
    if (backmux_write_all(capture->log, buf, n) != 0) {
        close_fd(&capture->index);
        return;
    }
    if (capture->index >= 0 &&
        backmux_output_index_append(capture->index, (uint64_t)chunk_start, stream, (uint32_t)n) != 0)
        close_fd(&capture->index);
    capture->end = chunk_start + (off_t)n;
    for (size_t off = 0; off < n; off += 65535u) {
        size_t slice = n - off < 65535u ? n - off : 65535u;
        live_enqueue_slice(capture, stream, buf + off, slice, chunk_start + (off_t)off);
    }
}

/* Split masked output between held_stream and stream when a cross-stream chunk
 * resolves held prefix bytes: false-alarm prefix bytes stay on held_stream, and
 * a [secret:NAME] replacement that began in held_stream goes to held_stream. */
static size_t split_cross_stream(const uint8_t *prev, size_t prev_len, const uint8_t *out, size_t out_len) {
    if (out_len >= prev_len && memcmp(out, prev, prev_len) == 0) return prev_len;
    size_t k = 0;
    while (k < prev_len && k < out_len && out[k] == prev[k]) k++;
    if (k < out_len && out_len - k >= 8 && memcmp(out + k, "[secret:", 8) == 0) {
        const uint8_t *close = memchr(out + k + 8, ']', out_len - (k + 8));
        if (close) return (size_t)(close - out) + 1;
    }
    return out_len < prev_len ? out_len : prev_len;
}

static void save_output(struct backmux_output_capture *capture, unsigned stream, const char *buf, size_t n) {
    if (!capture->masker) {
        write_output_bytes(capture, stream, buf, n);
        return;
    }
    char err[128] = {0};
    if (!capture->mask_stream) {
        capture->mask_stream = bm_mask_stream_new(capture->masker, err, sizeof(err));
        if (!capture->mask_stream) return; /* fail closed: never write raw secret */
    }
    const uint8_t *p_ptr = NULL;
    size_t p_len = 0;
    bm_mask_stream_pending(capture->mask_stream, &p_ptr, &p_len);
    unsigned prev_stream = p_len > 0 ? capture->held_stream : stream;
    uint8_t *prev_copy = NULL;
    if (p_len > 0 && prev_stream != stream) {
        prev_copy = malloc(p_len);
        if (!prev_copy) return; /* fail closed */
        memcpy(prev_copy, p_ptr, p_len);
    }
    uint8_t *out = NULL;
    size_t out_len = 0;
    if (bm_mask_stream_push(capture->mask_stream, (const uint8_t *)buf, n, &out, &out_len, err, sizeof(err)) != BM_OK) {
        zero_bytes(prev_copy, p_len);
        free(prev_copy);
        return;
    }
    if (out_len > 0) {
        if (prev_copy) {
            size_t split = split_cross_stream(prev_copy, p_len, out, out_len);
            if (split > 0) write_output_bytes(capture, prev_stream, (const char *)out, split);
            if (out_len > split) write_output_bytes(capture, stream, (const char *)out + split, out_len - split);
        } else {
            write_output_bytes(capture, stream, (const char *)out, out_len);
        }
    }
    zero_bytes(prev_copy, p_len);
    free(prev_copy);
    bm_bytes_free(out, out_len);
    const uint8_t *np = NULL;
    size_t nlen = 0;
    bm_mask_stream_pending(capture->mask_stream, &np, &nlen);
    if (nlen == 0) capture->held_stream = 0;
    else if (p_len == 0 || nlen <= n) capture->held_stream = stream;
}

static void flush_output_stream(struct backmux_output_capture *capture) {
    if (!capture->mask_stream) return;
    uint8_t *out = NULL;
    size_t out_len = 0;
    char err[128] = {0};
    unsigned st = capture->held_stream ? capture->held_stream : BACKMUX_OUTPUT_STDOUT;
    if (bm_mask_stream_finish(capture->mask_stream, &out, &out_len, err, sizeof(err)) == BM_OK && out_len > 0)
        write_output_bytes(capture, st, (const char *)out, out_len);
    bm_bytes_free(out, out_len);
    bm_mask_stream_free(capture->mask_stream);
    capture->mask_stream = NULL;
    capture->held_stream = 0;
}

static void drain_ready_pipes(struct backmux_output_capture *capture) {
    for (unsigned pass = 0; pass < 64; pass++) {
        if (capture->pipe[0][0] < 0 && capture->pipe[1][0] < 0) break;
        struct pollfd r[2] = {{.fd = capture->pipe[0][0], .events = POLLIN},
                              {.fd = capture->pipe[1][0], .events = POLLIN}};
        int n = poll(r, 2, 0);
        if (n <= 0) break;
        for (int i = 0; i < 2; i++) {
            if (!r[i].revents) continue;
            char buf[16384];
            ssize_t bytes = read(r[i].fd, buf, sizeof(buf));
            if (bytes > 0) save_output(capture, BACKMUX_OUTPUT_STDOUT + (unsigned)i, buf, (size_t)bytes);
            else if (bytes == 0 || errno != EINTR) close_fd(&capture->pipe[i][0]);
        }
    }
}

/* Hand open background-child pipes to a double-forked drainer so a restart
 * supervisor can restart immediately without giving background children SIGPIPE. */
static void detach_pipe_drainer(struct backmux_output_capture *capture) {
    pid_t mid = fork();
    if (mid < 0) return;
    if (mid > 0) {
        while (waitpid(mid, NULL, 0) < 0 && errno == EINTR) continue;
        return;
    }
    pid_t leaf = fork();
    if (leaf != 0) _exit(0);
    live_drop(capture);
    signal(SIGTERM, SIG_IGN);
    signal(SIGINT, SIG_IGN);
    signal(SIGHUP, SIG_IGN);
    signal(SIGPIPE, SIG_IGN);
    while (capture->pipe[0][0] >= 0 || capture->pipe[1][0] >= 0) {
        struct pollfd pfds[2];
        nfds_t nfds = 0;
        int idx[2] = {-1, -1};
        for (int i = 0; i < 2; i++) {
            if (capture->pipe[i][0] >= 0) {
                idx[i] = (int)nfds;
                pfds[nfds++] = (struct pollfd){.fd = capture->pipe[i][0], .events = POLLIN};
            }
        }
        int n = poll(pfds, nfds, -1);
        if (n < 0 && errno == EINTR) continue;
        if (n < 0) break;
        for (int i = 0; i < 2; i++) {
            if (idx[i] < 0 || !pfds[idx[i]].revents) continue;
            char buf[16384];
            ssize_t bytes = read(capture->pipe[i][0], buf, sizeof(buf));
            if (bytes > 0) save_output(capture, BACKMUX_OUTPUT_STDOUT + (unsigned)i, buf, (size_t)bytes);
            else if (bytes == 0 || errno != EINTR) close_fd(&capture->pipe[i][0]);
        }
    }
    flush_output_stream(capture);
    backmux_output_capture_close(capture);
    _exit(0);
}

int backmux_output_capture_wait(struct backmux_output_capture *capture, pid_t child, int *status,
                              volatile sig_atomic_t *stop) {
    close_fd(&capture->pipe[0][1]);
    close_fd(&capture->pipe[1][1]);
    struct backmux_event_watch watch;
    backmux_event_watch_init(&watch);
    (void)backmux_event_watch_add_pid(&watch, child);
    bool ended = false, signaled = false, notified = false;
    for (;;) {
        if (!ended) {
            if (stop && *stop && !signaled) {
                signaled = true;
                (void)kill(child, SIGTERM);
            }
            pid_t rc = waitpid(child, status, WNOHANG);
            if (rc < 0 && errno != EINTR) {
                flush_output_stream(capture);
                backmux_event_watch_close(&watch);
                return -1;
            }
            if (rc == child) {
                ended = true;
                watch.watching_pid = false;
                drain_ready_pipes(capture);
                if (capture->pipe[0][0] < 0 && capture->pipe[1][0] < 0) flush_output_stream(capture);
                if (capture->on_child_exit && !notified) {
                    notified = true;
                    live_flush_nonblock(capture);
                    capture->on_child_exit(capture->on_child_exit_ctx, *status);
                    live_drop(capture);
                }
                if (capture->detach_on_exit && (capture->pipe[0][0] >= 0 || capture->pipe[1][0] >= 0)) {
                    detach_pipe_drainer(capture);
                    backmux_event_watch_close(&watch);
                    return 0;
                }
            }
        }
        if (capture->pipe[0][0] < 0 && capture->pipe[1][0] < 0) break;
        struct pollfd pfds[5];
        nfds_t nfds = 0;
        int p_idx[2] = {-1, -1}, live_idx = -1, pid_idx = -1, stop_idx = -1;
        for (int i = 0; i < 2; i++) {
            if (capture->pipe[i][0] >= 0) {
                p_idx[i] = (int)nfds;
                pfds[nfds++] = (struct pollfd){.fd = capture->pipe[i][0], .events = POLLIN};
            }
        }
        if (capture->live_fd >= 0 && capture->live_q_len > 0) {
            live_idx = (int)nfds;
            pfds[nfds++] = (struct pollfd){.fd = capture->live_fd, .events = POLLOUT};
        }
        int pid_wfd = !ended && watch.watching_pid ? (watch.pid_fd >= 0 ? watch.pid_fd : watch.watch_fd) : -1;
        if (pid_wfd >= 0) {
            pid_idx = (int)nfds;
            pfds[nfds++] = (struct pollfd){.fd = pid_wfd, .events = POLLIN};
        }
        if (!ended && !signaled && capture->stop_fd >= 0) {
            stop_idx = (int)nfds;
            pfds[nfds++] = (struct pollfd){.fd = capture->stop_fd, .events = POLLIN};
        }
        /* Event-driven block (-1) whenever child already exited or OS provides
         * pidfd/kqueue exit watch; 50 ms fallback only on kernels without either. */
        int timeout = (ended || pid_idx >= 0) ? -1 : 50;
        int n = poll(pfds, nfds, timeout);
        if (n < 0 && errno == EINTR) continue;
        if (n < 0) {
            flush_output_stream(capture);
            backmux_event_watch_close(&watch);
            return -1;
        }
        if (stop_idx >= 0 && pfds[stop_idx].revents) {
            char drain[16];
            while (read(capture->stop_fd, drain, sizeof(drain)) > 0) continue;
        }
        if (live_idx >= 0 && pfds[live_idx].revents) live_flush_nonblock(capture);
        for (int i = 0; i < 2; i++) {
            if (p_idx[i] < 0 || !pfds[p_idx[i]].revents) continue;
            char buf[16384];
            ssize_t bytes = read(capture->pipe[i][0], buf, sizeof(buf));
            if (bytes > 0) save_output(capture, BACKMUX_OUTPUT_STDOUT + (unsigned)i, buf, (size_t)bytes);
            else if (bytes == 0 || errno != EINTR) close_fd(&capture->pipe[i][0]);
        }
    }
    flush_output_stream(capture);
    live_flush_nonblock(capture);
    backmux_event_watch_close(&watch);
    while (!ended) {
        if (stop && *stop && !signaled) {
            signaled = true;
            (void)kill(child, SIGTERM);
        }
        pid_t rc = waitpid(child, status, 0);
        if (rc == child) break;
        if (rc < 0 && errno != EINTR) return -1;
    }
    if (capture->on_child_exit && !notified) {
        capture->on_child_exit(capture->on_child_exit_ctx, *status);
        live_drop(capture);
    }
    return 0;
}
