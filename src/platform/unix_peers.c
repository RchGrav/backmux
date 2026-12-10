/* platform/unix_peers.c - which processes are connected to which over Unix
 * sockets. backmux msg uses it to find the pane a command runs for when the
 * command is not a pane's descendant: a program shared by several panes (an
 * agent's app server) runs commands for each of them, and the panes'
 * programs are connected to it (runtime/msg_sender.c). Linux sock_diag;
 * elsewhere it reports that it cannot see them. */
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
