#include "shim.h"
#include <arpa/inet.h>
#include <netinet/in.h>

/* shim/tunnel.c - multiplexed loopback TCP tunneling for the remote shim
 * (shim.h, backmux/link.h). Connects strictly to 127.0.0.1:<port> with
 * port >= 1024; never mutates the child environment. */

#define TCP_OBUF_MAX (4u << 20)
#define TCP_READ_CHUNK 32768u

void shim_tunnel_init(struct shim_tunnel *t) {
    memset(t, 0, sizeof(*t));
    for (int i = 0; i < SHIM_TUNNEL_MAX; i++) t->chans[i].fd = -1;
}

static void chan_close(struct shim_tcp_chan *c) {
    if (c->fd >= 0) close(c->fd);
    free(c->obuf);
    memset(c, 0, sizeof(*c));
    c->fd = -1;
}

static void chan_close_notify(struct shim_tcp_chan *c, struct remote_link *link) {
    uint32_t id = c->id;
    bool already_closed = c->peer_closed;
    chan_close(c);
    if (!already_closed && link && id > 0) (void)remote_link_send(link, SHIM_TCP_CLOSE, id, NULL, 0, NULL, 0);
}

void shim_tunnel_close_all(struct shim_tunnel *t) {
    for (int i = 0; i < SHIM_TUNNEL_MAX; i++) {
        if (t->chans[i].fd >= 0) chan_close(&t->chans[i]);
    }
}

static struct shim_tcp_chan *chan_find(struct shim_tunnel *t, uint32_t id) {
    for (int i = 0; i < SHIM_TUNNEL_MAX; i++) {
        if (t->chans[i].fd >= 0 && t->chans[i].id == id) return &t->chans[i];
    }
    return NULL;
}

static struct shim_tcp_chan *chan_alloc(struct shim_tunnel *t) {
    for (int i = 0; i < SHIM_TUNNEL_MAX; i++) {
        if (t->chans[i].fd < 0) return &t->chans[i];
    }
    return NULL;
}

static int chan_flush(struct shim_tcp_chan *c) {
    while (c->ooff < c->olen) {
        ssize_t n = write(c->fd, c->obuf + c->ooff, c->olen - c->ooff);
        if (n > 0) {
            c->ooff += (size_t)n;
        } else if (n < 0 && errno == EINTR) {
            continue;
        } else if (n < 0 && (errno == EAGAIN || errno == EWOULDBLOCK)) {
            break;
        } else {
            return -1;
        }
    }
    if (c->ooff == c->olen) c->ooff = c->olen = 0;
    else if (c->ooff > c->ocap / 2) {
        memmove(c->obuf, c->obuf + c->ooff, c->olen - c->ooff);
        c->olen -= c->ooff;
        c->ooff = 0;
    }
    return 0;
}

static void handle_open(struct shim_tunnel *t, struct remote_link *link, uint32_t id, const unsigned char *p,
                        uint32_t len) {
    if (id == 0) return;
    struct shim_tcp_chan *existing = chan_find(t, id);
    if (existing) chan_close(existing);
    if (len != 2) {
        (void)remote_link_send(link, SHIM_TCP_CLOSE, id, NULL, 0, NULL, 0);
        return;
    }
    uint16_t port = remote_get_u16(p);
    struct shim_tcp_chan *c = port >= 1024 ? chan_alloc(t) : NULL;
    if (!c) {
        (void)remote_link_send(link, SHIM_TCP_CLOSE, id, NULL, 0, NULL, 0);
        return;
    }
    int fd = socket(AF_INET, SOCK_STREAM | SOCK_CLOEXEC, 0);
    if (fd < 0) {
        (void)remote_link_send(link, SHIM_TCP_CLOSE, id, NULL, 0, NULL, 0);
        return;
    }
    (void)fcntl(fd, F_SETFD, FD_CLOEXEC);
    (void)fcntl(fd, F_SETFL, fcntl(fd, F_GETFL) | O_NONBLOCK);
    struct sockaddr_in sa;
    memset(&sa, 0, sizeof(sa));
    sa.sin_family = AF_INET;
    sa.sin_port = htons(port);
    sa.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
    int rc = connect(fd, (struct sockaddr *)&sa, sizeof(sa));
    if (rc != 0 && errno != EINPROGRESS) {
        close(fd);
        (void)remote_link_send(link, SHIM_TCP_CLOSE, id, NULL, 0, NULL, 0);
        return;
    }
    c->id = id;
    c->fd = fd;
    c->connecting = (rc != 0);
}

