#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/core.h"
#include "backmux/console.h"
#include "backmux/runtime_internal.h"
#include "backmux_core.h"

/* runtime/secret_mask.c - masks active vault secret values as [secret:NAME]
 * in user-facing command output such as `backmux peek` and `backmux logs`
 * (docs/secrets.md, section 7). */

#define BACKMUX_MASK_MAX_CHANNELS 4

struct backmux_secret_masker {
    bm_masker_t *masker;
    bm_mask_stream_t *streams[BACKMUX_MASK_MAX_CHANNELS];
    int stream_fds[BACKMUX_MASK_MAX_CHANNELS];
};

struct backmux_secret_masker *backmux_secret_masker_open(const struct backmux_store *user_store, bool *out_error) {
    if (out_error) *out_error = false;
    if (!user_store || !user_store->base[0]) return NULL;
    char vpath[BACKMUX_PATH_MAX], err[256] = {0};
    if (backmux_checked_snprintf(vpath, sizeof(vpath), "%s/vault", user_store->base) != 0) return NULL;
    struct stat st;
    if (stat(vpath, &st) != 0) {
        if (errno == ENOENT) return NULL;
        fprintf(stderr, "backmux: warning: cannot stat vault %s: %s\n", vpath, strerror(errno));
        if (out_error) *out_error = true;
        return NULL;
    }
    bm_vault_t *v = bm_vault_open(vpath, err, sizeof(err));
    if (!v) {
        fprintf(stderr, "backmux: warning: failed to open vault for output masking: %s\n",
                err[0] ? err : "unknown error");
        if (out_error) *out_error = true;
        return NULL;
    }
    bm_masker_t *masker = bm_masker_new(v, err, sizeof(err));
    bm_vault_close(v);
    if (!masker) {
        fprintf(stderr, "backmux: warning: failed to build secret masker: %s\n",
                err[0] ? err : "unknown error");
        if (out_error) *out_error = true;
        return NULL;
    }
    struct backmux_secret_masker *m = calloc(1, sizeof(*m));
    if (!m) {
        bm_masker_free(masker);
        if (out_error) *out_error = true;
        return NULL;
    }
    m->masker = masker;
    for (int i = 0; i < BACKMUX_MASK_MAX_CHANNELS; i++) m->stream_fds[i] = -1;
    return m;
}

int backmux_secret_mask_frame(const struct backmux_store *store, struct backmux_snapshot *snap) {
    bool error = false;
    struct backmux_secret_masker *m = backmux_secret_masker_open(store, &error);
    if (!m) return error ? -1 : 0;
    int rc = backmux_mask_snapshot(snap, m->masker);
    backmux_secret_masker_close(m);
    return rc;
}

int backmux_secret_mask_buf(struct backmux_secret_masker *m, const void *buf, size_t len,
                            uint8_t **out, size_t *out_len) {
    *out = NULL;
    *out_len = 0;
    if (!m || !m->masker || len == 0) return 0;
    char err[128] = {0};
    return bm_masker_apply(m->masker, buf, len, out, out_len, err, sizeof(err)) == BM_OK ? 1 : -1;
}

int backmux_secret_mask_write(struct backmux_secret_masker *m, int fd, const void *buf, size_t len) {
    if (len == 0) return 0;
    if (!m || !m->masker) return backmux_write_all(fd, buf, len);
    uint8_t *out = NULL;
    size_t out_len = 0;
    char err[128] = {0};
    if (bm_masker_apply(m->masker, buf, len, &out, &out_len, err, sizeof(err)) != BM_OK)
        return backmux_write_all(fd, buf, len);
    int rc = out_len ? backmux_write_all(fd, out, out_len) : 0;
    bm_bytes_free(out, out_len);
    return rc;
}

/* Masks `peek` text output, joining ONLY rows explicitly marked as soft-wrapped
 * (`wrapped_rows[r + 1] == true`, from `BACKMUX_CELL_WRAPPED`) so a secret that
 * wraps across a narrow pane width is replaced with [secret:NAME] without
 * joining unrelated full-width rows. */
