#include "shim.h"
#include <arpa/inet.h>
#include <netinet/in.h>
#ifdef __linux__
#include <dirent.h>
#endif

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

#ifdef __linux__
static bool pid_in_pgid(pid_t pid, pid_t pgid) {
    char path[64], buf[512];
    snprintf(path, sizeof(path), "/proc/%d/stat", (int)pid);
    FILE *f = fopen(path, "re");
    if (!f) return false;
    size_t n = fread(buf, 1, sizeof(buf) - 1, f);
    fclose(f);
    buf[n] = '\0';
    char *rp = strrchr(buf, ')');
    if (!rp) return false;
    char state = 0;
    int ppid = 0, pgrp = 0;
    if (sscanf(rp + 2, "%c %d %d", &state, &ppid, &pgrp) != 3) return false;
    return pgrp == (int)pgid || pid == pgid;
}

static size_t collect_pgid_socket_inodes(pid_t pgid, unsigned long *inodes, size_t cap) {
    size_t count = 0;
    DIR *pd = opendir("/proc");
    if (!pd) return 0;
    struct dirent *pe;
    while ((pe = readdir(pd)) != NULL && count < cap) {
        if (pe->d_name[0] < '1' || pe->d_name[0] > '9') continue;
        pid_t pid = (pid_t)atoi(pe->d_name);
        if (pid <= 0 || !pid_in_pgid(pid, pgid)) continue;
        char fddir[64];
        snprintf(fddir, sizeof(fddir), "/proc/%d/fd", (int)pid);
        DIR *fd = opendir(fddir);
        if (!fd) continue;
        struct dirent *fe;
        while ((fe = readdir(fd)) != NULL && count < cap) {
            if (fe->d_name[0] == '.') continue;
            char linkp[96], target[128];
            snprintf(linkp, sizeof(linkp), "/proc/%d/fd/%.32s", (int)pid, fe->d_name);
            ssize_t ln = readlink(linkp, target, sizeof(target) - 1);
            if (ln > 8 && strncmp(target, "socket:[", 8) == 0) {
                target[ln] = '\0';
                unsigned long ino = strtoul(target + 8, NULL, 10);
                if (ino > 0) inodes[count++] = ino;
            }
        }
        closedir(fd);
    }
    closedir(pd);
    return count;
}

static uint16_t scan_proc_tcp_listen(const char *path, const char *loopback_hex, const unsigned long *inodes,
                                     size_t ninodes) {
    FILE *f = fopen(path, "re");
    if (!f) return 0;
    char line[512];
    size_t hlen = strlen(loopback_hex);
    uint16_t found = 0;
    if (fgets(line, sizeof(line), f)) {
        while (fgets(line, sizeof(line), f)) {
            char local[64], rem[64], st[8];
            unsigned long ino = 0;
            unsigned tx = 0, rx = 0, tr = 0, tm = 0, ret = 0;
            int uid = 0, to = 0;
            if (sscanf(line, " %*d: %63s %63s %7s %x:%x %x:%x %x %d %d %lu", local, rem, st, &tx, &rx, &tr, &tm, &ret,
                       &uid, &to, &ino) < 11)
                continue;
            if (strcmp(st, "0A") != 0) continue;
            if (strncasecmp(local, loopback_hex, hlen) != 0 || local[hlen] != ':') continue;
            unsigned long port = strtoul(local + hlen + 1, NULL, 16);
            if (port < 1024 || port > 65535) continue;
            for (size_t i = 0; i < ninodes; i++) {
                if (inodes[i] == ino) {
                    found = (uint16_t)port;
                    break;
                }
            }
            if (found) break;
        }
    }
    fclose(f);
    return found;
}

uint16_t shim_tunnel_find_listen_port(pid_t child_pgid) {
    if (child_pgid <= 0) return 0;
    unsigned long inodes[256];
    size_t n = collect_pgid_socket_inodes(child_pgid, inodes, 256);
    if (n == 0) return 0;
    uint16_t p = scan_proc_tcp_listen("/proc/net/tcp", "0100007F", inodes, n);
    if (p) return p;
    return scan_proc_tcp_listen("/proc/net/tcp6", "00000000000000000000000001000000", inodes, n);
}
#else
uint16_t shim_tunnel_find_listen_port(pid_t child_pgid) {
    (void)child_pgid;
    return 0;
}
#endif
