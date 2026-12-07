#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/core.h"
#include "backmux/remote.h"

/* runtime/remote_link.c - frames over the transport to a remote machine
 * (backmux/remote.h): queued and written without blocking, read whole. */

const char *const remote_mirror_suffixes[REMOTE_MIRROR_FILES] = {
    ".log", ".output", ".thst", ".th5", ".th5.tail", ".th5.closing", ".screen",
};

void remote_put_u32(unsigned char *p, uint32_t v) {
    p[0] = (unsigned char)(v >> 24), p[1] = (unsigned char)(v >> 16), p[2] = (unsigned char)(v >> 8), p[3] = (unsigned char)v;
}

uint32_t remote_get_u32(const unsigned char *p) {
    return (uint32_t)p[0] << 24 | (uint32_t)p[1] << 16 | (uint32_t)p[2] << 8 | p[3];
}

void remote_put_u64(unsigned char *p, uint64_t v) {
    remote_put_u32(p, (uint32_t)(v >> 32));
    remote_put_u32(p + 4, (uint32_t)v);
}

uint64_t remote_get_u64(const unsigned char *p) {
    return (uint64_t)remote_get_u32(p) << 32 | remote_get_u32(p + 4);
}

uint64_t remote_tail_hash(int fd, uint64_t size) {
    unsigned char buf[REMOTE_TAIL_HASH_BYTES];
    size_t n = size < sizeof(buf) ? (size_t)size : sizeof(buf);
    uint64_t h = 1469598103934665603ULL;
    if (n && pread(fd, buf, n, (off_t)(size - n)) != (ssize_t)n) return 0;
    for (size_t i = 0; i < n; i++) h = (h ^ buf[i]) * 1099511628211ULL;
    return h;
}

void remote_link_init(struct remote_link *l, int in, int out) {
    memset(l, 0, sizeof(*l));
    l->in = in;
    l->out = out;
}

void remote_link_free(struct remote_link *l) {
    free(l->ibuf);
    free(l->obuf);
    memset(l, 0, sizeof(*l));
    l->in = l->out = -1;
}

static bool reserve(unsigned char **buf, size_t *cap, size_t need) {
    if (need <= *cap) return true;
    size_t next = *cap ? *cap : 65536;
    while (next < need) next *= 2;
    unsigned char *grown = realloc(*buf, next);
    if (!grown) return false;
    *buf = grown;
    *cap = next;
    return true;
}

int remote_link_send(struct remote_link *l, unsigned char type, uint32_t channel, const void *head, size_t hn,
                     const void *body, size_t bn) {
    if (l->closed || hn + bn > REMOTE_FRAME_MAX) return -1;
    if (l->ooff && l->ooff == l->olen) l->ooff = l->olen = 0;
    if (!reserve(&l->obuf, &l->ocap, l->olen + REMOTE_FRAME_HEAD + hn + bn)) return -1;
    unsigned char *p = l->obuf + l->olen;
    p[0] = type;
    remote_put_u32(p + 1, channel);
    remote_put_u32(p + 5, (uint32_t)(hn + bn));
    if (hn) memcpy(p + REMOTE_FRAME_HEAD, head, hn);
    if (bn) memcpy(p + REMOTE_FRAME_HEAD + hn, body, bn);
    l->olen += REMOTE_FRAME_HEAD + hn + bn;
    return 0;
}

size_t remote_link_queued(const struct remote_link *l) {
    return l->olen - l->ooff;
}

int remote_link_flush(struct remote_link *l) {
    while (l->ooff < l->olen) {
        ssize_t n = write(l->out, l->obuf + l->ooff, l->olen - l->ooff);
        if (n > 0) {
            l->ooff += (size_t)n;
        } else if (n < 0 && errno == EINTR) {
            continue;
        } else if (n < 0 && (errno == EAGAIN || errno == EWOULDBLOCK)) {
            break;
        } else {
            l->closed = true;
            return -1;
        }
    }
    if (l->ooff == l->olen) l->ooff = l->olen = 0;
    else if (l->ooff > l->ocap / 2) { /* move what is left to the front */
        memmove(l->obuf, l->obuf + l->ooff, l->olen - l->ooff);
        l->olen -= l->ooff;
        l->ooff = 0;
    }
    return 0;
}

void remote_link_read(struct remote_link *l) {
    for (;;) {
        if (!reserve(&l->ibuf, &l->icap, l->ilen + 65536)) {
            l->closed = true;
            return;
        }
        ssize_t n = read(l->in, l->ibuf + l->ilen, l->icap - l->ilen);
        if (n > 0) {
            l->ilen += (size_t)n;
            if ((size_t)n < 65536) return;
        } else if (n < 0 && errno == EINTR) {
            continue;
        } else if (n < 0 && (errno == EAGAIN || errno == EWOULDBLOCK)) {
            return;
        } else {
            l->closed = true;
            return;
        }
    }
}

bool remote_link_next(struct remote_link *l, struct remote_frame *f) {
    if (l->taken) {
        memmove(l->ibuf, l->ibuf + l->taken, l->ilen - l->taken);
        l->ilen -= l->taken;
        l->taken = 0;
    }
    if (l->ilen < REMOTE_FRAME_HEAD) return false;
    uint32_t len = remote_get_u32(l->ibuf + 5);
    if (len > REMOTE_FRAME_MAX) {
        l->closed = true;
        return false;
    }
    if (l->ilen < REMOTE_FRAME_HEAD + (size_t)len) return false;
    f->type = l->ibuf[0];
    f->channel = remote_get_u32(l->ibuf + 1);
    f->len = len;
    f->payload = l->ibuf + REMOTE_FRAME_HEAD;
    l->taken = REMOTE_FRAME_HEAD + len;
    return true;
}
