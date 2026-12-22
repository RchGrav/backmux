#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/core.h"
#include "backmux/platform.h"

#ifdef __linux__
#include <sys/inotify.h>
#include <sys/syscall.h>
#elif defined(__APPLE__)
#include <sys/event.h>
#endif

/* Shared kernel event waiter for descriptors, process exit (pidfd / EVFILT_PROC),
 * and file or directory changes (inotify / EVFILT_VNODE). Callers arm watches
 * before reading or checking state so events between check and wait stay queued. */

void backmux_event_watch_init(struct backmux_event_watch *w) {
    *w = (struct backmux_event_watch){.watch_fd = -1, .pid_fd = -1};
    for (int i = 0; i < BACKMUX_EVENT_WATCH_MAX_VNODES; i++) w->vnode_fds[i] = -1;
    for (int i = 0; i < BACKMUX_EVENT_WATCH_MAX_FDS; i++) w->extra_fds[i] = -1;
}

int backmux_event_watch_add_fd(struct backmux_event_watch *w, int fd) {
    if (!w || fd < 0) return -1;
    for (int i = 0; i < w->nextra_fds; i++) {
        if (w->extra_fds[i] < 0) {
            w->extra_fds[i] = fd;
            w->extra_revents[i] = 0;
            return i;
        }
    }
    if (w->nextra_fds >= BACKMUX_EVENT_WATCH_MAX_FDS) return -1;
    int slot = w->nextra_fds++;
    w->extra_fds[slot] = fd;
    w->extra_revents[slot] = 0;
    return slot;
}

void backmux_event_watch_remove_fd(struct backmux_event_watch *w, int slot) {
    if (!w || slot < 0 || slot >= w->nextra_fds) return;
    w->extra_fds[slot] = -1;
    w->extra_revents[slot] = 0;
}

#if defined(__linux__) || defined(__APPLE__)
static int ensure_watch_fd(struct backmux_event_watch *w) {
    if (w->watch_fd >= 0) return w->watch_fd;
#ifdef __linux__
    w->watch_fd = inotify_init1(IN_NONBLOCK | IN_CLOEXEC);
#elif defined(__APPLE__)
    int kq = kqueue();
    if (kq >= 0) (void)fcntl(kq, F_SETFD, FD_CLOEXEC);
    w->watch_fd = kq;
#endif
    return w->watch_fd;
}
#endif

#ifdef __APPLE__
static bool add_vnode_watch(struct backmux_event_watch *w, int fd, const char *path, unsigned fflags) {
    int kq = ensure_watch_fd(w);
    if (kq < 0) return false;
    int opened = -1;
    if (fd < 0) {
        if (!path || !path[0] || w->nvnode_fds >= BACKMUX_EVENT_WATCH_MAX_VNODES) return false;
        opened = open(path, O_RDONLY | O_EVTONLY | O_CLOEXEC);
        if (opened < 0) return false;
        fd = opened;
    }
    struct kevent kev;
    EV_SET(&kev, (uintptr_t)fd, EVFILT_VNODE, EV_ADD | EV_CLEAR, fflags, 0, NULL);
    if (kevent(kq, &kev, 1, NULL, 0, NULL) != 0) {
        if (opened >= 0) close(opened);
        return false;
    }
    if (opened >= 0) w->vnode_fds[w->nvnode_fds++] = opened;
    w->watching_path = true;
    return true;
}
#endif

bool backmux_event_watch_add_file(struct backmux_event_watch *w, int fd, const char *path) {
    if (!w) return false;
#ifdef __linux__
    char proc[48];
    if (!path && fd >= 0) {
        snprintf(proc, sizeof(proc), "/proc/self/fd/%d", fd);
        path = proc;
    }
    if (!path || !path[0]) return false;
    int ifd = ensure_watch_fd(w);
    if (ifd < 0) return false;
    if (inotify_add_watch(ifd, path, IN_MODIFY | IN_CLOSE_WRITE | IN_DELETE_SELF) < 0) return false;
    w->watching_path = true;
    return true;
#elif defined(__APPLE__)
    return add_vnode_watch(w, fd, path, NOTE_WRITE | NOTE_EXTEND | NOTE_DELETE);
#else
    (void)fd;
    (void)path;
    return false;
#endif
}

