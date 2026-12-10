#include "backmux/config.h"
#include "backmux/core.h"
#include "sandbox_internal.h"

#ifdef __linux__
#include <sys/mount.h>
#include <sys/statvfs.h>
#include <sys/syscall.h>

unsigned long backmux_sandbox_preserve_mount_flags(const char *path) {
    struct statvfs sv;
    unsigned long flags = MS_NOSUID | MS_NODEV;
    if (statvfs(path, &sv) == 0) {
#ifdef ST_NOEXEC
        if (sv.f_flag & ST_NOEXEC) flags |= MS_NOEXEC;
#endif
#ifdef ST_NOATIME
        if (sv.f_flag & ST_NOATIME) flags |= MS_NOATIME;
#endif
#ifdef ST_NODIRATIME
        if (sv.f_flag & ST_NODIRATIME) flags |= MS_NODIRATIME;
#endif
#ifdef ST_RELATIME
        if (sv.f_flag & ST_RELATIME) flags |= MS_RELATIME;
#endif
    }
    return flags;
}

struct bm_open_how {
    uint64_t flags;
    uint64_t mode;
    uint64_t resolve;
};

int backmux_sandbox_open_nofollow(const char *path, bool want_dir) {
    if (!path || path[0] != '/') {
        errno = EINVAL;
        return -1;
    }
#ifdef SYS_openat2
    {
        struct bm_open_how how;
        memset(&how, 0, sizeof(how));
        how.flags = (uint64_t)(O_PATH | O_CLOEXEC | (want_dir ? O_DIRECTORY : 0));
        how.resolve = 0x04ULL; /* RESOLVE_NO_SYMLINKS */
        long fd = syscall(SYS_openat2, AT_FDCWD, path, &how, sizeof(how));
        if (fd >= 0) return (int)fd;
        if (errno != ENOSYS) return -1;
    }
#endif
    int cur = open("/", O_PATH | O_DIRECTORY | O_CLOEXEC);
    if (cur < 0) return -1;
    const char *p = path;
    while (*p) {
        while (*p == '/') p++;
        if (!*p) break;
        const char *end = p;
        while (*end && *end != '/') end++;
        size_t clen = (size_t)(end - p);
        if (clen >= NAME_MAX + 1) {
            close(cur);
            errno = ENAMETOOLONG;
            return -1;
        }
        char comp[NAME_MAX + 1];
        memcpy(comp, p, clen);
        comp[clen] = '\0';
        bool last = (*end == '\0');
        int fl = O_PATH | O_NOFOLLOW | O_CLOEXEC | ((!last || want_dir) ? O_DIRECTORY : 0);
        int next = openat(cur, comp, fl);
        int saved = errno;
        close(cur);
        if (next < 0) {
            errno = saved;
            return -1;
        }
        cur = next;
        p = end;
    }
    return cur;
}

int backmux_sandbox_mkdir_p(const char *path, mode_t mode) {
    if (!path || path[0] != '/') {
        errno = EINVAL;
        return -1;
    }
    char tmp[BACKMUX_PATH_MAX];
    if (backmux_checked_snprintf(tmp, sizeof(tmp), "%s", path) != 0) {
        errno = ENAMETOOLONG;
        return -1;
    }
    for (char *p = tmp + 1; *p; p++) {
        if (*p == '/') {
            *p = '\0';
            if (mkdir(tmp, mode) != 0 && errno != EEXIST) return -1;
            *p = '/';
        }
    }
    if (mkdir(tmp, mode) != 0 && errno != EEXIST) return -1;
    return 0;
}

int backmux_sandbox_join_newroot(const char *newroot, const char *abs_path,
                                 char *out, size_t cap) {
    if (!newroot || !abs_path || abs_path[0] != '/') {
        errno = EINVAL;
        return -1;
    }
    const char *rel = abs_path;
    while (*rel == '/') rel++;
    if (!*rel) {
        if (backmux_checked_snprintf(out, cap, "%s", newroot) != 0) {
            errno = ENAMETOOLONG;
            return -1;
        }
        return 0;
    }
    if (backmux_checked_snprintf(out, cap, "%s/%s", newroot, rel) != 0) {
        errno = ENAMETOOLONG;
        return -1;
    }
    return 0;
}

