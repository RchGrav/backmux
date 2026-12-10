/* sandbox/sandbox_linux_net.c - inside-sandbox CLONE_NEWNET loopback setup
 * and non-blocking poll() TCP <-> Unix-socket bridge managed by PID 1 init. */
#include "backmux/config.h"
#include "backmux/core.h"
#include "sandbox_internal.h"

#ifdef __linux__
#include <arpa/inet.h>
#include <net/if.h>
#include <netinet/in.h>
#include <poll.h>
#include <sys/ioctl.h>
#include <sys/mount.h>
#include <sys/socket.h>
#include <sys/un.h>

#define SANDBOX_NET_MAX_CONNS 64
#define SANDBOX_NET_BUF_SIZE  16384

static volatile sig_atomic_t g_sigchld_wr_fd = -1;

static void sigchld_notify(int sig) {
    (void)sig;
    int fd = (int)g_sigchld_wr_fd;
    if (fd >= 0) {
        int saved = errno;
        char c = 'C';
        ssize_t r = write(fd, &c, 1);
        (void)r;
        errno = saved;
    }
}

static int set_nonblock_cloexec(int fd) {
    int fl = fcntl(fd, F_GETFL, 0);
    if (fl < 0 || fcntl(fd, F_SETFL, fl | O_NONBLOCK) != 0) return -1;
    int fdfl = fcntl(fd, F_GETFD, 0);
    if (fdfl < 0 || fcntl(fd, F_SETFD, fdfl | FD_CLOEXEC) != 0) return -1;
    return 0;
}

static int bring_up_loopback(char *err, size_t err_cap) {
    int fd = socket(AF_INET, SOCK_DGRAM | SOCK_CLOEXEC, 0);
    if (fd < 0) {
        backmux_sandbox_set_err(err, err_cap, "failed to open socket for lo setup: %s", strerror(errno));
        return -1;
    }
    struct ifreq ifr;
    memset(&ifr, 0, sizeof(ifr));
    snprintf(ifr.ifr_name, sizeof(ifr.ifr_name), "lo");
    if (ioctl(fd, SIOCGIFFLAGS, &ifr) != 0) {
        backmux_sandbox_set_err(err, err_cap, "failed to query lo flags: %s", strerror(errno));
        close(fd);
        return -1;
    }
    ifr.ifr_flags |= (short)(IFF_UP | IFF_RUNNING);
    if (ioctl(fd, SIOCSIFFLAGS, &ifr) != 0) {
        backmux_sandbox_set_err(err, err_cap, "failed to bring up lo interface: %s", strerror(errno));
        close(fd);
        return -1;
    }
    close(fd);
    return 0;
}

static int listen_loopback_ephemeral(uint16_t *port_out, char *err, size_t err_cap) {
    int fd = socket(AF_INET, SOCK_STREAM, 0);
    if (fd < 0) {
        backmux_sandbox_set_err(err, err_cap, "failed to create proxy bridge socket: %s", strerror(errno));
        return -1;
    }
    if (set_nonblock_cloexec(fd) != 0) {
        backmux_sandbox_set_err(err, err_cap, "failed to configure proxy bridge socket: %s", strerror(errno));
        close(fd);
        return -1;
    }
    int one = 1;
    (void)setsockopt(fd, SOL_SOCKET, SO_REUSEADDR, &one, sizeof(one));
    struct sockaddr_in addr;
    memset(&addr, 0, sizeof(addr));
    addr.sin_family = AF_INET;
    addr.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
    addr.sin_port = 0;
    if (bind(fd, (struct sockaddr *)&addr, sizeof(addr)) != 0 || listen(fd, 64) != 0) {
        backmux_sandbox_set_err(err, err_cap, "failed to bind proxy bridge on 127.0.0.1: %s", strerror(errno));
        close(fd);
        return -1;
    }
    socklen_t alen = sizeof(addr);
    if (getsockname(fd, (struct sockaddr *)&addr, &alen) != 0) {
        backmux_sandbox_set_err(err, err_cap, "failed to read proxy bridge port: %s", strerror(errno));
        close(fd);
        return -1;
    }
    *port_out = ntohs(addr.sin_port);
    return fd;
}