/* A broker changes the endpoint timestamps when a slot opens. Watch
 * metadata only. Opening and closing a FIFO writer must not wake itself. */
bool backmux_event_watch_add_endpoint(struct backmux_event_watch *w, const char *path) {
    if (!w || !path || !path[0]) return false;
#ifdef __linux__
    int fd = ensure_watch_fd(w);
    if (fd < 0 || inotify_add_watch(fd, path, IN_ATTRIB | IN_DELETE_SELF | IN_MOVE_SELF) < 0) return false;
    w->watching_path = true;
    return true;
#elif defined(__APPLE__)
    return add_vnode_watch(w, -1, path, NOTE_ATTRIB | NOTE_RENAME | NOTE_DELETE);
#else
    return false;
#endif
}

bool backmux_event_watch_add_dir(struct backmux_event_watch *w, const char *dir_path) {
    if (!w || !dir_path || !dir_path[0]) return false;
#ifdef __linux__
    int ifd = ensure_watch_fd(w);
    if (ifd < 0) return false;
    if (inotify_add_watch(ifd, dir_path, IN_MOVED_TO | IN_CLOSE_WRITE | IN_DELETE) < 0) return false;
    w->watching_path = true;
    return true;
#elif defined(__APPLE__)
    return add_vnode_watch(w, -1, dir_path, NOTE_WRITE | NOTE_RENAME | NOTE_DELETE);
#else
    return false;
#endif
}

bool backmux_event_watch_add_dir_create(struct backmux_event_watch *w, const char *dir_path) {
    if (!w || !dir_path || !dir_path[0]) return false;
#ifdef __linux__
    int ifd = ensure_watch_fd(w);
    if (ifd < 0) return false;
    if (inotify_add_watch(ifd, dir_path, IN_CREATE | IN_MOVED_TO | IN_CLOSE_WRITE | IN_DELETE) < 0) return false;
    w->watching_path = true;
    return true;
#elif defined(__APPLE__)
    return add_vnode_watch(w, -1, dir_path, NOTE_WRITE | NOTE_RENAME | NOTE_DELETE);
#else
    return false;
#endif
}

bool backmux_event_watch_add_dir_updates(struct backmux_event_watch *w, const char *dir_path) {
    return backmux_event_watch_add_filtered_dir(w, dir_path, NULL, NULL);
}

bool backmux_event_watch_add_filtered_dir(struct backmux_event_watch *w, const char *dir_path,
                                          bool (*accept)(const char *, void *), void *ctx) {
#ifdef __linux__
    if (!w || !dir_path || !dir_path[0]) return false;
    int ifd = ensure_watch_fd(w);
    uint32_t mask = IN_CREATE | IN_DELETE | IN_MODIFY | IN_MOVED_FROM | IN_MOVED_TO |
                    IN_DELETE_SELF | IN_MOVE_SELF | IN_ONLYDIR;
    int wd = ifd < 0 ? -1 : inotify_add_watch(ifd, dir_path, mask);
    if (wd < 0) return false;
    if (accept) {
        w->filter_wd = wd;
        w->accept_write = accept;
        w->write_ctx = ctx;
    }
    w->watching_path = true;
    return true;
#else
    (void)accept;
    (void)ctx;
    return backmux_event_watch_add_dir(w, dir_path);
#endif
}

bool backmux_event_watch_add_dir_subdirs(struct backmux_event_watch *w, const char *dir_path,
                                         const char *target_subdir) {
    if (!w || !dir_path || !dir_path[0]) return false;
#ifdef __linux__
    int ifd = ensure_watch_fd(w);
    if (ifd < 0) return false;
    if (inotify_add_watch(ifd, dir_path, IN_CREATE | IN_MOVED_TO) < 0) return false;
    if (target_subdir && target_subdir[0]) {
        snprintf(w->subdir_name, sizeof(w->subdir_name), "%s", target_subdir);
    } else {
        w->subdir_name[0] = '\0';
    }
    w->watching_path = true;
    return true;
#elif defined(__APPLE__)
    if (!add_vnode_watch(w, -1, dir_path, NOTE_WRITE | NOTE_RENAME)) return false;
    if (target_subdir && target_subdir[0]) {
        snprintf(w->subdir_name, sizeof(w->subdir_name), "%s", target_subdir);
        if (backmux_checked_snprintf(w->subdir_path, sizeof(w->subdir_path), "%s/%s",
                                     dir_path, target_subdir) != 0) {
            w->subdir_path[0] = '\0';
        }
    } else {
        w->subdir_name[0] = '\0';
        w->subdir_path[0] = '\0';
    }
    return true;
#else
    (void)target_subdir;
    return false;
#endif
}