static int ensure_mountpoint(const char *dst, bool is_dir, char *err, size_t err_cap) {
    struct stat st;
    if (lstat(dst, &st) == 0) {
        if (S_ISLNK(st.st_mode)) {
            errno = ELOOP;
            backmux_sandbox_set_err(err, err_cap, "sandbox mount target '%s' must not be a symlink", dst);
            return -1;
        }
        if (is_dir && !S_ISDIR(st.st_mode)) {
            errno = ENOTDIR;
            backmux_sandbox_set_err(err, err_cap, "sandbox mount target '%s' is not a directory", dst);
            return -1;
        }
        if (!is_dir && S_ISDIR(st.st_mode)) {
            errno = EISDIR;
            backmux_sandbox_set_err(err, err_cap, "sandbox mount target '%s' is a directory", dst);
            return -1;
        }
        return 0;
    }
    if (is_dir) {
        if (backmux_sandbox_mkdir_p(dst, 0755) != 0) {
            backmux_sandbox_set_err(err, err_cap, "failed to create mount point '%s': %s",
                                    dst, strerror(errno));
            return -1;
        }
        return 0;
    }
    char parent[BACKMUX_PATH_MAX];
    if (backmux_checked_snprintf(parent, sizeof(parent), "%s", dst) != 0) {
        errno = ENAMETOOLONG;
        backmux_sandbox_set_err(err, err_cap, "mount target path too long: '%s'", dst);
        return -1;
    }
    char *slash = strrchr(parent, '/');
    if (slash && slash > parent) {
        *slash = '\0';
        if (backmux_sandbox_mkdir_p(parent, 0755) != 0) {
            backmux_sandbox_set_err(err, err_cap, "failed to create mount parent '%s': %s",
                                    parent, strerror(errno));
            return -1;
        }
    }
    int fd = open(dst, O_WRONLY | O_CREAT | O_NOFOLLOW | O_CLOEXEC, 0600);
    if (fd < 0) {
        backmux_sandbox_set_err(err, err_cap, "failed to create file mount point '%s': %s",
                                dst, strerror(errno));
        return -1;
    }
    close(fd);
    return 0;
}

int backmux_sandbox_bind_mount_fd(int src_fd, bool is_dir, const char *dst,
                                  bool ro, char *err, size_t err_cap) {
    if (ensure_mountpoint(dst, is_dir, err, err_cap) != 0) return -1;
    char fd_path[64];
    snprintf(fd_path, sizeof(fd_path), "/proc/self/fd/%d", src_fd);
    unsigned long bflags = is_dir ? (MS_BIND | MS_REC) : MS_BIND;
    if (mount(fd_path, dst, NULL, bflags, NULL) != 0) {
        backmux_sandbox_set_err(err, err_cap, "failed to bind-mount '%s': %s", dst, strerror(errno));
        return -1;
    }
    if (ro) {
        unsigned long rf = MS_BIND | MS_REMOUNT | MS_RDONLY | backmux_sandbox_preserve_mount_flags(dst);
        if (mount(NULL, dst, NULL, rf, NULL) != 0) {
            backmux_sandbox_set_err(err, err_cap, "failed to remount '%s' read-only: %s",
                                    dst, strerror(errno));
            return -1;
        }
    }
    return 0;
}

int backmux_sandbox_bind_mount_path(const char *src, const char *dst,
                                    bool ro, char *err, size_t err_cap) {
    int fd = backmux_sandbox_open_nofollow(src, false);
    if (fd < 0) {
        backmux_sandbox_set_err(err, err_cap, "failed to open mount source '%s': %s",
                                src, strerror(errno));
        return -1;
    }
    struct stat st;
    if (fstat(fd, &st) != 0) {
        int saved = errno;
        close(fd);
        errno = saved;
        backmux_sandbox_set_err(err, err_cap, "failed to stat mount source '%s': %s",
                                src, strerror(saved));
        return -1;
    }
    int rc = backmux_sandbox_bind_mount_fd(fd, S_ISDIR(st.st_mode), dst, ro, err, err_cap);
    int saved = errno;
    close(fd);
    errno = saved;
    return rc;
}

#else
typedef int backmux_sandbox_linux_paths_unused_t;
#endif /* __linux__ */
