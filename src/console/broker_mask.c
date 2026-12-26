/* console/broker_mask.c - write-time secret masking for broker log blocks,
 * persisted screen snapshots (.screen/.altscreen), and .msgs history. */
#include "backmux/config.h"
#include "backmux/app.h"
#include "backmux/console_internal.h"
#include "backmux/app_pipe.h"
#include "backmux/output.h"
#include "backmux/core.h"
#include "backmux/screen.h"
#include "backmux_ffi.h"

static void log_failed(struct backmux_log_capture *capture) {
    if (capture->failed) return;
    capture->failed = true;
    (void)backmux_capture_gap(capture->path, ".log", capture->offset);
}

static void write_compressed_chunked(int logfd, int output_index, struct backmux_log_capture *capture,
                                     unsigned channel, const uint8_t *data, size_t len) {
    for (size_t off = 0; off < len && !capture->failed; off += BACKMUX_OUTPUT_BLOCK_SIZE) {
        size_t chunk = len - off;
        if (chunk > BACKMUX_OUTPUT_BLOCK_SIZE) chunk = BACKMUX_OUTPUT_BLOCK_SIZE;
        uint64_t next = capture->offset;
        if (backmux_output_write_compressed(logfd, output_index, &next, channel, (const char *)data + off, chunk))
            log_failed(capture);
        else capture->offset = next;
    }
}

void backmux_broker_log_write(int logfd, int output_index, struct backmux_log_capture *capture,
                              struct bm_masker *masker, struct bm_mask_stream **stream,
                              unsigned channel, const char *buf, size_t len) {
    if (len == 0 || capture->failed) return;
    if (!masker) {
        if (capture->tap && channel == BACKMUX_OUTPUT_TERMINAL)
            bm_broker_tap_push_output(capture->tap, (const uint8_t *)buf, len);
        write_compressed_chunked(logfd, output_index, capture, channel, (const uint8_t *)buf, len);
        return;
    }
    char err[128] = {0};
    if (!*stream) {
        *stream = bm_mask_stream_new(masker, err, sizeof(err));
        if (!*stream) { log_failed(capture); return; }
    }
    uint8_t *out = NULL;
    size_t out_len = 0;
    if (bm_mask_stream_push(*stream, (const uint8_t *)buf, len, &out, &out_len, err, sizeof(err)) != BM_OK)
        log_failed(capture);
    else if (out_len > 0) {
        if (capture->tap && channel == BACKMUX_OUTPUT_TERMINAL)
            bm_broker_tap_push_output(capture->tap, out, out_len);
        write_compressed_chunked(logfd, output_index, capture, channel, out, out_len);
    }
    bm_bytes_free(out, out_len);
}

void backmux_broker_log_flush(int logfd, int output_index, struct backmux_log_capture *capture,
                              struct bm_mask_stream **stream, unsigned channel) {
    if (!stream || !*stream) return;
    uint8_t *out = NULL;
    size_t out_len = 0;
    char err[128] = {0};
    if (bm_mask_stream_finish(*stream, &out, &out_len, err, sizeof(err)) != BM_OK)
        log_failed(capture);
    else if (out_len > 0) {
        if (capture->tap && channel == BACKMUX_OUTPUT_TERMINAL)
            bm_broker_tap_push_output(capture->tap, out, out_len);
        write_compressed_chunked(logfd, output_index, capture, channel, out, out_len);
    }
    bm_bytes_free(out, out_len);
    bm_mask_stream_free(*stream);
    *stream = NULL;
}

void backmux_broker_log_flush_all(int logfd, int output_index, struct backmux_log_capture *capture,
                                  struct bm_mask_stream *streams[2], bool pty) {
    backmux_broker_log_flush(logfd, output_index, capture, &streams[0],
                             pty ? BACKMUX_OUTPUT_TERMINAL : BACKMUX_OUTPUT_STDOUT);
    backmux_broker_log_flush(logfd, output_index, capture, &streams[1], BACKMUX_OUTPUT_STDERR);
}

int backmux_broker_replay_pending(int output, bool split_output,
                                  struct bm_mask_stream *const streams[2], bool pty) {
    const unsigned ch[2] = {pty ? BACKMUX_OUTPUT_TERMINAL : BACKMUX_OUTPUT_STDOUT, BACKMUX_OUTPUT_STDERR};
    for (int i = 0; i < 2; i++) {
        if (!streams[i]) continue;
        const uint8_t *ptr = NULL;
        size_t len = 0;
        bm_mask_stream_pending(streams[i], &ptr, &len);
        if (ptr && len > 0 &&
            backmux_console_emit_output(output, split_output, ch[i], (const char *)ptr, len) != 0)
            return -1;
    }
    return 0;
}