static void handle_data(struct shim_tunnel *t, struct remote_link *link, uint32_t id, const unsigned char *p,
                        uint32_t len) {
    struct shim_tcp_chan *c = id ? chan_find(t, id) : NULL;
    if (!c || c->peer_closed || len == 0) return;
    size_t queued = c->olen - c->ooff;
    if (queued + len > TCP_OBUF_MAX) {
        chan_close_notify(c, link);
        return;
    }
    if (c->ooff && c->ooff == c->olen) c->ooff = c->olen = 0;
    if (c->olen + len > c->ocap) {
        if (c->ooff > 0) {
            memmove(c->obuf, c->obuf + c->ooff, queued);
            c->olen = queued;
            c->ooff = 0;
        }
        if (c->olen + len > c->ocap) {
            size_t next = c->ocap ? c->ocap : 8192;
            while (next < c->olen + len) next *= 2;
            unsigned char *grown = realloc(c->obuf, next);
            if (!grown) {
                chan_close_notify(c, link);
                return;
            }
            c->obuf = grown;
            c->ocap = next;
        }
    }
    memcpy(c->obuf + c->olen, p, len);
    c->olen += len;
    if (!c->connecting && chan_flush(c) != 0) chan_close_notify(c, link);
}

void shim_tunnel_frame(struct shim_tunnel *t, struct remote_link *link, const struct remote_frame *f) {
    switch (f->type) {
    case SHIM_TCP_OPEN: handle_open(t, link, f->channel, f->payload, f->len); break;
    case SHIM_TCP_DATA: handle_data(t, link, f->channel, f->payload, f->len); break;
    case SHIM_TCP_CLOSE: {
        struct shim_tcp_chan *c = f->channel ? chan_find(t, f->channel) : NULL;
        if (!c) break;
        if (c->connecting || c->olen > c->ooff) c->peer_closed = true;
        else chan_close(c);
        break;
    }
    default: break;
    }
}

int shim_tunnel_poll_fill(const struct shim_tunnel *t, struct pollfd *p, int *map, int max_fds, bool allow_read) {
    int n = 0;
    for (int i = 0; i < SHIM_TUNNEL_MAX && n < max_fds; i++) {
        const struct shim_tcp_chan *c = &t->chans[i];
        if (c->fd < 0) continue;
        short ev = 0;
        if (c->connecting) {
            ev = POLLOUT;
        } else {
            if (allow_read && !c->peer_closed) ev |= POLLIN;
            if (c->olen > c->ooff) ev |= POLLOUT;
        }
        if (ev) {
            p[n] = (struct pollfd){.fd = c->fd, .events = ev};
            map[n] = i;
            n++;
        }
    }
    return n;
}

void shim_tunnel_poll_handle(struct shim_tunnel *t, struct remote_link *link, const struct pollfd *p, const int *map,
                             int nfds) {
    unsigned char buf[TCP_READ_CHUNK];
    for (int k = 0; k < nfds; k++) {
        struct shim_tcp_chan *c = &t->chans[map[k]];
        if (c->fd < 0 || c->fd != p[k].fd) continue;
        short rev = p[k].revents;
        if (!rev) continue;
        if (c->connecting && (rev & (POLLOUT | POLLERR | POLLHUP))) {
            int err = 0;
            socklen_t elen = sizeof(err);
            if (getsockopt(c->fd, SOL_SOCKET, SO_ERROR, &err, &elen) != 0 || err != 0) {
                chan_close_notify(c, link);
                continue;
            }
            c->connecting = false;
            if (c->olen > c->ooff && chan_flush(c) != 0) {
                chan_close_notify(c, link);
                continue;
            }
            if (c->peer_closed && c->olen == c->ooff) chan_close(c);
            continue;
        }
        if (rev & POLLOUT) {
            if (chan_flush(c) != 0) {
                chan_close_notify(c, link);
                continue;
            }
            if (c->peer_closed && c->olen == c->ooff) {
                chan_close(c);
                continue;
            }
        }
        if (rev & (POLLIN | POLLHUP | POLLERR)) {
            ssize_t n;
            do n = read(c->fd, buf, sizeof(buf));
            while (n < 0 && errno == EINTR);
            if (n > 0) {
                if (remote_link_send(link, SHIM_TCP_DATA, c->id, buf, (size_t)n, NULL, 0) != 0)
                    chan_close_notify(c, link);
            } else if (n == 0 || (errno != EAGAIN && errno != EWOULDBLOCK)) {
                chan_close_notify(c, link);
            }
        }
    }
}
