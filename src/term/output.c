/* Store output with a byte-range index for stream and observation time. */
#include "backmux/config.h"
#include "backmux/core.h"
#include "backmux/output.h"
#include "backmux/platform.h"
#include "backmux/term.h"
#include "backmux_core.h"
#include "th.h"

#define COMPRESSED_FLAG UINT32_C(0x80000000)
#define COMPRESSED_CAP (BACKMUX_OUTPUT_BLOCK_SIZE + 256u)
#define LIVE_QUEUE_MAX (256u * 1024u)

static uint64_t unpack(const unsigned char *bytes, size_t count) {
    uint64_t value = 0;
    for (size_t i = 0; i < count; i++) value |= (uint64_t)bytes[i] << (8 * i);
    return value;
}

static void pack(unsigned char *bytes, size_t count, uint64_t value) {
    for (size_t i = 0; i < count; i++) bytes[i] = (unsigned char)(value >> (8 * i));
}

bool backmux_output_event_decode(const unsigned char bytes[BACKMUX_OUTPUT_EVENT_SIZE],
                              struct backmux_output_event *event) {
    event->offset = unpack(bytes, 8);
    event->time_ns = unpack(bytes + 8, 8);
    event->length = (uint32_t)unpack(bytes + 16, 4);
    uint32_t stream = (uint32_t)unpack(bytes + 20, 4);
    event->compressed = (stream & COMPRESSED_FLAG) != 0;
    event->stream = stream & ~COMPRESSED_FLAG;
    return event->offset <= (uint64_t)INT64_MAX - event->length && event->length > 0 &&
           event->stream >= BACKMUX_OUTPUT_STDOUT && event->stream <= BACKMUX_OUTPUT_TERMINAL &&
           (!event->compressed || event->length <= COMPRESSED_CAP);
}

int backmux_output_index_path(const char *log, char *out, size_t n) {
    size_t len = strlen(log);
    if (len < 4 || strcmp(log + len - 4, ".log") ||
        backmux_checked_snprintf(out, n, "%.*s.output", (int)(len - 4), log) != 0) {
        errno = EINVAL;
        return -1;
    }
    return 0;
}

int backmux_output_index_open(const char *log, bool write) {
    char path[BACKMUX_PATH_MAX];
    if (backmux_output_index_path(log, path, sizeof(path)) != 0) return -1;
    if (!write) return backmux_open_owned_file_no_symlink(path, NULL);
    int fd = backmux_open_append_no_symlink(path);
    if (fd < 0) return -1;
    struct stat st;
    if (fstat(fd, &st) == 0 && S_ISREG(st.st_mode) &&
        (!(st.st_size % BACKMUX_OUTPUT_EVENT_SIZE) ||
         ftruncate(fd, st.st_size - st.st_size % BACKMUX_OUTPUT_EVENT_SIZE) == 0))
        return fd;
    int error = errno ? errno : EINVAL;
    close(fd);
    errno = error;
    return -1;
}

int backmux_output_index_append(int fd, uint64_t offset, uint32_t stream, uint32_t length) {
    struct timespec now;
    uint64_t time = clock_gettime(CLOCK_REALTIME, &now) == 0 ?
                    (uint64_t)now.tv_sec * UINT64_C(1000000000) + (uint64_t)now.tv_nsec : 0;
    unsigned char bytes[BACKMUX_OUTPUT_EVENT_SIZE];
    pack(bytes, 8, offset);
    pack(bytes + 8, 8, time);
    pack(bytes + 16, 4, length);
    pack(bytes + 20, 4, stream);
    return backmux_write_all(fd, bytes, sizeof(bytes));
}

int backmux_output_index_for_writer(const char *path, int log) {
    int fd = backmux_output_index_open(path, true);
    if (fd < 0) return -1;
    struct stat owner, index;
    if (fstat(log, &owner) == 0 && fstat(fd, &index) == 0 &&
        (owner.st_uid == index.st_uid || fchown(fd, owner.st_uid, owner.st_gid) == 0))
        return fd;
    int error = errno;
    close(fd);
    errno = error;
    return -1;
}

/* The broker holds a shared index lock while it publishes output. A new
 * launch can trim an unpublished suffix once no broker holds that lock. */
