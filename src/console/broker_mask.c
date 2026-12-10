/* console/broker_mask.c - write-time secret masking for broker log blocks,
 * persisted screen snapshots (.screen/.altscreen), and .msgs history. */
#include "backmux/config.h"
#include "backmux/console_internal.h"
#include "backmux/output.h"
#include "backmux/screen.h"
#include "backmux_core.h"

static void write_compressed_chunked(int logfd, int output_index, uint64_t *log_offset,
                                     unsigned channel, const uint8_t *data, size_t len) {
    for (size_t off = 0; off < len; off += BACKMUX_OUTPUT_BLOCK_SIZE) {
        size_t chunk = len - off;
        if (chunk > BACKMUX_OUTPUT_BLOCK_SIZE) chunk = BACKMUX_OUTPUT_BLOCK_SIZE;
        (void)backmux_output_write_compressed(logfd, output_index, log_offset, channel,
                                              (const char *)data + off, chunk);
    }
}

void backmux_broker_log_write(int logfd, int output_index, uint64_t *log_offset,
                              struct bm_masker *masker, struct bm_mask_stream **stream,
                              unsigned channel, const char *buf, size_t len) {
    if (len == 0) return;
    if (!masker) {
        (void)backmux_output_write_compressed(logfd, output_index, log_offset, channel, buf, len);
        return;
    }
    char err[128] = {0};
    if (!*stream) {
        *stream = bm_mask_stream_new(masker, err, sizeof(err));
        if (!*stream) return; /* fail closed: never write raw secret */
    }
    uint8_t *out = NULL;
    size_t out_len = 0;
    if (bm_mask_stream_push(*stream, (const uint8_t *)buf, len, &out, &out_len, err, sizeof(err)) != BM_OK)
        return;
    if (out_len > 0) write_compressed_chunked(logfd, output_index, log_offset, channel, out, out_len);
    bm_bytes_free(out, out_len);
}

void backmux_broker_log_flush(int logfd, int output_index, uint64_t *log_offset,
                              struct bm_mask_stream **stream, unsigned channel) {
    if (!stream || !*stream) return;
    uint8_t *out = NULL;
    size_t out_len = 0;
    char err[128] = {0};
    if (bm_mask_stream_finish(*stream, &out, &out_len, err, sizeof(err)) == BM_OK && out_len > 0)
        write_compressed_chunked(logfd, output_index, log_offset, channel, out, out_len);
    bm_bytes_free(out, out_len);
    bm_mask_stream_free(*stream);
    *stream = NULL;
}

void backmux_broker_log_flush_all(int logfd, int output_index, uint64_t *log_offset,
                                  struct bm_mask_stream *streams[2], bool pty) {
    backmux_broker_log_flush(logfd, output_index, log_offset, &streams[0],
                             pty ? BACKMUX_OUTPUT_TERMINAL : BACKMUX_OUTPUT_STDOUT);
    backmux_broker_log_flush(logfd, output_index, log_offset, &streams[1], BACKMUX_OUTPUT_STDERR);
}

static size_t decode_utf8_cp(const uint8_t *s, size_t len, uint32_t *cp) {
    if (len == 0) return 0;
    uint8_t b0 = s[0];
    if (b0 < 0x80) {
        *cp = b0;
        return 1;
    }
    if ((b0 & 0xe0) == 0xc0 && len >= 2 && (s[1] & 0xc0) == 0x80) {
        *cp = ((uint32_t)(b0 & 0x1f) << 6) | (uint32_t)(s[1] & 0x3f);
        return 2;
    }
    if ((b0 & 0xf0) == 0xe0 && len >= 3 && (s[1] & 0xc0) == 0x80 && (s[2] & 0xc0) == 0x80) {
        *cp = ((uint32_t)(b0 & 0x0f) << 12) | ((uint32_t)(s[1] & 0x3f) << 6) | (uint32_t)(s[2] & 0x3f);
        return 3;
    }
    if ((b0 & 0xf8) == 0xf0 && len >= 4 && (s[1] & 0xc0) == 0x80 && (s[2] & 0xc0) == 0x80 &&
        (s[3] & 0xc0) == 0x80) {
        *cp = ((uint32_t)(b0 & 0x07) << 18) | ((uint32_t)(s[1] & 0x3f) << 12) |
              ((uint32_t)(s[2] & 0x3f) << 6) | (uint32_t)(s[3] & 0x3f);
        return 4;
    }
    *cp = 0xfffd;
    return 1;
}

