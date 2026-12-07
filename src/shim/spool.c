#include "shim.h"

/* shim/spool.c - the spool log: what the relay has not acknowledged yet,
 * kept on disk so a lost connection loses nothing (shim.h). */

#define SEGMENT_BYTES (4u << 20)

static void seg_name(char *out, size_t n, uint64_t start) {
    snprintf(out, n, "log.%016" PRIx64, start);
}

int spool_open(struct spool *s) {
    memset(s, 0, sizeof(*s));
    s->fd = -1;
    return 0;
}

static int new_segment(struct spool *s) {
    if (s->nsegs == s->cap) {
        size_t cap = s->cap ? s->cap * 2 : 16;
        uint64_t *grown = realloc(s->segs, cap * sizeof(*grown));
        if (!grown) return -1;
        s->segs = grown, s->cap = cap;
    }
    char name[32];
    seg_name(name, sizeof(name), s->end);
    int fd = open(name, O_WRONLY | O_CREAT | O_TRUNC | O_APPEND | O_CLOEXEC | O_NOFOLLOW, 0600);
    if (fd < 0) return -1;
    if (s->fd >= 0) close(s->fd);
    s->fd = fd;
    s->segs[s->nsegs++] = s->end;
    return 0;
}

int spool_append(struct spool *s, unsigned char type, const void *head, size_t hn, const void *body, size_t bn) {
    if (hn + bn > SHIM_REC_MAX) return -1;
    if (s->fd < 0 || s->end - s->segs[s->nsegs - 1] >= SEGMENT_BYTES)
        if (new_segment(s) != 0) return -1;
    unsigned char rec[SHIM_REC_HEAD];
    rec[0] = type;
    remote_put_u32(rec + 1, (uint32_t)(hn + bn));
    if (backmux_write_all(s->fd, rec, sizeof(rec)) != 0 || (hn && backmux_write_all(s->fd, head, hn) != 0) ||
        (bn && backmux_write_all(s->fd, body, bn) != 0))
        return -1;
    s->end += sizeof(rec) + hn + bn;
    return 0;
}

ssize_t spool_read(const struct spool *s, uint64_t at, void *buf, size_t cap) {
    if (at >= s->end) return 0;
    if (at < s->start || !s->nsegs) return -1;
    size_t k = s->nsegs - 1;
    while (k > 0 && s->segs[k] > at) k--;
    uint64_t seg_end = k + 1 < s->nsegs ? s->segs[k + 1] : s->end;
    if (cap > seg_end - at) cap = (size_t)(seg_end - at);
    char name[32];
    seg_name(name, sizeof(name), s->segs[k]);
    int fd = open(name, O_RDONLY | O_CLOEXEC | O_NOFOLLOW);
    if (fd < 0) return -1;
    ssize_t n;
    do n = pread(fd, buf, cap, (off_t)(at - s->segs[k]));
    while (n < 0 && errno == EINTR);
    close(fd);
    return n > 0 ? n : -1;
}

void spool_ack(struct spool *s, uint64_t upto) {
    if (upto > s->end) upto = s->end;
    if (upto > s->start) s->start = upto;
    /* A segment goes once the next one begins at or before upto; the one
     * being written goes once every byte of the log is acknowledged. */
    size_t drop = 0;
    while (drop < s->nsegs) {
        uint64_t seg_end = drop + 1 < s->nsegs ? s->segs[drop + 1] : s->end;
        if (seg_end > upto || (drop + 1 == s->nsegs && upto < s->end)) break;
        char name[32];
        seg_name(name, sizeof(name), s->segs[drop]);
        (void)unlink(name);
        drop++;
    }
    if (drop == s->nsegs && s->fd >= 0) {
        close(s->fd);
        s->fd = -1;
    }
    memmove(s->segs, s->segs + drop, (s->nsegs - drop) * sizeof(*s->segs));
    s->nsegs -= drop;
}
