/* Per-pipe streaming secret masker and bounded zeroed live-output queue
 * for non-PTY pipe capture (src/term/output_capture.c). */
#include "backmux/config.h"
#include "backmux/core.h"
#include "backmux/output.h"
#include "backmux_core.h"
#include "output_internal.h"

#define LIVE_QUEUE_MAX (256u * 1024u)

static void close_fd(int *fd) {
    if (*fd >= 0) close(*fd);
    *fd = -1;
}

void backmux_output_zero_bytes(void *p, size_t n) {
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

void backmux_output_live_drop(struct backmux_output_capture *capture) {
    close_fd(&capture->live_fd);
    backmux_output_zero_bytes(capture->live_q, capture->live_q_cap);
    capture->live_q_head = capture->live_q_len = 0;
}

void backmux_output_live_flush(struct backmux_output_capture *capture) {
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
            backmux_output_live_drop(capture);
            return;
        }
    }
    if (capture->live_q_len == 0 && capture->live_overflow) backmux_output_live_drop(capture);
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
        backmux_output_zero_bytes(capture->live_q, capture->live_q_cap);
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
    backmux_output_live_flush(capture);
    if (capture->live_fd < 0 || capture->live_overflow) return;
    unsigned char hdr[BACKMUX_LIVE_HDR_SIZE];
    if (capture->live_q_len + BACKMUX_LIVE_HDR_SIZE + n > LIVE_QUEUE_MAX) {
        hdr[0] = 'R';
        hdr[1] = hdr[2] = 0;
        pack_be64(hdr + 3, (uint64_t)chunk_start);
        if (!live_q_append(capture, hdr, sizeof(hdr))) {
            backmux_output_live_drop(capture);
            return;
        }
        capture->live_overflow = true;
        backmux_output_live_flush(capture);
        return;
    }
    hdr[0] = (stream == BACKMUX_OUTPUT_STDERR) ? 'E' : 'O';
    hdr[1] = (unsigned char)((n >> 8) & 0xffu);
    hdr[2] = (unsigned char)(n & 0xffu);
    pack_be64(hdr + 3, (uint64_t)chunk_start);
    if (!live_q_append(capture, hdr, sizeof(hdr)) || !live_q_append(capture, buf, n)) {
        backmux_output_live_drop(capture);
        return;
    }
    backmux_output_live_flush(capture);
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

void backmux_output_capture_write(struct backmux_output_capture *capture, unsigned stream,
                                  const char *buf, size_t n) {
    if (!capture || capture->log < 0 || !buf || n == 0) return;
    backmux_output_save(capture, &capture->meta_mask_stream, stream, buf, n);
}

void backmux_output_save(struct backmux_output_capture *capture, struct bm_mask_stream **ms,
                         unsigned stream, const char *buf, size_t n) {
    if (!capture->masker) {
        write_output_bytes(capture, stream, buf, n);
        return;
    }
    char err[128] = {0};
    if (!*ms) {
        *ms = bm_mask_stream_new(capture->masker, err, sizeof(err));
        if (!*ms) return; /* fail closed: never write raw secret */
    }
    uint8_t *out = NULL;
    size_t out_len = 0;
    if (bm_mask_stream_push(*ms, (const uint8_t *)buf, n, &out, &out_len, err, sizeof(err)) != BM_OK)
        return;
    if (out_len > 0) write_output_bytes(capture, stream, (const char *)out, out_len);
    bm_bytes_free(out, out_len);
}

void backmux_output_flush_stream(struct backmux_output_capture *capture, struct bm_mask_stream **ms,
                                 unsigned stream) {
    if (!ms || !*ms) return;
    uint8_t *out = NULL;
    size_t out_len = 0;
    char err[128] = {0};
    if (bm_mask_stream_finish(*ms, &out, &out_len, err, sizeof(err)) == BM_OK && out_len > 0)
        write_output_bytes(capture, stream, (const char *)out, out_len);
    bm_bytes_free(out, out_len);
    bm_mask_stream_free(*ms);
    *ms = NULL;
}

void backmux_output_flush_mask(struct backmux_output_capture *capture) {
    for (int i = 0; i < 2; i++)
        backmux_output_flush_stream(capture, &capture->mask_stream[i], BACKMUX_OUTPUT_STDOUT + (unsigned)i);
    for (int i = 0; i < capture->nold_pipes; i++)
        backmux_output_flush_stream(capture, &capture->old_pipes[i].mask_stream, capture->old_pipes[i].stream);
    backmux_output_flush_stream(capture, &capture->meta_mask_stream, BACKMUX_OUTPUT_STDERR);
}