static void mask_snapshot_group(struct backmux_snapshot *snap, struct bm_masker *masker,
                                size_t r_start, size_t r_end) {
    size_t cols = snap->cols;
    size_t group_cells = (r_end - r_start + 1) * cols;
    size_t cap = group_cells * BACKMUX_CELL_UTF8 + 1;
    char *line = malloc(cap);
    if (!line) return;
    size_t len = 0;
    size_t last_nonblank = 0;
    for (size_t r = r_start; r <= r_end; r++) {
        for (size_t c = 0; c < cols; c++) {
            const struct backmux_cell *cell = &snap->cells[r * cols + c];
            if (cell->width == 0) continue;
            if (cell->ch == 0) {
                line[len++] = ' ';
                continue;
            }
            char utf8[BACKMUX_CELL_UTF8];
            size_t n = backmux_cell_utf8(cell, utf8);
            if (n > 0) {
                memcpy(line + len, utf8, n);
                len += n;
                last_nonblank = len;
            }
        }
    }
    len = last_nonblank;
    if (len == 0) {
        free(line);
        return;
    }
    uint8_t *out = NULL;
    size_t out_len = 0;
    char err[128] = {0};
    if (bm_masker_apply(masker, (const uint8_t *)line, len, &out, &out_len, err, sizeof(err)) != BM_OK) {
        free(line);
        return;
    }
    bool changed = (out_len != len || memcmp(out, line, len) != 0);
    free(line);
    if (!changed) {
        bm_bytes_free(out, out_len);
        return;
    }
    struct backmux_cell tmpl = snap->cells[r_start * cols];
    tmpl.ch = 0;
    tmpl.marks = 0;
    tmpl.width = 1;
    tmpl.flags &= (uint8_t)~BACKMUX_CELL_WRAPPED;
    tmpl.link = 0;
    size_t pos = 0, idx = 0;
    while (pos < out_len && idx < group_cells) {
        uint32_t cp = 0;
        pos += decode_utf8_cp(out + pos, out_len - pos, &cp);
        struct backmux_cell *dst = &snap->cells[r_start * cols + idx];
        *dst = tmpl;
        dst->ch = (cp == ' ') ? 0 : cp;
        if (idx > 0 && (idx % cols) == 0) dst->flags |= BACKMUX_CELL_WRAPPED;
        idx++;
    }
    while (idx < group_cells) {
        struct backmux_cell *dst = &snap->cells[r_start * cols + idx];
        *dst = tmpl;
        dst->ch = 0;
        idx++;
    }
    bm_bytes_free(out, out_len);
}

static void mask_snapshot(struct backmux_snapshot *snap, struct bm_masker *masker) {
    if (!snap || !masker) return;
    size_t title_len = strnlen(snap->title, sizeof(snap->title) - 1);
    if (title_len > 0) {
        uint8_t *out = NULL;
        size_t out_len = 0;
        char err[128] = {0};
        if (bm_masker_apply(masker, (const uint8_t *)snap->title, title_len, &out, &out_len, err, sizeof(err)) == BM_OK) {
            size_t copy = out_len < sizeof(snap->title) - 1 ? out_len : sizeof(snap->title) - 1;
            memcpy(snap->title, out, copy);
            snap->title[copy] = '\0';
            bm_bytes_free(out, out_len);
        }
    }
    if (!snap->cells || snap->rows == 0 || snap->cols == 0) return;
    size_t r = 0;
    while (r < snap->rows) {
        size_t r_end = r;
        while (r_end + 1 < snap->rows &&
               (snap->cells[(r_end + 1) * snap->cols].flags & BACKMUX_CELL_WRAPPED) != 0)
            r_end++;
        mask_snapshot_group(snap, masker, r, r_end);
        r = r_end + 1;
    }
}

int backmux_broker_serialize_snapshot(struct backmux_snapshot *snap, struct bm_masker *masker,
                                      unsigned char **blob, size_t *len) {
    if (masker) mask_snapshot(snap, masker);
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
        if (bm_masker_apply(masker, (const uint8_t *)text, len, &masked, &mlen, err, sizeof(err)) == BM_OK) {
            text = (const char *)masked;
            len = mlen;
        }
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

void backmux_broker_mask_cleanup(struct bm_masker **masker, struct bm_mask_stream *streams[2]) {
    for (int i = 0; i < 2; i++) {
        if (streams[i]) {
            bm_mask_stream_free(streams[i]);
            streams[i] = NULL;
        }
    }
    if (masker && *masker) {
        bm_masker_free(*masker);
        *masker = NULL;
    }
}
