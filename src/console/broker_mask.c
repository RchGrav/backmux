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

static void zero_bytes(void *p, size_t n) {
    if (!p || !n) return;
    volatile unsigned char *v = p;
    while (n--) *v++ = 0;
}

static size_t split_cross_channel(const uint8_t *prev, size_t prev_len, const uint8_t *out, size_t out_len) {
    if (out_len >= prev_len && memcmp(out, prev, prev_len) == 0) return prev_len;
    size_t k = 0;
    while (k < prev_len && k < out_len && out[k] == prev[k]) k++;
    if (k < out_len && out_len - k >= 8 && memcmp(out + k, "[secret:", 8) == 0) {
        const uint8_t *close = memchr(out + k + 8, ']', out_len - (k + 8));
        if (close) return (size_t)(close - out) + 1;
    }
    return out_len < prev_len ? out_len : prev_len;
}

void backmux_broker_log_write(int logfd, int output_index, uint64_t *log_offset,
                              struct bm_masker *masker, struct bm_mask_stream **stream,
                              unsigned *last_channel, unsigned channel, const char *buf, size_t len) {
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
    const uint8_t *p_ptr = NULL;
    size_t p_len = 0;
    bm_mask_stream_pending(*stream, &p_ptr, &p_len);
    unsigned prev_ch = (p_len > 0 && last_channel && *last_channel) ? *last_channel : channel;
    uint8_t *prev_copy = NULL;
    if (p_len > 0 && prev_ch != channel) {
        prev_copy = malloc(p_len);
        if (!prev_copy) return; /* fail closed */
        memcpy(prev_copy, p_ptr, p_len);
    }
    uint8_t *out = NULL;
    size_t out_len = 0;
    if (bm_mask_stream_push(*stream, (const uint8_t *)buf, len, &out, &out_len, err, sizeof(err)) != BM_OK) {
        zero_bytes(prev_copy, p_len);
        free(prev_copy);
        return;
    }
    if (out_len > 0) {
        if (prev_copy) {
            size_t split = split_cross_channel(prev_copy, p_len, out, out_len);
            if (split > 0) write_compressed_chunked(logfd, output_index, log_offset, prev_ch, out, split);
            if (out_len > split) write_compressed_chunked(logfd, output_index, log_offset, channel, out + split, out_len - split);
        } else {
            write_compressed_chunked(logfd, output_index, log_offset, channel, out, out_len);
        }
    }
    zero_bytes(prev_copy, p_len);
    free(prev_copy);
    bm_bytes_free(out, out_len);
    if (last_channel) {
        const uint8_t *np = NULL;
        size_t nlen = 0;
        bm_mask_stream_pending(*stream, &np, &nlen);
        if (nlen == 0) *last_channel = 0;
        else if (p_len == 0 || nlen <= len) *last_channel = channel;
    }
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

int backmux_broker_replay_pending(int output, bool split_output, struct bm_mask_stream *stream,
                                  unsigned channel) {
    if (!stream) return 0;
    const uint8_t *ptr = NULL;
    size_t len = 0;
    bm_mask_stream_pending(stream, &ptr, &len);
    if (ptr && len > 0)
        return backmux_console_emit_output(output, split_output, channel, (const char *)ptr, len);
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

static int mask_snapshot(struct backmux_snapshot *snap, struct bm_masker *masker) {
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
    if (masker && mask_snapshot(snap, masker) != 0) {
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

void backmux_broker_mask_cleanup(struct bm_masker **masker, struct bm_mask_stream **stream) {
    if (stream && *stream) {
        bm_mask_stream_free(*stream);
        *stream = NULL;
    }
    if (masker && *masker) {
        bm_masker_free(*masker);
        *masker = NULL;
    }
}