static int listen_unix_port_sock(int idx, char *err, size_t err_cap) {
    char path[BACKMUX_PATH_MAX];
    if (backmux_checked_snprintf(path, sizeof(path), "%s/port_%d.sock",
                                 BACKMUX_SANDBOX_NET_BRIDGE_DIR, idx) != 0) {
        backmux_sandbox_set_err(err, err_cap, "sandbox port bridge path too long");
        return -1;
    }
    struct sockaddr_un sun;
    memset(&sun, 0, sizeof(sun));
    if (strlen(path) >= sizeof(sun.sun_path)) {
        backmux_sandbox_set_err(err, err_cap, "sandbox port bridge socket path too long");
        return -1;
    }
    sun.sun_family = AF_UNIX;
    snprintf(sun.sun_path, sizeof(sun.sun_path), "%s", path);
    (void)unlink(path);

    int fd = socket(AF_UNIX, SOCK_STREAM, 0);
    if (fd < 0) {
        backmux_sandbox_set_err(err, err_cap, "failed to create port bridge unix socket: %s", strerror(errno));
        return -1;
    }
    if (set_nonblock_cloexec(fd) != 0 ||
        bind(fd, (struct sockaddr *)&sun, sizeof(sun)) != 0 ||
        chmod(path, 0600) != 0 ||
        listen(fd, 32) != 0) {
        backmux_sandbox_set_err(err, err_cap, "failed to bind port bridge socket '%s': %s", path, strerror(errno));
        close(fd);
        return -1;
    }
    return fd;
}

void backmux_sandbox_net_close(struct backmux_sandbox_net_bridge *b) {
    if (!b) return;
    if (b->proxy_listen_fd >= 0) close(b->proxy_listen_fd);
    for (int i = 0; i < b->port_count; i++) {
        if (b->port_listen_fds[i] >= 0) close(b->port_listen_fds[i]);
    }
    if (b->sig_pipe[0] >= 0) close(b->sig_pipe[0]);
    if (b->sig_pipe[1] >= 0) close(b->sig_pipe[1]);
    g_sigchld_wr_fd = -1;
    b->proxy_listen_fd = -1;
    b->sig_pipe[0] = b->sig_pipe[1] = -1;
    b->port_count = 0;
    b->active = false;
}

int backmux_sandbox_net_setup(struct backmux_sandbox_net_bridge *b,
                              const struct backmux_sandbox_cfg *cfg,
                              char *err, size_t err_cap) {
    memset(b, 0, sizeof(*b));
    b->proxy_listen_fd = -1;
    b->sig_pipe[0] = b->sig_pipe[1] = -1;
    for (int i = 0; i < BACKMUX_SANDBOX_MAX_PORTS; i++) b->port_listen_fds[i] = -1;

    if (!cfg || !cfg->proxy_bridge_dir[0]) return 0;
    if (bring_up_loopback(err, err_cap) != 0) return -1;

    b->proxy_listen_fd = listen_loopback_ephemeral(&b->proxy_port, err, err_cap);
    if (b->proxy_listen_fd < 0) return -1;

    for (int i = 0; i < cfg->port_count && i < BACKMUX_SANDBOX_MAX_PORTS; i++) {
        int ufd = listen_unix_port_sock(i, err, err_cap);
        if (ufd < 0) {
            backmux_sandbox_net_close(b);
            return -1;
        }
        b->port_listen_fds[i] = ufd;
        b->port_targets[i] = cfg->ports[i].sandbox_port;
        b->port_count++;
    }

    /* Remount the bridge directory read-only BEFORE forking PID 2 so the
     * workload cannot unlink or symlink-swap port_*.sock / proxy.sock. */
    unsigned long rf = MS_BIND | MS_REMOUNT | MS_RDONLY |
                       backmux_sandbox_preserve_mount_flags(BACKMUX_SANDBOX_NET_BRIDGE_DIR);
    if (mount(NULL, BACKMUX_SANDBOX_NET_BRIDGE_DIR, NULL, rf, NULL) != 0) {
        backmux_sandbox_set_err(err, err_cap, "failed to remount sandbox bridge read-only: %s", strerror(errno));
        backmux_sandbox_net_close(b);
        return -1;
    }

    if (pipe(b->sig_pipe) != 0 ||
        set_nonblock_cloexec(b->sig_pipe[0]) != 0 ||
        set_nonblock_cloexec(b->sig_pipe[1]) != 0) {
        backmux_sandbox_set_err(err, err_cap, "failed to create bridge signal pipe: %s", strerror(errno));
        backmux_sandbox_net_close(b);
        return -1;
    }

    g_sigchld_wr_fd = b->sig_pipe[1];
    struct sigaction sa;
    memset(&sa, 0, sizeof(sa));
    sa.sa_handler = sigchld_notify;
    sigemptyset(&sa.sa_mask);
    sa.sa_flags = SA_RESTART;
    (void)sigaction(SIGCHLD, &sa, NULL);

    b->active = true;
    return 0;
}