off_t backmux_output_resume(const char *path, int log, off_t compressed_from) {
    if (compressed_from < 0) return lseek(log, 0, SEEK_END);
    int index = backmux_output_index_open(path, false);
    if (index < 0) return lseek(log, 0, SEEK_END);
    bool locked = flock(index, LOCK_EX | LOCK_NB) == 0;
    off_t end = lseek(log, 0, SEEK_END);
    struct stat st;
    if (locked && end > compressed_from && fstat(index, &st) == 0) {
        off_t complete = st.st_size - st.st_size % BACKMUX_OUTPUT_EVENT_SIZE;
        off_t published = compressed_from;
        if (complete > 0) {
            unsigned char bytes[BACKMUX_OUTPUT_EVENT_SIZE];
            struct backmux_output_event last;
            if (pread(index, bytes, sizeof(bytes), complete - sizeof(bytes)) != (ssize_t)sizeof(bytes) ||
                !backmux_output_event_decode(bytes, &last)) published = end;
            else if ((off_t)(last.offset + last.length) > published)
                published = (off_t)(last.offset + last.length);
        }
        if (published < end && ftruncate(log, published) == 0) end = published;
    }
    close(index);
    return end;
}

int backmux_output_write_compressed(int log, int index, uint64_t *offset, uint32_t stream, const char *bytes, size_t size) {
    char packed[COMPRESSED_CAP];
    size_t len = 0;
    if (!size || size > BACKMUX_OUTPUT_BLOCK_SIZE || *offset > (uint64_t)INT64_MAX - sizeof(packed) ||
        th_compress_output(bytes, size, packed, sizeof(packed), &len) != TH_OK) {
        errno = EIO;
        return -1;
    }
    off_t index_end = lseek(index, 0, SEEK_END);
    if (index_end < 0) return -1;
    if (backmux_write_all(log, packed, len) != 0 ||
        backmux_output_index_append(index, *offset, stream | COMPRESSED_FLAG, (uint32_t)len) != 0) {
        int error = errno;
        if (ftruncate(log, (off_t)*offset) != 0) *offset = UINT64_MAX;
        if (ftruncate(index, index_end) != 0) *offset = UINT64_MAX;
        errno = error;
        return -1;
    }
    *offset += len;
    return 0;
}

int backmux_output_read_compressed(int fd, const struct backmux_output_event *event, char bytes[BACKMUX_OUTPUT_BLOCK_SIZE], size_t *size) {
    char packed[COMPRESSED_CAP];
    if (!event->compressed || !event->length || event->length > sizeof(packed)) {
        errno = EINVAL;
        return -1;
    }
    size_t have = 0;
    while (have < event->length) {
        ssize_t n = pread(fd, packed + have, event->length - have, (off_t)(event->offset + have));
        if (n < 0 && errno == EINTR) continue;
        if (n < 0) return -1;
        if (n == 0) { errno = EIO; return -1; }
        have += (size_t)n;
    }
    if (th_decompress_output(packed, have, bytes, BACKMUX_OUTPUT_BLOCK_SIZE, size) == TH_OK && *size) return 0;
    errno = EINVAL;
    return -1;
}

