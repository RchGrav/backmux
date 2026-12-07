#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/core.h"
#include "backmux/remote.h"
#include "remote_internal.h"

/* runtime/remote_mirror.c - the copy of a remote process's files here: the
 * remote side sends what each file gained since the last send, and the
 * relay writes it at the same offset. A file that was emptied, replaced or
 * shortened (a recording's open chunk starts a new file every four
 * minutes) is sent again from its start: the last bytes sent are hashed,
 * and a file whose bytes there no longer match starts over. */

static int file_path(char *out, size_t n, const char *dir, const char *id, int i) {
    return backmux_checked_snprintf(out, n, "%s/%s%s", dir, id, remote_mirror_suffixes[i]);
}

/* ---- there: what each file gained ---------------------------------------- */

void mirror_out_init(struct mirror_out *m, const char *dir, const char *id) {
    memset(m, 0, sizeof(*m));
    snprintf(m->dir, sizeof(m->dir), "%s", dir);
    snprintf(m->id, sizeof(m->id), "%s", id);
    for (int i = 0; i < REMOTE_MIRROR_FILES; i++) m->f[i].reset = true; /* a launch: nothing is there yet */
}

/* A resume: the sizes the relay has, each with the hash of its last bytes. */
void mirror_out_resume(struct mirror_out *m, const unsigned char *p, size_t len) {
    while (len) {
        const unsigned char *nul = memchr(p, '\0', len);
        if (!nul || (size_t)(nul - p) + 1 + 16 > len) return;
        for (int i = 0; i < REMOTE_MIRROR_FILES; i++) {
            if (strcmp((const char *)p, remote_mirror_suffixes[i])) continue;
            m->f[i].sent = remote_get_u64(nul + 1);
            m->f[i].hash = remote_get_u64(nul + 9);
            m->f[i].reset = false;
            m->f[i].exists = m->f[i].sent > 0;
            m->f[i].checked = false; /* compared with the file at the next scan */
        }
        size_t used = (size_t)(nul - p) + 1 + 16;
        p += used, len -= used;
    }
}

/* One file: an UNLINK, a start over, or the bytes it gained, up to budget. */
static size_t scan_one(struct mirror_out *m, int i, struct remote_link *l, size_t budget, bool *pending) {
    struct mirror_file *f = &m->f[i];
    char path[BACKMUX_PATH_MAX];
    struct stat st;
    if (file_path(path, sizeof(path), m->dir, m->id, i) != 0) return 0;
    int fd = open(path, O_RDONLY | O_CLOEXEC | O_NOFOLLOW);
    if (fd < 0 || fstat(fd, &st) != 0) {
        if (fd >= 0) close(fd);
        if (f->exists || (f->sent && !f->reset)) {
            const char *s = remote_mirror_suffixes[i];
            if (remote_link_send(l, REMOTE_UNLINK, 0, s, strlen(s), NULL, 0) != 0) return 0;
        }
        f->exists = false, f->sent = 0, f->reset = true;
        return 0;
    }
    uint64_t size = (uint64_t)st.st_size;
    bool replaced = f->exists && f->checked && (st.st_dev != f->dev || st.st_ino != f->ino);
    if (replaced || size < f->sent || (f->sent && remote_tail_hash(fd, f->sent) != f->hash)) f->sent = 0, f->reset = true;
    f->exists = true, f->checked = true, f->dev = st.st_dev, f->ino = st.st_ino;
    size_t sent = 0;
    while ((f->sent < size || f->reset) && sent < budget) {
        unsigned char head[1 + 8 + 16], buf[65536];
        size_t want = size - f->sent < sizeof(buf) ? (size_t)(size - f->sent) : sizeof(buf);
        ssize_t got = want ? pread(fd, buf, want, (off_t)f->sent) : 0;
        if (got < 0) break;
        const char *s = remote_mirror_suffixes[i];
        size_t sl = strlen(s) + 1;
        head[0] = f->reset ? REMOTE_FILE_RESET : 0;
        remote_put_u64(head + 1, f->sent);
        memcpy(head + 9, s, sl);
        if (remote_link_send(l, REMOTE_FILE, 0, head, 9 + sl, buf, (size_t)got) != 0) break;
        f->reset = false;
        f->sent += (uint64_t)got;
        sent += (size_t)got;
        if (got == 0) break;
    }
    f->hash = remote_tail_hash(fd, f->sent);
    if (f->sent < size) *pending = true;
    close(fd);
    return sent;
}

bool mirror_out_scan(struct mirror_out *m, struct remote_link *l, size_t budget) {
    bool pending = false;
    for (int i = 0; i < REMOTE_MIRROR_FILES; i++) {
        size_t used = scan_one(m, i, l, budget, &pending);
        budget = used >= budget ? 0 : budget - used;
    }
    return !pending;
}

