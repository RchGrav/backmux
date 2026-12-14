#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/console.h"
#include "backmux/core.h"
#include "backmux/console_internal.h"

#include "backmux/app.h"

#if !defined(__linux__) && !defined(__APPLE__) && defined(__has_include)
#if __has_include(<sys/ucred.h>)
#include <sys/ucred.h>
#endif
#endif

int backmux_format_console_sock_path(const struct backmux_store *store,
                                    const char *id,
                                    char *out,
                                    size_t n) {
    /* The console socket always lives inside the store's 0700-owned console
     * directory; access is gated by that directory's permissions, and the
     * long paths stay inside the same directory. */
    return backmux_checked_snprintf(out, n, "%s/%s.sock", store->console_dir, id);
}

/* Keep the socket in the private store. Where a descriptor path is
 * unavailable, a short private link avoids changing the client's cwd.
 * Remove the link as soon as connect finishes, including on cancellation. */
static int short_link(const char *path, char *dir, char *link, size_t len) {
    if (path[0] != '/') return EINVAL;
    if (!mkdtemp(dir)) return errno;
    int err = ENAMETOOLONG;
    if (!backmux_checked_snprintf(link, len, "%s/s", dir)) {
        if (!symlink(path, link)) return 0;
        err = errno;
    }
    rmdir(dir);
    return err;
}

static int console_socket_in_dir(const char *sock_path, bool bind_listener, const struct backmux_control *ctl) {
    struct sockaddr_un addr;
    char dir[BACKMUX_PATH_MAX];
    const char *slash = strrchr(sock_path, '/');
    if (!slash || slash == sock_path || !slash[1]) {
        errno = EINVAL;
        return -1;
    }
    size_t namelen = strlen(slash + 1);
    size_t dlen = (size_t)(slash - sock_path);
    if (namelen >= sizeof(addr.sun_path) || dlen >= sizeof(dir)) {
        errno = ENAMETOOLONG;
        return -1;
    }
    memcpy(dir, sock_path, dlen);
    dir[dlen] = '\0';
    memset(&addr, 0, sizeof(addr));
    addr.sun_family = AF_UNIX;
    memcpy(addr.sun_path, slash + 1, namelen + 1);

    int err = 0;
    int cwd_fd = -1, dir_fd = -1;
    char tmp[] = "/tmp/backmux-client.XXXXXX";
    bool linked = false;
    int fd = socket(AF_UNIX, SOCK_STREAM | SOCK_CLOEXEC, 0);
    if (fd < 0) {
        return -1;
    }
#ifdef BACKMUX_NEED_SOCKET_CLOEXEC
    if (fcntl(fd, F_SETFD, FD_CLOEXEC) != 0) {
        err = errno;
        goto out;
    }
#endif
    if (!bind_listener) {
        if (strlen(sock_path) < sizeof(addr.sun_path)) {
            memcpy(addr.sun_path, sock_path, strlen(sock_path) + 1);
        } else {
            bool indirect = false;
#ifdef __linux__
            /* Keep the directory open until connect completes. */
            dir_fd = open(dir, O_RDONLY | O_DIRECTORY | O_CLOEXEC);
            indirect = dir_fd >= 0 && backmux_checked_snprintf(addr.sun_path, sizeof(addr.sun_path),
                       "/proc/self/fd/%d/%s", dir_fd, slash + 1) == 0 && access("/proc/self/fd", X_OK) == 0;
#endif
            if (!indirect && ctl) {
                err = short_link(sock_path, tmp, addr.sun_path, sizeof(addr.sun_path));
                if (err) goto out;
                linked = true;
            } else if (!indirect) {
                memcpy(addr.sun_path, slash + 1, namelen + 1);
                goto relative;
            }
        }
        if (ctl && fcntl(fd, F_SETFL, O_NONBLOCK) < 0) { err = errno; goto out; }
        if (connect(fd, (struct sockaddr *)&addr, sizeof(addr)) != 0) {
            err = errno;
            if (ctl && err == EINPROGRESS) {
                socklen_t n = sizeof(err);
                if (backmux_channel_ready(fd, POLLOUT, -1, ctl->wake, ctl->deadline) != 0 ||
                    getsockopt(fd, SOL_SOCKET, SO_ERROR, &err, &n) != 0) err = errno;
            }
        }
        goto out;
    }
relative:
    cwd_fd = open(".", O_RDONLY | O_DIRECTORY | O_CLOEXEC);
    if (cwd_fd < 0) {
        err = errno;
        goto out;
    }
    if (chdir(dir) != 0) {
        err = errno;
        goto out;
    }

    if (bind_listener) {
        unlink(addr.sun_path);
        mode_t old_umask = umask(077);
        if (bind(fd, (struct sockaddr *)&addr, sizeof(addr)) != 0) {
            err = errno;
        }
        umask(old_umask);
        if (!err && chmod(addr.sun_path, 0600) != 0) {
            err = errno;
        }
        /* A deep queue: many clients at once (parallel waits, agents) must
         * queue, not be refused - macOS refuses a connect when it is full. */
        if (!err && listen(fd, SOMAXCONN) != 0) {
            err = errno;
        }
        if (err) {
            unlink(addr.sun_path);
        }
    } else if (connect(fd, (struct sockaddr *)&addr, sizeof(addr)) != 0) {
        err = errno;
    }
    if (fchdir(cwd_fd) != 0 && err == 0) {
        err = errno;
        if (bind_listener) {
            unlink(addr.sun_path);
        }
    }
out:
    if (linked) {
        unlink(addr.sun_path);
        rmdir(tmp);
    }
    if (dir_fd >= 0) close(dir_fd);
    if (cwd_fd >= 0) close(cwd_fd);
    if (err) {
        close(fd);
        errno = err;
        return -1;
    }
    return fd;
}