int backmux_secret_mask_write_wrapped(struct backmux_secret_masker *m, int fd, const void *buf, size_t len,
                                      const bool *wrapped_rows, int nrows) {
    if (len == 0) return 0;
    if (!m || !m->masker || !wrapped_rows || nrows <= 1) return backmux_secret_mask_write(m, fd, buf, len);

    const char *src = buf;
    char *joined = malloc(len + 1);
    if (!joined) return backmux_secret_mask_write(m, fd, buf, len);
    size_t jlen = 0;
    int row = 0;
    bool had_wrap = false;
    for (size_t i = 0; i < len; i++) {
        char c = src[i];
        if (c == '\n') {
            int next_row = row + 1;
            if (next_row < nrows && wrapped_rows[next_row] && i + 1 < len) {
                had_wrap = true;
                row = next_row;
                continue;
            }
            joined[jlen++] = c;
            row = next_row;
        } else {
            joined[jlen++] = c;
        }
    }
    if (!had_wrap) {
        free(joined);
        return backmux_secret_mask_write(m, fd, buf, len);
    }

    uint8_t *jout = NULL;
    size_t jout_len = 0;
    char err[128] = {0};
    if (bm_masker_apply(m->masker, (const uint8_t *)joined, jlen, &jout, &jout_len, err, sizeof(err)) != BM_OK) {
        free(joined);
        return backmux_secret_mask_write(m, fd, buf, len);
    }
    bool joined_changed = (jout_len != jlen || memcmp(jout, joined, jlen) != 0);
    free(joined);
    if (!joined_changed) {
        bm_bytes_free(jout, jout_len);
        return backmux_secret_mask_write(m, fd, buf, len);
    }
    int rc = jout_len ? backmux_write_all(fd, jout, jout_len) : 0;
    bm_bytes_free(jout, jout_len);
    return rc;
}

static int finish_stream_slot(struct backmux_secret_masker *m, int slot, int override_fd) {
    if (!m->streams[slot]) return 0;
    int target_fd = override_fd >= 0 ? override_fd : m->stream_fds[slot];
    uint8_t *out = NULL;
    size_t out_len = 0;
    char err[128] = {0};
    int rc = 0;
    if (bm_mask_stream_finish(m->streams[slot], &out, &out_len, err, sizeof(err)) == BM_OK &&
        out_len && target_fd >= 0)
        rc = backmux_write_all(target_fd, out, out_len);
    bm_bytes_free(out, out_len);
    bm_mask_stream_free(m->streams[slot]);
    m->streams[slot] = NULL;
    m->stream_fds[slot] = -1;
    return rc;
}

int backmux_secret_mask_stream_finish(struct backmux_secret_masker *m, int fd) {
    if (!m) return 0;
    int rc = 0;
    for (int i = 0; i < BACKMUX_MASK_MAX_CHANNELS; i++) {
        if (!m->streams[i]) continue;
        if (fd >= 0 && m->stream_fds[i] != fd) continue;
        if (finish_stream_slot(m, i, fd) != 0) rc = -1;
    }
    return rc;
}

int backmux_secret_mask_stream_write(struct backmux_secret_masker *m, int fd, const void *buf, size_t len) {
    if (len == 0) return 0;
    if (!m || !m->masker) return backmux_write_all(fd, buf, len);
    int slot = -1;
    for (int i = 0; i < BACKMUX_MASK_MAX_CHANNELS; i++) {
        if (m->stream_fds[i] == fd) { slot = i; break; }
        if (slot < 0 && m->stream_fds[i] < 0) slot = i;
    }
    if (slot < 0) return backmux_secret_mask_write(m, fd, buf, len);
    char err[128] = {0};
    if (!m->streams[slot]) {
        m->streams[slot] = bm_mask_stream_new(m->masker, err, sizeof(err));
        if (!m->streams[slot]) return backmux_secret_mask_write(m, fd, buf, len);
        m->stream_fds[slot] = fd;
    }
    uint8_t *out = NULL;
    size_t out_len = 0;
    if (bm_mask_stream_push(m->streams[slot], buf, len, &out, &out_len, err, sizeof(err)) != BM_OK)
        return backmux_write_all(fd, buf, len);
    int rc = out_len ? backmux_write_all(fd, out, out_len) : 0;
    bm_bytes_free(out, out_len);
    return rc;
}

void backmux_secret_masker_close(struct backmux_secret_masker *m) {
    if (!m) return;
    for (int i = 0; i < BACKMUX_MASK_MAX_CHANNELS; i++) {
        if (m->streams[i]) bm_mask_stream_free(m->streams[i]);
    }
    if (m->masker) bm_masker_free(m->masker);
    free(m);
}
