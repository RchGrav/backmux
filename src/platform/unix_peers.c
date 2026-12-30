/* platform/unix_peers.c - which processes are connected to which over Unix
 * sockets. backmux msg uses it to find the pane a command runs for when the
 * command is not a pane's descendant: a program shared by several panes (an
 * agent's app server) runs commands for each of them, and the panes'
 * programs are connected to it (runtime/msg_sender.c). Linux sock_diag or
 * macOS libproc socket handles; unsupported platforms fail explicitly. */
#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/platform.h"
#if defined(__linux__)
#include <linux/netlink.h>
#include <linux/rtnetlink.h>
#include <linux/sock_diag.h>
#include <linux/unix_diag.h>
#include <sys/socket.h>

int backmux_unix_socket_peers(int (*cb)(unsigned long long inode, unsigned long long peer, void *ctx), void *ctx) {
    int fd = socket(AF_NETLINK, SOCK_DGRAM | SOCK_CLOEXEC, NETLINK_SOCK_DIAG);
    if (fd < 0) return -1;
    struct {
        struct nlmsghdr nlh;
        struct unix_diag_req req;
    } q = {.nlh = {.nlmsg_len = sizeof(q), .nlmsg_type = SOCK_DIAG_BY_FAMILY, .nlmsg_flags = NLM_F_REQUEST | NLM_F_DUMP},
           .req = {.sdiag_family = AF_UNIX, .udiag_states = ~0u, .udiag_show = UDIAG_SHOW_PEER}};
    ssize_t sent;
    do sent = send(fd, &q, sizeof(q), 0); while (sent < 0 && errno == EINTR);
    if (sent != (ssize_t)sizeof(q)) {
        close(fd);
        return -1;
    }
    uint32_t buf[8192]; /* 32 KiB, aligned for nlmsghdr */
    int rc = 0;
    for (bool done = false; !done && rc == 0;) {
        ssize_t got = recv(fd, buf, sizeof(buf), 0);
        if (got < 0 && errno == EINTR) continue;
        if (got <= 0) { rc = -1; break; } /* ENOBUFS too: the dump is incomplete */
        size_t n = (size_t)got;
        for (struct nlmsghdr *h = (struct nlmsghdr *)buf;
             n >= sizeof(*h) && h->nlmsg_len >= sizeof(*h) && h->nlmsg_len <= n && rc == 0;) {
            if (h->nlmsg_type == NLMSG_DONE) { done = true; break; }
            if (h->nlmsg_type != SOCK_DIAG_BY_FAMILY || h->nlmsg_len < NLMSG_LENGTH(sizeof(struct unix_diag_msg))) {
                rc = -1;
                break;
            }
            const struct unix_diag_msg *m = NLMSG_DATA(h);
            int len = (int)(h->nlmsg_len - NLMSG_LENGTH(sizeof(*m)));
            for (struct rtattr *a = (struct rtattr *)(m + 1); RTA_OK(a, len); a = RTA_NEXT(a, len))
                if (a->rta_type == UNIX_DIAG_PEER && RTA_PAYLOAD(a) >= sizeof(uint32_t)) {
                    uint32_t peer;
                    memcpy(&peer, RTA_DATA(a), sizeof(peer));
                    if (peer && cb(m->udiag_ino, peer, ctx) != 0) rc = -1;
                }
            size_t step = NLMSG_ALIGN(h->nlmsg_len);
            if (step > n) break;
            n -= step;
            h = (struct nlmsghdr *)(void *)((char *)h + step);
        }
    }
    close(fd);
    return rc < 0 ? -1 : 0;
}

int backmux_for_each_pid(int (*cb)(pid_t pid, void *ctx), void *ctx) {
    DIR *d = opendir("/proc");
    if (!d) return -1;
    int rc = 0;
    const struct dirent *e;
    while (rc == 0 && (e = readdir(d))) {
        char *end = NULL;
        long pid = strtol(e->d_name, &end, 10);
        if (end != e->d_name && *end == '\0' && pid > 0) rc = cb((pid_t)pid, ctx);
    }
    closedir(d);
    return rc;
}
#elif defined(__APPLE__)
/* libproc exposes stable opaque socket handles, including the connected
 * endpoint's handle. Unlike fd numbers, these match across processes. */
static int mac_socket_error(bool *denied) {
    if (errno == EACCES || errno == EPERM) {
        if (denied) *denied = true;
        return 0;
    }
    if (errno == ESRCH || errno == ENOENT || errno == EBADF) return 0;
    if (!errno) errno = EIO;
    return -1;
}