/* ---- here: the copy ------------------------------------------------------ */

void mirror_in_init(struct mirror_in *m, const char *dir, const char *id) {
    memset(m, 0, sizeof(*m));
    snprintf(m->dir, sizeof(m->dir), "%s", dir);
    snprintf(m->id, sizeof(m->id), "%s", id);
    for (int i = 0; i < REMOTE_MIRROR_FILES; i++) m->fd[i] = -1;
}

static int suffix_index(const char *s, size_t n) {
    for (int i = 0; i < REMOTE_MIRROR_FILES; i++)
        if (strlen(remote_mirror_suffixes[i]) == n && !memcmp(s, remote_mirror_suffixes[i], n)) return i;
    return -1;
}

static int open_copy(struct mirror_in *m, int i, bool empty) {
    if (m->fd[i] >= 0 && !empty) return m->fd[i];
    if (m->fd[i] >= 0) close(m->fd[i]);
    char path[BACKMUX_PATH_MAX];
    if (file_path(path, sizeof(path), m->dir, m->id, i) != 0) return -1;
    m->fd[i] = open(path, O_WRONLY | O_CREAT | O_CLOEXEC | O_NOFOLLOW | (empty ? O_TRUNC : 0), 0600);
    return m->fd[i];
}

int mirror_in_apply(struct mirror_in *m, const struct remote_frame *f) {
    if (f->type == REMOTE_UNLINK) {
        int i = suffix_index((const char *)f->payload, f->len);
        if (i < 0) return 0;
        if (m->fd[i] >= 0) close(m->fd[i]);
        m->fd[i] = -1;
        char path[BACKMUX_PATH_MAX];
        if (file_path(path, sizeof(path), m->dir, m->id, i) == 0) unlink(path);
        return 0;
    }
    if (f->len < 10) return -1;
    const unsigned char *nul = memchr(f->payload + 9, '\0', f->len - 9);
    if (!nul) return -1;
    int i = suffix_index((const char *)f->payload + 9, (size_t)(nul - f->payload - 9));
    if (i < 0) return 0; /* a file a newer remote side copies: not this build's */
    int fd = open_copy(m, i, (f->payload[0] & REMOTE_FILE_RESET) != 0);
    if (fd < 0) return -1;
    uint64_t at = remote_get_u64(f->payload + 1);
    const unsigned char *bytes = nul + 1;
    size_t n = f->len - (size_t)(bytes - f->payload);
    while (n) {
        ssize_t w = pwrite(fd, bytes, n, (off_t)at);
        if (w < 0 && errno == EINTR) continue;
        if (w <= 0) return -1;
        bytes += w, n -= (size_t)w, at += (uint64_t)w;
    }
    return 0;
}

/* The RESUME payload: the remote ID, then each file this side has, with its
 * size and the hash of its last bytes. */
int mirror_in_resume(struct mirror_in *m, const char *remote_id, unsigned char **out, size_t *n) {
    size_t cap = strlen(remote_id) + 1 + REMOTE_MIRROR_FILES * (16 + 24);
    unsigned char *p = malloc(cap);
    if (!p) return -1;
    size_t len = (size_t)snprintf((char *)p, cap, "%s", remote_id) + 1;
    for (int i = 0; i < REMOTE_MIRROR_FILES; i++) {
        char path[BACKMUX_PATH_MAX];
        if (file_path(path, sizeof(path), m->dir, m->id, i) != 0) continue;
        int fd = open(path, O_RDONLY | O_CLOEXEC | O_NOFOLLOW);
        struct stat st;
        if (fd < 0) continue;
        if (fstat(fd, &st) == 0 && st.st_size > 0) {
            size_t sl = strlen(remote_mirror_suffixes[i]) + 1;
            memcpy(p + len, remote_mirror_suffixes[i], sl);
            remote_put_u64(p + len + sl, (uint64_t)st.st_size);
            remote_put_u64(p + len + sl + 8, remote_tail_hash(fd, (uint64_t)st.st_size));
            len += sl + 16;
        }
        close(fd);
    }
    *out = p;
    *n = len;
    return 0;
}

int mirror_in_sync(struct mirror_in *m) {
    int rc = 0;
    for (int i = 0; i < REMOTE_MIRROR_FILES; i++)
        if (m->fd[i] >= 0 && fsync(m->fd[i]) != 0) rc = -1;
    return rc;
}

void mirror_in_close(struct mirror_in *m) {
    for (int i = 0; i < REMOTE_MIRROR_FILES; i++)
        if (m->fd[i] >= 0) close(m->fd[i]);
    for (int i = 0; i < REMOTE_MIRROR_FILES; i++) m->fd[i] = -1;
}