/* In-place cell-for-cell masking for one soft-wrapped logical row group:
 * maps UTF-8 byte offsets of the joined text back to cell indices and replaces
 * ONLY cells covered by a matched secret with '*', preserving every cell's
 * attributes/colors and leaving wide chars, combining marks, and other cells
 * untouched. Returns -1 on allocation or masker error (fail closed). */
static int mask_snapshot_group(struct backmux_snapshot *snap, struct bm_masker *masker,
                               size_t r_start, size_t r_end) {
    size_t cols = snap->cols;
    size_t total_cells = (size_t)snap->rows * cols;
    size_t group_cells = (r_end - r_start + 1) * cols;
    size_t cap = group_cells * BACKMUX_CELL_UTF8 + 1;
    char *line = malloc(cap);
    size_t *byte_to_cell = malloc(cap * sizeof(*byte_to_cell));
    if (!line || !byte_to_cell) {
        free(line);
        free(byte_to_cell);
        return -1;
    }
    size_t len = 0;
    size_t last_nonblank = 0;
    for (size_t r = r_start; r <= r_end; r++) {
        for (size_t c = 0; c < cols; c++) {
            size_t ci = r * cols + c;
            const struct backmux_cell *cell = &snap->cells[ci];
            if (cell->width == 0) continue;
            if (cell->ch == 0) {
                byte_to_cell[len] = ci;
                line[len++] = ' ';
                continue;
            }
            char utf8[BACKMUX_CELL_UTF8];
            size_t n = backmux_cell_utf8(cell, utf8);
            for (size_t k = 0; k < n; k++) {
                byte_to_cell[len] = ci;
                line[len++] = utf8[k];
            }
            if (n > 0) last_nonblank = len;
        }
    }
    len = last_nonblank;
    if (len == 0) {
        free(line);
        free(byte_to_cell);
        return 0;
    }
    size_t *ranges = NULL;
    size_t npairs = 0;
    char err[128] = {0};
    if (bm_masker_match_ranges(masker, (const uint8_t *)line, len, &ranges, &npairs, err, sizeof(err)) != BM_OK) {
        free(line);
        free(byte_to_cell);
        return -1;
    }
    for (size_t p = 0; p < npairs; p++) {
        size_t start = ranges[2 * p];
        size_t end = ranges[2 * p + 1];
        for (size_t b = start; b < end && b < len; b++) {
            size_t ci = byte_to_cell[b];
            struct backmux_cell *cell = &snap->cells[ci];
            if (cell->width == 2 && ci + 1 < total_cells && snap->cells[ci + 1].width == 0) {
                snap->cells[ci + 1].ch = '*';
                snap->cells[ci + 1].marks = 0;
                snap->cells[ci + 1].width = 1;
            }
            cell->ch = '*';
            cell->marks = 0;
            cell->width = 1;
        }
    }
    bm_ranges_free(ranges, npairs);
    free(line);
    free(byte_to_cell);
    return 0;
}

static int mask_snapshot_title(struct backmux_snapshot *snap, struct bm_masker *masker) {
    size_t title_len = strnlen(snap->title, sizeof(snap->title) - 1);
    if (title_len == 0) return 0;
    uint8_t *out = NULL;
    size_t out_len = 0;
    char err[128] = {0};
    if (title_len == sizeof(snap->title) - 1) {
        /* Title hit the 255-byte cap and may have been cut mid-secret: use
         * MaskStream::push without finish so any trailing partial secret prefix
         * is stripped instead of persisted unmasked. */
        bm_mask_stream_t *s = bm_mask_stream_new(masker, err, sizeof(err));
        if (!s) return -1;
        int rc = bm_mask_stream_push(s, (const uint8_t *)snap->title, title_len, &out, &out_len, err, sizeof(err));
        bm_mask_stream_free(s);
        if (rc != BM_OK) return -1;
    } else if (bm_masker_apply(masker, (const uint8_t *)snap->title, title_len, &out, &out_len, err, sizeof(err)) != BM_OK) {
        return -1;
    }
    size_t copy = out_len < sizeof(snap->title) - 1 ? out_len : sizeof(snap->title) - 1;
    memcpy(snap->title, out, copy);
    snap->title[copy] = '\0';
    bm_bytes_free(out, out_len);
    return 0;
}

int backmux_mask_snapshot(struct backmux_snapshot *snap, struct bm_masker *masker) {
    if (!snap || !masker) return 0;
    if (mask_snapshot_title(snap, masker) != 0) return -1;
    if (!snap->cells || snap->rows == 0 || snap->cols == 0) return 0;
    size_t r = 0;
    while (r < snap->rows) {
        size_t r_end = r;
        while (r_end + 1 < snap->rows &&
               (snap->cells[(r_end + 1) * snap->cols].flags & BACKMUX_CELL_WRAPPED) != 0)
            r_end++;
        if (mask_snapshot_group(snap, masker, r, r_end) != 0) return -1;
        r = r_end + 1;
    }
    return 0;
}