bool backmux_event_watch_add_pid(struct backmux_event_watch *w, pid_t pid) {
    if (!w || pid <= 1) return errno = EINVAL, false;
#if defined(__linux__) && defined(SYS_pidfd_open)
    if (w->pid_fd >= 0) {
        close(w->pid_fd);
        w->pid_fd = -1;
        w->watching_pid = false;
    }
    long pfd = syscall(SYS_pidfd_open, pid, 0u);
    if (pfd < 0) return false;
    w->pid_fd = (int)pfd;
    w->watching_pid = true;
    return true;
#elif defined(__APPLE__)
    int kq = ensure_watch_fd(w);
    if (kq < 0) return false;
    struct kevent kev;
    EV_SET(&kev, (uintptr_t)pid, EVFILT_PROC, EV_ADD | EV_ONESHOT, NOTE_EXIT, 0, NULL);
    if (kevent(kq, &kev, 1, NULL, 0, NULL) != 0) return false;
    w->watching_pid = true;
    return true;
#else
    return errno = ENOSYS, false;
#endif
}

static unsigned drain_watch_fd(struct backmux_event_watch *w) {
    unsigned got = BACKMUX_EVENT_NONE;
#ifdef __linux__
    _Alignas(struct inotify_event) char buf[4096];
    for (;;) {
        ssize_t n = read(w->watch_fd, buf, sizeof(buf));
        if (n > 0) {
            size_t off = 0;
            while (off + sizeof(struct inotify_event) <= (size_t)n) {
                struct inotify_event ev;
                memcpy(&ev, buf + off, sizeof(ev));
                size_t step = sizeof(struct inotify_event) + ev.len;
                if (off + step > (size_t)n) break;
                if (ev.mask == IN_MODIFY && ev.len && w->accept_write && ev.wd == w->filter_wd &&
                    !w->accept_write(buf + off + sizeof(ev), w->write_ctx)) {
                    off += step;
                    continue;
                }
                if (ev.mask & (IN_ISDIR | IN_MOVE_SELF | IN_DELETE_SELF | IN_IGNORED | IN_Q_OVERFLOW))
                    w->paths_changed = true;
                if (!w->subdir_name[0] || (ev.mask & IN_Q_OVERFLOW)) {
                    got |= BACKMUX_EVENT_PATH;
                } else if ((ev.mask & IN_ISDIR) != 0 && ev.len > 0) {
                    const char *name = buf + off + sizeof(struct inotify_event);
                    if (strncmp(name, w->subdir_name, ev.len) == 0 &&
                        strlen(w->subdir_name) < ev.len &&
                        name[strlen(w->subdir_name)] == '\0') {
                        got |= BACKMUX_EVENT_PATH;
                    }
                }
                off += step;
            }
            continue;
        }
        if (n < 0 && errno == EINTR) continue;
        if (n < 0 && (errno == EAGAIN || errno == EWOULDBLOCK)) break;
        close(w->watch_fd);
        w->watch_fd = -1;
        w->watching_path = false;
        w->paths_changed = true;
        got |= BACKMUX_EVENT_PATH;
        break;
    }
#elif defined(__APPLE__)
    struct kevent evs[16];
    struct timespec zero = {0, 0};
    for (;;) {
        int n = kevent(w->watch_fd, NULL, 0, evs, 16, &zero);
        if (n < 0 && errno == EINTR) continue;
        if (n < 0) {
            close(w->watch_fd);
            w->watch_fd = -1;
            w->watching_path = false;
            w->watching_pid = false;
            got |= BACKMUX_EVENT_PATH;
            break;
        }
        for (int i = 0; i < n; i++) {
            if (evs[i].filter == EVFILT_PROC) {
                w->watching_pid = false;
                got |= BACKMUX_EVENT_PID;
            } else if (w->subdir_name[0] && w->subdir_path[0]) {
                /* Filter parent-dir kqueue wakeups to creation of target_subdir only. */
                struct stat st;
                if (lstat(w->subdir_path, &st) == 0 && S_ISDIR(st.st_mode)) {
                    got |= BACKMUX_EVENT_PATH;
                }
            } else {
                got |= BACKMUX_EVENT_PATH;
            }
        }
        if (n < 16) break;
    }
    /* A directory vnode does not identify the entries that changed. */
    if (got & BACKMUX_EVENT_PATH) w->paths_changed = true;
#else
    (void)w;
#endif
    return got;
}