void backmux_sandbox_net_apply_env(uint16_t proxy_port) {
    if (proxy_port == 0) return;
    char url[64];
    snprintf(url, sizeof(url), "http://127.0.0.1:%u", (unsigned)proxy_port);
    (void)setenv("HTTP_PROXY", url, 1);
    (void)setenv("HTTPS_PROXY", url, 1);
    (void)setenv("ALL_PROXY", url, 1);
    (void)setenv("http_proxy", url, 1);
    (void)setenv("https_proxy", url, 1);
    (void)setenv("all_proxy", url, 1);
    (void)setenv("NO_PROXY", "localhost,127.0.0.1", 1);
    (void)setenv("no_proxy", "localhost,127.0.0.1", 1);
}

struct relay_conn {
    int a_fd;
    int b_fd;
    unsigned char a2b[SANDBOX_NET_BUF_SIZE];
    unsigned char b2a[SANDBOX_NET_BUF_SIZE];
    size_t a2b_off, a2b_len;
    size_t b2a_off, b2a_len;
    bool a_eof, b_eof;
    bool a_shut_wr, b_shut_wr;
    bool in_use;
};

static void conn_close(struct relay_conn *c) {
    if (!c->in_use) return;
    if (c->a_fd >= 0) close(c->a_fd);
    if (c->b_fd >= 0) close(c->b_fd);
    memset(c, 0, sizeof(*c));
    c->a_fd = c->b_fd = -1;
}

static int connect_unix_nonblock(const char *path) {
    struct sockaddr_un sun;
    memset(&sun, 0, sizeof(sun));
    if (strlen(path) >= sizeof(sun.sun_path)) return -1;
    sun.sun_family = AF_UNIX;
    snprintf(sun.sun_path, sizeof(sun.sun_path), "%s", path);
    int fd = socket(AF_UNIX, SOCK_STREAM, 0);
    if (fd < 0) return -1;
    if (set_nonblock_cloexec(fd) != 0) {
        close(fd);
        return -1;
    }
    if (connect(fd, (struct sockaddr *)&sun, sizeof(sun)) != 0 && errno != EINPROGRESS) {
        close(fd);
        return -1;
    }
    return fd;
}

static int connect_loopback_nonblock(uint16_t port) {
    int fd = socket(AF_INET, SOCK_STREAM, 0);
    if (fd < 0) return -1;
    if (set_nonblock_cloexec(fd) != 0) {
        close(fd);
        return -1;
    }
    struct sockaddr_in addr;
    memset(&addr, 0, sizeof(addr));
    addr.sin_family = AF_INET;
    addr.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
    addr.sin_port = htons(port);
    if (connect(fd, (struct sockaddr *)&addr, sizeof(addr)) != 0 && errno != EINPROGRESS) {
        close(fd);
        return -1;
    }
    return fd;
}

static int find_free_conn_slot(const struct relay_conn *conns) {
    for (int i = 0; i < SANDBOX_NET_MAX_CONNS; i++) {
        if (!conns[i].in_use) return i;
    }
    return -1;
}