/* A sandbox's refusal of Unix-domain sockets, as opposed to a real fault. */
static bool sockets_denied(int err) {
    return err == EPERM || err == EACCES || err == EAFNOSUPPORT;
}

bool backmux_console_fallback_selected(void) {
    return bm_console_use_fifo();
}

/* Whether a broker still serves the endpoint at sock_path: a socket that
 * takes a connection, or a FIFO with a reader. A broker keeps its listener
 * open until it removes the path; a file left by a broker that was killed has
 * no listener. */
static bool console_endpoint_served(const char *sock_path) {
    struct stat st;
    if (lstat(sock_path, &st) != 0) return false;
    int fd = -1;
    if (S_ISFIFO(st.st_mode)) fd = open(sock_path, O_WRONLY | O_NONBLOCK | O_CLOEXEC | O_NOFOLLOW);
    else if (S_ISSOCK(st.st_mode)) fd = console_socket_in_dir(sock_path, false, NULL);
    if (fd < 0) return false;
    close(fd);
    return true;
}

#define CONSOLE_RELEASE_WAIT_MS 5000

/* A restart reuses the process's console path. The previous run's broker
 * removes that path last, after it records the exit (broker.c), and a restart
 * can begin as soon as the program has ended. An endpoint made before that
 * removal is removed with it, and the new run has no console. So the broker
 * waits, on a watch of the console folder, until no earlier broker serves the
 * path. The limit bounds a broker that never finishes; its endpoint is then
 * replaced, as before. */
void backmux_wait_console_released(const char *sock_path) {
    struct stat st;
    if (lstat(sock_path, &st) != 0) return; /* nothing there: no earlier broker to wait for */
    char dir[BACKMUX_PATH_MAX];
    const char *slash = strrchr(sock_path, '/');
    size_t dlen = slash ? (size_t)(slash - sock_path) : 0;
    if (dlen == 0 || dlen >= sizeof(dir)) return;
    memcpy(dir, sock_path, dlen);
    dir[dlen] = '\0';
    struct backmux_event_watch w;
    backmux_event_watch_init(&w);
    (void)backmux_event_watch_add_dir(&w, dir); /* before the check: a removal in between stays queued */
    int64_t until = backmux_monotonic_ms() + CONSOLE_RELEASE_WAIT_MS;
    while (console_endpoint_served(sock_path)) {
        int64_t left = until - backmux_monotonic_ms();
        if (left <= 0) break;
        /* A folder the system cannot watch (no inotify or kqueue for it): look again every 100 ms. */
        int ms = w.watching_path ? (int)left : left < 100 ? (int)left : 100;
        (void)backmux_event_watch_wait(&w, ms);
    }
    backmux_event_watch_close(&w);
}

#ifdef BACKMUX_TESTING
void backmux_test_console_close_delay(void) {
    const char *v = getenv("BACKMUX_TEST_CONSOLE_CLOSE_DELAY_MS");
    long ms = v ? strtol(v, NULL, 10) : 0;
    if (ms <= 0 || ms > 10000) return;
    struct timespec t = {.tv_sec = ms / 1000, .tv_nsec = (ms % 1000) * 1000000L};
    while (nanosleep(&t, &t) != 0 && errno == EINTR) continue;
}
#endif