int backmux_broker_serialize_snapshot(struct backmux_snapshot *snap, struct bm_masker *masker,
                                      unsigned char **blob, size_t *len) {
    if (masker && backmux_mask_snapshot(snap, masker) != 0) {
        backmux_snapshot_free(snap);
        return -1;
    }
    int rc = backmux_snapshot_serialize(snap, blob, len);
    backmux_snapshot_free(snap);
    return rc;
}

char *backmux_broker_format_msg_line(struct bm_masker *masker, const char *id, bool from_call,
                                     const char *label, const char *text, size_t len, size_t *out_len) {
    char head[ALIAS_MAX_LEN + ID_STR_LEN + 64];
    int hn = snprintf(head, sizeof(head), "%s %lld %d %s ", id, (long long)time(NULL), from_call ? 1 : 0,
                      label && *label ? label : "-");
    if (hn < 0 || (size_t)hn >= sizeof(head)) return NULL;
    uint8_t *masked = NULL;
    size_t mlen = 0;
    if (masker && len > 0) {
        char err[128] = {0};
        if (bm_masker_apply(masker, (const uint8_t *)text, len, &masked, &mlen, err, sizeof(err)) != BM_OK)
            return NULL; /* fail closed: never persist raw unmasked message */
        text = (const char *)masked;
        len = mlen;
    }
    char *line = malloc((size_t)hn + 2 * len + 2);
    if (!line) {
        bm_bytes_free(masked, mlen);
        return NULL;
    }
    memcpy(line, head, (size_t)hn);
    static const char hx[] = "0123456789abcdef";
    size_t o = (size_t)hn;
    for (size_t i = 0; i < len; i++) {
        line[o++] = hx[(unsigned char)text[i] >> 4];
        line[o++] = hx[(unsigned char)text[i] & 15];
    }
    line[o++] = '\n';
    bm_bytes_free(masked, mlen);
    *out_len = o;
    return line;
}

int backmux_broker_child_clear_masker(void *ctx) {
    struct bm_masker **mp = ctx;
    if (mp && *mp) {
        bm_masker_free(*mp);
        *mp = NULL;
    }
    return 0;
}

void backmux_broker_unset_secret_env(const struct backmux_console_options *options) {
    if (!options || !options->secret_specs || options->secret_spec_count <= 0) return;
    for (int i = 0; i < options->secret_spec_count; i++) {
        const char *spec = options->secret_specs[i];
        const char *eq = spec ? strchr(spec, '=') : NULL;
        if (!eq || eq == spec || (size_t)(eq - spec) >= 256) continue;
        char key[256];
        memcpy(key, spec, (size_t)(eq - spec));
        key[eq - spec] = '\0';
        (void)unsetenv(key);
    }
}

void backmux_broker_mask_cleanup(struct bm_masker **masker, struct bm_mask_stream *streams[2]) {
    for (int i = 0; i < 2; i++) {
        if (streams && streams[i]) {
            bm_mask_stream_free(streams[i]);
            streams[i] = NULL;
        }
    }
    if (masker && *masker) {
        bm_masker_free(*masker);
        *masker = NULL;
    }
}

/* A program on pipes writes bare "\n": a PTY would have turned it into
 * "\r\n" (onlcr), so the headless screen gets the same - its lines then read
 * as they do on a terminal, and screenshot and wait work for it too. */
static void feed_pipe_screen(void *ctx, const char *buf, size_t n) {
    struct backmux_screen *screen = ctx;
    size_t from = 0;
    for (size_t i = 0; i < n; i++) {
        if (buf[i] != '\n') continue;
        if (i > from) backmux_screen_feed(screen, buf + from, i - from);
        backmux_screen_feed(screen, "\r\n", 2);
        from = i + 1;
    }
    if (from < n) backmux_screen_feed(screen, buf + from, n - from);
}

void backmux_broker_feed_screen(struct backmux_screen *screen, bool pty, const char *buf, size_t n) {
    if (pty) backmux_screen_feed(screen, buf, n);
    else feed_pipe_screen(screen, buf, n);
}

struct pipe_emit_ctx {
    struct backmux_screen *screen;
    struct bm_broker_tap *tap;
    struct bm_masker *masker;
};