static void send_bridge_503_and_close(int cfd) {
    /* Non-blocking drain of already-queued request bytes so the relay loop
     * never stalls on a blocking poll while still avoiding premature TCP RST. */
    char drain[4096];
    ssize_t r = recv(cfd, drain, sizeof(drain), MSG_DONTWAIT);
    (void)r;
    static const char busy[] =
        "HTTP/1.1 503 Service Unavailable\r\nConnection: close\r\n"
        "Content-Length: 23\r\n\r\nProxy connection limit\n";
    ssize_t w = write(cfd, busy, sizeof(busy) - 1);
    (void)w;
    (void)shutdown(cfd, SHUT_WR);
    close(cfd);
}

static void bind_conn_slot(struct relay_conn *conns, int slot, int a_fd, int b_fd) {
    if (slot < 0 || a_fd < 0 || b_fd < 0) {
        if (a_fd >= 0) close(a_fd);
        if (b_fd >= 0) close(b_fd);
        return;
    }
    memset(&conns[slot], 0, sizeof(conns[slot]));
    conns[slot].a_fd = a_fd;
    conns[slot].b_fd = b_fd;
    conns[slot].in_use = true;
}

static bool pump_read(int fd, unsigned char *buf, size_t *off, size_t *len, bool *eof) {
    if (*len > 0) return true;
    *off = 0;
    ssize_t n = read(fd, buf, SANDBOX_NET_BUF_SIZE);
    if (n > 0) {
        *len = (size_t)n;
        return true;
    }
    if (n == 0) {
        *eof = true;
        return true;
    }
    if (errno == EAGAIN || errno == EWOULDBLOCK || errno == EINTR) return true;
    return false;
}

static bool pump_write(int fd, const unsigned char *buf, size_t *off, size_t *len) {
    if (*len == 0) return true;
    ssize_t n = write(fd, buf + *off, *len);
    if (n > 0) {
        *off += (size_t)n;
        *len -= (size_t)n;
        if (*len == 0) *off = 0;
        return true;
    }
    if (n < 0 && (errno == EAGAIN || errno == EWOULDBLOCK || errno == EINTR)) return true;
    return false;
}