static void close_fd(int *fd) {
    if (*fd >= 0) close(*fd);
    *fd = -1;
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
    free(capture->live_q);
    capture->live_q = NULL;
    capture->live_q_head = capture->live_q_len = capture->live_q_cap = 0;
    capture->masker = NULL;
    capture->live_fd = -1;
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

void backmux_output_capture_set_on_exit(struct backmux_output_capture *capture,
                                        void (*cb)(void *ctx, int status), void *ctx) {
    if (!capture) return;
    capture->on_child_exit = cb;
    capture->on_child_exit_ctx = ctx;
}

int backmux_output_capture_open(struct backmux_output_capture *capture, const char *path) {
    *capture = (struct backmux_output_capture){.log = -1, .index = -1, .pipe = {{-1, -1}, {-1, -1}}, .live_fd = -1};
    capture->log = backmux_open_append_no_symlink(path);
    if (capture->log < 0) goto fail;
    capture->index = backmux_output_index_for_writer(path, capture->log);
    if (capture->index < 0) goto fail;
    struct stat log, idx;
    if (fstat(capture->log, &log) != 0 || fstat(capture->index, &idx) != 0) goto fail;
    capture->end = log.st_size;
    capture->index_end = idx.st_size;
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

static void write_output_bytes(struct backmux_output_capture *capture, unsigned stream, const char *buf, size_t n) {
    if (n == 0) return;
    if (backmux_write_all(capture->log, buf, n) != 0) {
        close_fd(&capture->index);
        return;
    }
    if (capture->index >= 0) {
        if (backmux_output_index_append(capture->index, (uint64_t)capture->end, stream, (uint32_t)n) == 0)
            capture->index_end += BACKMUX_OUTPUT_EVENT_SIZE;
        else
            close_fd(&capture->index);
    }
    capture->end += (off_t)n;
}

static void pack_be64(unsigned char *p, uint64_t v) {
    for (int i = 7; i >= 0; i--) {
        p[i] = (unsigned char)(v & 0xffu);
        v >>= 8;
    }
}

static void live_drop(struct backmux_output_capture *capture) {
    capture->live_fd = -1;
    capture->live_q_head = capture->live_q_len = 0;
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
    if (capture->live_q_len == 0 && capture->live_overflow) capture->live_fd = -1;
}

static bool live_q_append(struct backmux_output_capture *capture, const void *data, size_t n) {
    if (capture->live_q_head > 0 && capture->live_q_head + capture->live_q_len + n > capture->live_q_cap) {
        memmove(capture->live_q, capture->live_q + capture->live_q_head, capture->live_q_len);
        capture->live_q_head = 0;
    }
    if (capture->live_q_head + capture->live_q_len + n > capture->live_q_cap) {
        size_t ncap = capture->live_q_cap ? capture->live_q_cap * 2 : 32768u;
        while (ncap < capture->live_q_head + capture->live_q_len + n) ncap *= 2;
        unsigned char *p = realloc(capture->live_q, ncap);
        if (!p) return false;
        capture->live_q = p;
        capture->live_q_cap = ncap;
    }
    memcpy(capture->live_q + capture->live_q_head + capture->live_q_len, data, n);
    capture->live_q_len += n;
    return true;
}

static void live_enqueue(struct backmux_output_capture *capture, unsigned stream, const char *buf, size_t n,
                         off_t log_before, off_t idx_before) {
    if (capture->live_fd < 0 || capture->live_overflow || n == 0) return;
    live_flush_nonblock(capture);
    if (capture->live_fd < 0 || capture->live_overflow) return;
    unsigned char hdr[BACKMUX_LIVE_HDR_SIZE];
    if (capture->live_q_len + BACKMUX_LIVE_HDR_SIZE + n > LIVE_QUEUE_MAX) {
        hdr[0] = 'R';
        hdr[1] = hdr[2] = 0;
        pack_be64(hdr + 3, (uint64_t)log_before);
        pack_be64(hdr + 11, (uint64_t)idx_before);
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
    pack_be64(hdr + 3, (uint64_t)capture->end);
    pack_be64(hdr + 11, (uint64_t)capture->index_end);
    if (!live_q_append(capture, hdr, sizeof(hdr)) || !live_q_append(capture, buf, n)) {
        live_drop(capture);
        return;
    }
    live_flush_nonblock(capture);
}

static void save_output(struct backmux_output_capture *capture, unsigned stream, const char *buf, size_t n) {
    off_t log_before = capture->end;
    off_t idx_before = capture->index_end;
    if (!capture->masker) {
        write_output_bytes(capture, stream, buf, n);
        live_enqueue(capture, stream, buf, n, log_before, idx_before);
        return;
    }
    char err[128] = {0};
    if (!capture->mask_stream) {
        capture->mask_stream = bm_mask_stream_new(capture->masker, err, sizeof(err));
        if (!capture->mask_stream) return; /* fail closed: never write raw secret */
    }
    capture->mask_last_stream = stream;
    uint8_t *out = NULL;
    size_t out_len = 0;
    if (bm_mask_stream_push(capture->mask_stream, (const uint8_t *)buf, n, &out, &out_len, err, sizeof(err)) != BM_OK)
        return;
    if (out_len > 0) write_output_bytes(capture, stream, (const char *)out, out_len);
    bm_bytes_free(out, out_len);
    live_enqueue(capture, stream, buf, n, log_before, idx_before);
}

static void flush_output_stream(struct backmux_output_capture *capture) {
    if (!capture->mask_stream) return;
    uint8_t *out = NULL;
    size_t out_len = 0;
    char err[128] = {0};
    unsigned st = capture->mask_last_stream ? capture->mask_last_stream : BACKMUX_OUTPUT_STDOUT;
    if (bm_mask_stream_finish(capture->mask_stream, &out, &out_len, err, sizeof(err)) == BM_OK && out_len > 0)
        write_output_bytes(capture, st, (const char *)out, out_len);
    bm_bytes_free(out, out_len);
    bm_mask_stream_free(capture->mask_stream);
    capture->mask_stream = NULL;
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
                    capture->on_child_exit(capture->on_child_exit_ctx, *status);
                    live_drop(capture);
                }
            }
        }
        if (capture->pipe[0][0] < 0 && capture->pipe[1][0] < 0) break;
        struct pollfd pfds[4];
        nfds_t nfds = 0;
        int p_idx[2] = {-1, -1}, live_idx = -1, pid_idx = -1;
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
        /* Event-driven block (-1) whenever child already exited or OS provides
         * pidfd/kqueue exit watch; 50 ms fallback only on kernels without either. */
        int timeout = (ended || pid_idx >= 0) ? -1 : 50;
        int n = poll(pfds, nfds, timeout);
        if (n < 0 && errno == EINTR) continue;
        if (n < 0) {
            backmux_event_watch_close(&watch);
            return -1;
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
