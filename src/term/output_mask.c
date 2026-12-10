/* Merged streaming secret masker and bounded zeroed live-output queue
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

static bool held_tags_ensure(struct backmux_output_capture *capture, size_t need) {
    if (need <= capture->held_cap) return true;
    size_t ncap = capture->held_cap ? capture->held_cap * 2 : 256u;
    while (ncap < need) ncap *= 2;
    unsigned char *p = malloc(ncap);
    if (!p) return false;
    if (capture->held_len > 0) memcpy(p, capture->held_tags, capture->held_len);
    backmux_output_zero_bytes(capture->held_tags, capture->held_cap);
    free(capture->held_tags);
    capture->held_tags = p;
    capture->held_cap = ncap;
    return true;
}

static void emit_tagged_runs(struct backmux_output_capture *capture, const uint8_t *out, size_t n,
                             const unsigned char *tags) {
    size_t i = 0;
    while (i < n) {
        size_t j = i + 1;
        while (j < n && tags[j] == tags[i]) j++;
        write_output_bytes(capture, tags[i], (const char *)out + i, j - i);
        i = j;
    }
}

static void emit_cross_stream(struct backmux_output_capture *capture, const uint8_t *prev, size_t prev_len,
                              const unsigned char *prev_tags, const uint8_t *out, size_t out_len,
                              unsigned stream) {
    if (out_len >= prev_len && memcmp(out, prev, prev_len) == 0) {
        emit_tagged_runs(capture, out, prev_len, prev_tags);
        if (out_len > prev_len) write_output_bytes(capture, stream, (const char *)out + prev_len, out_len - prev_len);
        return;
    }
    size_t k = 0;
    while (k < prev_len && k < out_len && out[k] == prev[k]) k++;
    if (k > 0) emit_tagged_runs(capture, out, k, prev_tags);
    if (k < out_len && out_len - k >= 8 && memcmp(out + k, "[secret:", 8) == 0) {
        const uint8_t *close = memchr(out + k + 8, ']', out_len - (k + 8));
        if (close) {
            size_t rep_end = (size_t)(close - out) + 1;
            unsigned start_st = k < prev_len ? prev_tags[k] : stream;
            write_output_bytes(capture, start_st, (const char *)out + k, rep_end - k);
            if (out_len > rep_end) write_output_bytes(capture, stream, (const char *)out + rep_end, out_len - rep_end);
            return;
        }
    }
    size_t rem_prev = prev_len > k ? (out_len - k < prev_len - k ? out_len - k : prev_len - k) : 0;
    if (rem_prev > 0) emit_tagged_runs(capture, out + k, rem_prev, prev_tags + k);
    if (out_len > k + rem_prev)
        write_output_bytes(capture, stream, (const char *)out + k + rem_prev, out_len - (k + rem_prev));
}

void backmux_output_save(struct backmux_output_capture *capture, unsigned stream, const char *buf, size_t n) {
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
    if (capture->held_len != p_len) capture->held_len = p_len;
    bool cross = false;
    for (size_t i = 0; i < p_len; i++) {
        if (capture->held_tags[i] != (unsigned char)stream) { cross = true; break; }
    }
    uint8_t *prev_copy = NULL;
    if (cross) {
        prev_copy = malloc(p_len);
        if (!prev_copy) return; /* fail closed */
        memcpy(prev_copy, p_ptr, p_len);
    }
    if (!held_tags_ensure(capture, p_len + n)) {
        backmux_output_zero_bytes(prev_copy, p_len);
        free(prev_copy);
        return;
    }
    memset(capture->held_tags + p_len, (int)stream, n);
    uint8_t *out = NULL;
    size_t out_len = 0;
    if (bm_mask_stream_push(capture->mask_stream, (const uint8_t *)buf, n, &out, &out_len, err, sizeof(err)) != BM_OK) {
        backmux_output_zero_bytes(prev_copy, p_len);
        free(prev_copy);
        return;
    }
    if (out_len > 0) {
        if (cross) emit_cross_stream(capture, prev_copy, p_len, capture->held_tags, out, out_len, stream);
        else write_output_bytes(capture, stream, (const char *)out, out_len);
    }
    backmux_output_zero_bytes(prev_copy, p_len);
    free(prev_copy);
    bm_bytes_free(out, out_len);
    const uint8_t *np = NULL;
    size_t nlen = 0;
    bm_mask_stream_pending(capture->mask_stream, &np, &nlen);
    size_t total = p_len + n;
    if (nlen > 0 && nlen <= total)
        memmove(capture->held_tags, capture->held_tags + (total - nlen), nlen);
    capture->held_len = nlen;
}

void backmux_output_flush_mask(struct backmux_output_capture *capture) {
    if (!capture->mask_stream) return;
    const uint8_t *p_ptr = NULL;
    size_t p_len = 0;
    bm_mask_stream_pending(capture->mask_stream, &p_ptr, &p_len);
    uint8_t *prev_copy = p_len > 0 ? malloc(p_len) : NULL;
    if (prev_copy) memcpy(prev_copy, p_ptr, p_len);
    uint8_t *out = NULL;
    size_t out_len = 0;
    char err[128] = {0};
    if (bm_mask_stream_finish(capture->mask_stream, &out, &out_len, err, sizeof(err)) == BM_OK && out_len > 0) {
        if (prev_copy && capture->held_len == p_len) {
            unsigned fallback_st = p_len > 0 ? capture->held_tags[p_len - 1] : BACKMUX_OUTPUT_STDOUT;
            emit_cross_stream(capture, prev_copy, p_len, capture->held_tags, out, out_len, fallback_st);
        } else {
            unsigned st = capture->held_len > 0 ? capture->held_tags[0] : BACKMUX_OUTPUT_STDOUT;
            write_output_bytes(capture, st, (const char *)out, out_len);
        }
    }
    backmux_output_zero_bytes(prev_copy, p_len);
    free(prev_copy);
    bm_bytes_free(out, out_len);
    bm_mask_stream_free(capture->mask_stream);
    capture->mask_stream = NULL;
    capture->held_len = 0;
}