void backmux_sandbox_net_loop(struct backmux_sandbox_net_bridge *b,
                              pid_t work_pid,
                              int *work_status,
                              bool *have_work_status) {
    signal(SIGPIPE, SIG_IGN);
    struct relay_conn *conns = calloc(SANDBOX_NET_MAX_CONNS, sizeof(*conns));
    if (!conns) {
        backmux_sandbox_net_close(b);
        return;
    }
    for (int i = 0; i < SANDBOX_NET_MAX_CONNS; i++) conns[i].a_fd = conns[i].b_fd = -1;

    struct pollfd pfds[2 + BACKMUX_SANDBOX_MAX_PORTS + 2 * SANDBOX_NET_MAX_CONNS];
    int slot_conn[2 * SANDBOX_NET_MAX_CONNS];
    bool slot_is_b[2 * SANDBOX_NET_MAX_CONNS];

    for (;;) {
        int st = 0;
        pid_t reaped;
        while ((reaped = waitpid(-1, &st, WNOHANG)) > 0) {
            if (reaped == work_pid) {
                *work_status = st;
                *have_work_status = true;
                goto done;
            }
        }

        nfds_t nfds = 0;
        pfds[nfds++] = (struct pollfd){.fd = b->sig_pipe[0], .events = POLLIN, .revents = 0};
        pfds[nfds++] = (struct pollfd){.fd = b->proxy_listen_fd, .events = POLLIN, .revents = 0};
        nfds_t port_base = nfds;
        for (int i = 0; i < b->port_count; i++) {
            pfds[nfds++] = (struct pollfd){.fd = b->port_listen_fds[i], .events = POLLIN, .revents = 0};
        }
        nfds_t conn_base = nfds;
        for (int i = 0; i < SANDBOX_NET_MAX_CONNS; i++) {
            struct relay_conn *c = &conns[i];
            if (!c->in_use) continue;
            short ev_a = 0, ev_b = 0;
            if (!c->a_eof && c->a2b_len == 0) ev_a |= POLLIN;
            if (c->b2a_len > 0) ev_a |= POLLOUT;
            if (!c->b_eof && c->b2a_len == 0) ev_b |= POLLIN;
            if (c->a2b_len > 0) ev_b |= POLLOUT;
            if (ev_a) {
                slot_conn[nfds - conn_base] = i;
                slot_is_b[nfds - conn_base] = false;
                pfds[nfds++] = (struct pollfd){.fd = c->a_fd, .events = ev_a, .revents = 0};
            }
            if (ev_b) {
                slot_conn[nfds - conn_base] = i;
                slot_is_b[nfds - conn_base] = true;
                pfds[nfds++] = (struct pollfd){.fd = c->b_fd, .events = ev_b, .revents = 0};
            }
        }

        int rc = poll(pfds, nfds, 250);
        if (rc < 0) {
            if (errno == EINTR) continue;
            break;
        }

        if (pfds[0].revents & POLLIN) {
            char drain[64];
            while (read(b->sig_pipe[0], drain, sizeof(drain)) > 0) continue;
        }

        if (pfds[1].revents & POLLIN) {
            for (;;) {
                int cfd = accept(b->proxy_listen_fd, NULL, NULL);
                if (cfd < 0) break;
                if (set_nonblock_cloexec(cfd) != 0) {
                    close(cfd);
                    continue;
                }
                int slot = find_free_conn_slot(conns);
                if (slot < 0) {
                    send_bridge_503_and_close(cfd);
                    continue;
                }
                int ufd = connect_unix_nonblock(BACKMUX_SANDBOX_NET_PROXY_SOCK);
                bind_conn_slot(conns, slot, cfd, ufd);
            }
        }

        for (int i = 0; i < b->port_count; i++) {
            if (pfds[port_base + (nfds_t)i].revents & POLLIN) {
                for (;;) {
                    int ufd = accept(b->port_listen_fds[i], NULL, NULL);
                    if (ufd < 0) break;
                    if (set_nonblock_cloexec(ufd) != 0) {
                        close(ufd);
                        continue;
                    }
                    int slot = find_free_conn_slot(conns);
                    if (slot < 0) {
                        close(ufd);
                        continue;
                    }
                    int tfd = connect_loopback_nonblock(b->port_targets[i]);
                    bind_conn_slot(conns, slot, ufd, tfd);
                }
            }
        }

        for (nfds_t k = conn_base; k < nfds; k++) {
            short rev = pfds[k].revents;
            if (!rev) continue;
            struct relay_conn *c = &conns[slot_conn[k - conn_base]];
            if (!c->in_use) continue;
            bool is_b = slot_is_b[k - conn_base];
            bool ok = true;
            if (rev & POLLNVAL) {
                ok = false;
            } else if ((rev & POLLERR) && !(rev & POLLIN)) {
                ok = false;
            } else if (!is_b) {
                if ((rev & POLLOUT) && !(rev & POLLERR)) ok = pump_write(c->a_fd, c->b2a, &c->b2a_off, &c->b2a_len);
                if (ok && (rev & (POLLIN | POLLHUP | POLLERR))) ok = pump_read(c->a_fd, c->a2b, &c->a2b_off, &c->a2b_len, &c->a_eof);
            } else {
                if ((rev & POLLOUT) && !(rev & POLLERR)) ok = pump_write(c->b_fd, c->a2b, &c->a2b_off, &c->a2b_len);
                if (ok && (rev & (POLLIN | POLLHUP | POLLERR))) ok = pump_read(c->b_fd, c->b2a, &c->b2a_off, &c->b2a_len, &c->b_eof);
            }
            if (!ok) {
                conn_close(c);
                continue;
            }
            if (c->a_eof && c->a2b_len == 0 && !c->b_shut_wr) {
                (void)shutdown(c->b_fd, SHUT_WR);
                c->b_shut_wr = true;
            }
            if (c->b_eof && c->b2a_len == 0 && !c->a_shut_wr) {
                (void)shutdown(c->a_fd, SHUT_WR);
                c->a_shut_wr = true;
            }
            if (c->a_shut_wr && c->b_shut_wr) {
                conn_close(c);
            }
        }
    }

done:
    for (int i = 0; i < SANDBOX_NET_MAX_CONNS; i++) conn_close(&conns[i]);
    free(conns);
    backmux_sandbox_net_close(b);
}

#else
typedef int backmux_sandbox_linux_net_unused_t;
#endif /* __linux__ */