static void feed_pipe_tap(struct bm_broker_tap *tap, struct bm_masker *masker,
                          const char *buf, size_t n) {
    if (!tap || n == 0) return;
    const uint8_t *src = (const uint8_t *)buf;
    size_t src_len = n;
    uint8_t *masked = NULL;
    size_t masked_len = 0;
    if (masker) {
        char err[128] = {0};
        if (bm_masker_apply(masker, src, src_len, &masked, &masked_len, err, sizeof(err)) != BM_OK)
            return; /* fail closed: never record unmasked pipe line */
        src = masked;
        src_len = masked_len;
    }
    size_t from = 0;
    for (size_t i = 0; i < src_len; i++) {
        if (src[i] != '\n') continue;
        if (i > from) bm_broker_tap_push_output(tap, src + from, i - from);
        bm_broker_tap_push_output(tap, (const uint8_t *)"\r\n", 2);
        from = i + 1;
    }
    if (from < src_len) bm_broker_tap_push_output(tap, src + from, src_len - from);
    bm_bytes_free(masked, masked_len);
}

static void pipe_emit_cb(void *ctx, unsigned ch, const uint8_t *d, size_t n) {
    struct pipe_emit_ctx *p = ctx;
    (void)ch;
    feed_pipe_screen(p->screen, (const char *)d, n);
    feed_pipe_tap(p->tap, p->masker, (const char *)d, n);
}

void backmux_broker_pipe_push(struct bm_pipe_lines **pl, struct backmux_screen *screen,
                              struct bm_broker_tap *tap, struct bm_masker *masker,
                              unsigned channel, const char *buf, size_t n) {
    if (!*pl) *pl = bm_pipe_lines_new();
    struct pipe_emit_ctx ctx = {.screen = screen, .tap = tap, .masker = masker};
    bm_pipe_lines_push(*pl, channel, (const uint8_t *)buf, n, pipe_emit_cb, &ctx);
}

void backmux_broker_pipe_flush(struct bm_pipe_lines *pl, struct backmux_screen *screen,
                               struct bm_broker_tap *tap, struct bm_masker *masker,
                               unsigned channel) {
    if (!pl) return;
    struct pipe_emit_ctx ctx = {.screen = screen, .tap = tap, .masker = masker};
    bm_pipe_lines_flush(pl, channel, pipe_emit_cb, &ctx);
}

void backmux_broker_pipe_close(struct bm_pipe_lines **pl, struct backmux_screen *screen,
                               struct bm_broker_tap *tap, struct bm_masker *masker) {
    if (!*pl) return;
    struct pipe_emit_ctx ctx = {.screen = screen, .tap = tap, .masker = masker};
    bm_pipe_lines_flush_all(*pl, pipe_emit_cb, &ctx);
    bm_pipe_lines_free(*pl);
    *pl = NULL;
}

struct pipe_pending_ctx {
    struct bm_masker *masker;
    char *buf;
    size_t len;
    size_t cap;
    bool failed;
};

static void pipe_pending_cb(void *ctx, unsigned channel, const uint8_t *d, size_t n) {
    struct pipe_pending_ctx *p = ctx;
    (void)channel;
    if (p->failed || n == 0) {
        return;
    }
    const uint8_t *src = d;
    size_t src_len = n;
    uint8_t *masked = NULL;
    size_t masked_len = 0;
    if (p->masker) {
        char err[128] = {0};
        struct bm_mask_stream *s = bm_mask_stream_new(p->masker, err, sizeof(err));
        if (!s) {
            p->failed = true;
            return;
        }
        int rc = bm_mask_stream_push(s, d, n, &masked, &masked_len, err, sizeof(err));
        bm_mask_stream_free(s);
        if (rc != BM_OK) {
            bm_bytes_free(masked, masked_len);
            p->failed = true;
            return;
        }
        src = masked;
        src_len = masked_len;
    }
    if (src_len > 0) {
        size_t need = p->len + src_len + 2;
        if (need > p->cap) {
            size_t next_cap = p->cap ? p->cap * 2 : 256;
            while (next_cap < need) {
                next_cap *= 2;
            }
            char *next = realloc(p->buf, next_cap);
            if (!next) {
                bm_bytes_free(masked, masked_len);
                p->failed = true;
                return;
            }
            p->buf = next;
            p->cap = next_cap;
        }
        memcpy(p->buf + p->len, src, src_len);
        p->len += src_len;
        p->buf[p->len++] = '\n';
        p->buf[p->len] = '\0';
    }
    bm_bytes_free(masked, masked_len);
}

char *backmux_broker_pipe_pending_text(const struct bm_pipe_lines *pl, struct bm_masker *masker) {
    if (!pl) {
        return NULL;
    }
    struct pipe_pending_ctx ctx = {.masker = masker, .buf = NULL, .len = 0, .cap = 0, .failed = false};
    bm_pipe_lines_peek(pl, pipe_pending_cb, &ctx);
    if (ctx.failed || ctx.len == 0) {
        free(ctx.buf);
        return NULL;
    }
    return ctx.buf;
}