static int mac_sockets(pid_t pid, int (*cb)(const struct socket_info *, void *), void *ctx,
                       bool *denied) {
    if (pid <= 0) { errno = EINVAL; return -1; }
    errno = 0;
    int bytes = proc_pidinfo(pid, PROC_PIDLISTFDS, 0, NULL, 0);
    if (bytes <= 0) return bytes == 0 && errno == 0 ? 0 : mac_socket_error(denied);
    /* Allow normal churn between the size query and snapshot. A full buffer
     * is an incomplete snapshot, not grounds to silently trust partial data. */
    size_t capacity = (size_t)bytes + 64 * sizeof(struct proc_fdinfo);
    if (capacity > INT_MAX) { errno = EOVERFLOW; return -1; }
    struct proc_fdinfo *fds = malloc(capacity);
    if (!fds) return -1;
    errno = 0;
    bytes = proc_pidinfo(pid, PROC_PIDLISTFDS, 0, fds, (int)capacity);
    int rc = 0;
    if (bytes <= 0) {
        rc = bytes == 0 && errno == 0 ? 0 : mac_socket_error(denied);
    } else if ((size_t)bytes >= capacity || bytes % sizeof(*fds)) {
        errno = EOVERFLOW;
        rc = -1;
    } else {
        for (size_t i = 0; i < (size_t)bytes / sizeof(*fds) && rc == 0; i++) {
            if (fds[i].proc_fdtype != PROX_FDTYPE_SOCKET) continue;
            struct socket_fdinfo info = {0};
            errno = 0;
            int got = proc_pidfdinfo(pid, fds[i].proc_fd, PROC_PIDFDSOCKETINFO, &info, sizeof(info));
            if (got != sizeof(info)) {
                rc = mac_socket_error(denied);
                continue;
            }
            if (info.psi.soi_so && cb(&info.psi, ctx)) rc = -1;
        }
    }
    int saved = errno;
    free(fds);
    errno = saved;
    return rc;
}

struct mac_inode_walk {
    int (*cb)(unsigned long long, void *);
    void *ctx;
};
static int mac_inode(const struct socket_info *info, void *ctx) {
    struct mac_inode_walk *walk = ctx;
    return walk->cb(info->soi_so, walk->ctx);
}
int backmux_proc_socket_inodes(pid_t pid, int (*cb)(unsigned long long, void *), void *ctx, bool *denied) {
    struct mac_inode_walk walk = {cb, ctx};
    return mac_sockets(pid, mac_inode, &walk, denied);
}

int backmux_for_each_pid(int (*cb)(pid_t pid, void *ctx), void *ctx) {
    errno = 0;
    int bytes = proc_listpids(PROC_ALL_PIDS, 0, NULL, 0);
    if (bytes <= 0) { if (!errno) errno = EIO; return -1; }
    size_t capacity = (size_t)bytes + 64 * sizeof(pid_t);
    if (capacity > INT_MAX) { errno = EOVERFLOW; return -1; }
    pid_t *pids = malloc(capacity);
    if (!pids) return -1;
    errno = 0;
    bytes = proc_listpids(PROC_ALL_PIDS, 0, pids, (int)capacity);
    int rc = 0;
    if (bytes <= 0 || (size_t)bytes >= capacity || bytes % sizeof(*pids)) {
        if (bytes > 0) errno = EOVERFLOW;
        else if (!errno) errno = EIO;
        rc = -1;
    } else {
        for (size_t i = 0; i < (size_t)bytes / sizeof(*pids) && rc == 0; i++)
            if (pids[i] > 0) rc = cb(pids[i], ctx);
    }
    int saved = errno;
    free(pids);
    errno = saved;
    return rc;
}

struct mac_peer_walk {
    int (*cb)(unsigned long long, unsigned long long, void *);
    void *ctx;
};
static int mac_peer(const struct socket_info *info, void *ctx) {
    struct mac_peer_walk *walk = ctx;
    if (info->soi_family != AF_UNIX || info->soi_kind != SOCKINFO_UN) return 0;
    uint64_t peer = info->soi_proto.pri_un.unsi_conn_so;
    return peer ? walk->cb(info->soi_so, peer, walk->ctx) : 0;
}
static int mac_pid_peers(pid_t pid, void *ctx) {
    /* Protected/other-user processes are not visible. A peer edge is emitted
     * only from readable kernel state, never inferred from a name or path. */
    return mac_sockets(pid, mac_peer, ctx, NULL);
}
int backmux_unix_socket_peers(int (*cb)(unsigned long long, unsigned long long, void *), void *ctx) {
    struct mac_peer_walk walk = {cb, ctx};
    return backmux_for_each_pid(mac_pid_peers, &walk);
}

#else
int backmux_for_each_pid(int (*cb)(pid_t, void *), void *ctx) {
    (void)cb; (void)ctx;
    return 0;
}
int backmux_unix_socket_peers(int (*cb)(unsigned long long, unsigned long long, void *), void *ctx) {
    (void)cb; (void)ctx;
    errno = ENOSYS;
    return -1;
}
#endif
