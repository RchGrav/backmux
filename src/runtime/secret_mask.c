#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/core.h"
#include "backmux/runtime_internal.h"
#include "backmux_core.h"

/* runtime/secret_mask.c - masks active vault secret values as [secret:NAME]
 * in user-facing command output such as `backmux peek` and `backmux logs`
 * (docs/secrets.md, section 7). */

struct backmux_secret_masker {
    bm_masker_t *masker;
    bm_mask_stream_t *stream;
};

struct backmux_secret_masker *backmux_secret_masker_open(const struct backmux_store *user_store) {
    if (!user_store || !user_store->base[0]) return NULL;
    char vpath[BACKMUX_PATH_MAX], err[256] = {0};
    if (backmux_checked_snprintf(vpath, sizeof(vpath), "%s/vault", user_store->base) != 0) return NULL;
    if (!backmux_path_exists(vpath)) return NULL;
    bm_vault_t *v = bm_vault_open(vpath, err, sizeof(err));
    if (!v) return NULL;
    bm_masker_t *masker = bm_masker_new(v, err, sizeof(err));
    bm_vault_close(v);
    if (!masker) return NULL;
    struct backmux_secret_masker *m = calloc(1, sizeof(*m));
    if (!m) {
        bm_masker_free(masker);
        return NULL;
    }
    m->masker = masker;
    return m;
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

int backmux_secret_mask_stream_write(struct backmux_secret_masker *m, int fd, const void *buf, size_t len) {
    if (len == 0) return 0;
    if (!m || !m->masker) return backmux_write_all(fd, buf, len);
    char err[128] = {0};
    if (!m->stream) {
        m->stream = bm_mask_stream_new(m->masker, err, sizeof(err));
        if (!m->stream) return backmux_secret_mask_write(m, fd, buf, len);
    }
    uint8_t *out = NULL;
    size_t out_len = 0;
    if (bm_mask_stream_push(m->stream, buf, len, &out, &out_len, err, sizeof(err)) != BM_OK)
        return backmux_write_all(fd, buf, len);
    int rc = out_len ? backmux_write_all(fd, out, out_len) : 0;
    bm_bytes_free(out, out_len);
    return rc;
}

int backmux_secret_mask_stream_finish(struct backmux_secret_masker *m, int fd) {
    if (!m || !m->stream) return 0;
    uint8_t *out = NULL;
    size_t out_len = 0;
    char err[128] = {0};
    int rc = 0;
    if (bm_mask_stream_finish(m->stream, &out, &out_len, err, sizeof(err)) == BM_OK && out_len)
        rc = backmux_write_all(fd, out, out_len);
    bm_bytes_free(out, out_len);
    return rc;
}

void backmux_secret_masker_close(struct backmux_secret_masker *m) {
    if (!m) return;
    if (m->stream) bm_mask_stream_free(m->stream);
    if (m->masker) bm_masker_free(m->masker);
    free(m);
}