unsigned backmux_event_watch_wait(struct backmux_event_watch *w, int timeout_ms) {
    if (!w) {
        errno = EINVAL;
        return BACKMUX_EVENT_ERROR;
    }
    struct pollfd pfds[BACKMUX_EVENT_WATCH_MAX_FDS + 2];
    int extra_idx[BACKMUX_EVENT_WATCH_MAX_FDS];
    nfds_t nfds = 0;
    int watch_idx = -1, pid_idx = -1;
    if (w->watch_fd >= 0) {
        watch_idx = (int)nfds;
        pfds[nfds++] = (struct pollfd){.fd = w->watch_fd, .events = POLLIN};
    }
    if (w->pid_fd >= 0) {
        pid_idx = (int)nfds;
        pfds[nfds++] = (struct pollfd){.fd = w->pid_fd, .events = POLLIN};
    }
    for (int i = 0; i < w->nextra_fds; i++) {
        w->extra_revents[i] = 0;
        if (w->extra_fds[i] >= 0) {
            extra_idx[i] = (int)nfds;
            pfds[nfds++] = (struct pollfd){.fd = w->extra_fds[i], .events = POLLIN};
        } else {
            extra_idx[i] = -1;
        }
    }
    if (nfds == 0) {
        if (timeout_ms < 0) {
            errno = EINVAL;
            return BACKMUX_EVENT_ERROR;
        }
        if (timeout_ms > 0) { /* nothing to watch: callers reach this only through their documented fallbacks */
            struct timespec sl = {.tv_sec = timeout_ms / 1000, .tv_nsec = (long)(timeout_ms % 1000) * 1000000L};
            if (nanosleep(&sl, NULL) != 0 && errno == EINTR) return BACKMUX_EVENT_SIGNAL;
        }
        return BACKMUX_EVENT_TIMEOUT;
    }
    int sr = poll(pfds, nfds, timeout_ms);
    if (sr < 0) return errno == EINTR ? BACKMUX_EVENT_SIGNAL : BACKMUX_EVENT_ERROR;
    if (sr == 0) return BACKMUX_EVENT_TIMEOUT;

    unsigned mask = BACKMUX_EVENT_NONE;
    if (watch_idx >= 0 && pfds[watch_idx].revents) mask |= drain_watch_fd(w);
    if (pid_idx >= 0 && pfds[pid_idx].revents) {
        /* A pidfd stays level-triggered once the leader exits; close it so
         * later waits do not spin while a group child or exit stamp settles. */
        close(w->pid_fd);
        w->pid_fd = -1;
        w->watching_pid = false;
        mask |= BACKMUX_EVENT_PID;
    }
    for (int i = 0; i < w->nextra_fds; i++) {
        if (extra_idx[i] >= 0 && pfds[extra_idx[i]].revents) {
            w->extra_revents[i] = pfds[extra_idx[i]].revents;
            mask |= BACKMUX_EVENT_FD;
        }
    }
    return mask;
}

unsigned backmux_event_watch_drain(struct backmux_event_watch *w) {
    if (!w || w->watch_fd < 0) return BACKMUX_EVENT_NONE;
    return drain_watch_fd(w);
}

void backmux_event_watch_close(struct backmux_event_watch *w) {
    if (!w) return;
    if (w->watch_fd >= 0) close(w->watch_fd);
    if (w->pid_fd >= 0) close(w->pid_fd);
    for (int i = 0; i < w->nvnode_fds; i++) {
        if (w->vnode_fds[i] >= 0) close(w->vnode_fds[i]);
    }
    backmux_event_watch_init(w);
}