/* The broker's endpoint: a Unix socket, or — where sockets are denied, or
 * BACKMUX_CONSOLE_TRANSPORT=fifo asks for it — a FIFO at the same path (see
 * fifo.c). *fifo_writer is -1 for a socket, else the broker's own writer
 * that keeps the FIFO open. Clients pick the transport by the file type. */
int backmux_make_console_listener(const char *sock_path, int *fifo_writer) {
    *fifo_writer = -1;
    const char *want = getenv("BACKMUX_CONSOLE_TRANSPORT");
    if (!(want && !strcmp(want, "fifo"))) {
        int fd = console_socket_in_dir(sock_path, true, NULL);
        if (fd >= 0 || !sockets_denied(errno)) return fd;
    }
    return backmux_make_fifo_listener(sock_path, fifo_writer);
}

int backmux_connect_console_socket(const char *sock_path) {
    return backmux_control_socket(sock_path, NULL);
}

int backmux_control_socket(const char *sock_path, const struct backmux_control *ctl) {
    struct stat st;
    if (stat(sock_path, &st) != 0) return -1; /* ENOENT: the console has closed */
    if (!S_ISSOCK(st.st_mode)) {
        errno = ENOTSOCK;
        return -1;
    }
    int fd = console_socket_in_dir(sock_path, false, ctl);
    if (fd < 0) {
        if (!ctl && errno == ENAMETOOLONG) {
            fprintf(stderr, "backmux: console socket path is too long\n");
        }
        return -1;
    }
    /* Mutual auth: the client verifies the listener too (root or the socket
     * owner), so a swapped-in listener cannot impersonate the broker. */
    uid_t peer_uid = (uid_t)-1;
    if (backmux_console_peer_uid(fd, &peer_uid) != 0 || (peer_uid != 0 && peer_uid != st.st_uid)) {
        close(fd);
        errno = EPERM;
        return -1;
    }
    return fd;
}

int backmux_console_peer_uid(int fd, uid_t *uid_out) {
    if (!uid_out) {
        errno = EINVAL;
        return -1;
    }
#if defined(__linux__)
    struct ucred cred;
    socklen_t len = (socklen_t)sizeof(cred);
    memset(&cred, 0, sizeof(cred));
    if (getsockopt(fd, SOL_SOCKET, SO_PEERCRED, &cred, &len) != 0 || len < sizeof(cred)) {
        return -1;
    }
    *uid_out = cred.uid;
    return 0;
#elif defined(__APPLE__) || defined(__FreeBSD__) || defined(__OpenBSD__) || defined(__NetBSD__) || defined(__DragonFly__)
    uid_t uid = 0;
    gid_t gid = 0;
    if (getpeereid(fd, &uid, &gid) != 0) {
        return -1;
    }
    (void)gid;
    *uid_out = uid;
    return 0;
#elif defined(LOCAL_PEERCRED)
    struct xucred cred;
    socklen_t len = (socklen_t)sizeof(cred);
    memset(&cred, 0, sizeof(cred));
    if (getsockopt(fd, 0, LOCAL_PEERCRED, &cred, &len) != 0) {
        return -1;
    }
#if defined(XUCRED_VERSION)
    if (cred.cr_version != XUCRED_VERSION) {
        errno = EINVAL;
        return -1;
    }
#endif
    *uid_out = cred.cr_uid;
    return 0;
#else
    errno = ENOTSUP;
    return -1;
#endif
}

/* The connecting process's pid (Linux SO_PEERCRED, macOS LOCAL_PEERPID);
 * used to verify a backmux msg sender's claimed process. ENOTSUP elsewhere. */
int backmux_console_peer_pid(int fd, pid_t *pid_out) {
#if defined(__linux__)
    struct ucred cred;
    socklen_t len = (socklen_t)sizeof(cred);
    memset(&cred, 0, sizeof(cred));
    if (getsockopt(fd, SOL_SOCKET, SO_PEERCRED, &cred, &len) != 0 || len < sizeof(cred)) return -1;
    *pid_out = cred.pid;
    return 0;
#elif defined(__APPLE__) && defined(LOCAL_PEERPID)
    pid_t pid = 0;
    socklen_t len = (socklen_t)sizeof(pid);
    if (getsockopt(fd, SOL_LOCAL, LOCAL_PEERPID, &pid, &len) != 0) return -1;
    *pid_out = pid;
    return 0;
#else
    (void)fd;
    (void)pid_out;
    errno = ENOTSUP;
    return -1;
#endif
}
