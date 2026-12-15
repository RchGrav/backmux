#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/core.h"

/* Closes fd without clobbering the errno of the failure being reported.
 * Always returns -1 so error paths can `return close_keep_errno(fd);`. */
static int close_keep_errno(int fd) {
    int saved = errno;
    close(fd);
    errno = saved;
    return -1;
}

/* Opens dir refusing symlinks and re-verifies directoryness on the fd. */
static int open_dir_no_symlink(const char *dir) {
    int fd = open(dir, O_RDONLY | O_DIRECTORY | O_CLOEXEC | O_NOFOLLOW);
    if (fd < 0) return -1;
    struct stat st;
    if (fstat(fd, &st) != 0) return close_keep_errno(fd);
    if (!S_ISDIR(st.st_mode)) {
        close(fd);
        errno = ENOTDIR;
        return -1;
    }
    return fd;
}

int backmux_chmod_dir_no_symlink(const char *dir, mode_t mode) {
    int fd = open_dir_no_symlink(dir);
    if (fd < 0) return -1;
    if (fchmod(fd, mode) != 0) return close_keep_errno(fd);
    return close(fd);
}

int backmux_chown_dir_no_symlink_if_root(const char *dir, uid_t uid, gid_t gid) {
    if (geteuid() != 0) return 0;
    int fd = open_dir_no_symlink(dir);
    if (fd < 0) return -1;
    if (fchown(fd, uid, gid) != 0) return close_keep_errno(fd);
    return close(fd);
}

bool backmux_path_exists(const char *path) {
    struct stat st;
    return stat(path, &st) == 0;
}

int backmux_mkdir_p_mode(const char *dir, mode_t mode) {
    char path[BACKMUX_PATH_MAX];
    if (backmux_checked_snprintf(path, sizeof(path), "%s", dir) != 0) return -1;
    size_t len = strlen(path);
    if (len == 0) {
        errno = EINVAL;
        return -1;
    }
    for (size_t i = 1; i <= len; i++) {
        if (path[i] != '/' && path[i] != '\0') continue;
        char saved = path[i];
        path[i] = '\0';
        if (path[0] != '\0') {
            struct stat st;
            bool created = false;
            if (lstat(path, &st) != 0) {
                if (mkdir(path, mode) != 0 && errno != EEXIST) return -1;
                if (lstat(path, &st) != 0) return -1;
                created = true;
            }
            if (!S_ISDIR(st.st_mode)) {
                errno = ENOTDIR;
                return -1;
            }
            /* chmod only dirs this call created; umask must not weaken them. */
            if (created && backmux_chmod_dir_no_symlink(path, mode) != 0) return -1;
        }
        path[i] = saved;
    }
    return 0;
}

/* Opens PATH for reading the hardened way: no symlinks, a regular file, and
 * not a foreign owner's (unless root-owned or running as root). */
int backmux_open_owned_file_no_symlink(const char *path, struct stat *st_out) {
    int fd = open(path, O_RDONLY | O_CLOEXEC | O_NONBLOCK | O_NOFOLLOW);
    if (fd < 0) return -1;
    struct stat st;
    if (fstat(fd, &st) != 0) return close_keep_errno(fd);
    if (geteuid() != 0 && st.st_uid != 0 && st.st_uid != geteuid()) {
        close(fd);
        errno = EACCES;
        return -1;
    }
    if (!S_ISREG(st.st_mode) || st.st_size < 0) {
        close(fd);
        errno = EINVAL;
        return -1;
    }
    if (st_out) *st_out = st;
    return fd;
}

/* THE hardened reader: the checks above, plus a size cap applied before
 * allocating. The length comes from the same fstat that sized the buffer, so
 * a binary caller never needs a second stat (which could see a newer file). */
int backmux_read_owned_file_capped(const char *path, size_t max, char **out, size_t *len_out) {
    *out = NULL;
    if (len_out) *len_out = 0;
    struct stat st;
    int fd = backmux_open_owned_file_no_symlink(path, &st);
    if (fd < 0) return -1;
    if ((uintmax_t)st.st_size > (uintmax_t)max) {
        close(fd);
        errno = EFBIG;
        return -1;
    }
    size_t sz = (size_t)st.st_size;
    char *j = malloc(sz + 1);
    if (!j) return close_keep_errno(fd);
    size_t off = 0;
    while (off < sz) {
        ssize_t nr = read(fd, j + off, sz - off);
        if (nr > 0) {
            off += (size_t)nr;
            continue;
        }
        if (nr < 0 && errno == EINTR) continue;
        if (nr == 0) errno = EIO;
        free(j);
        return close_keep_errno(fd);
    }
    j[sz] = '\0';
    if (close(fd) != 0) {
        int saved = errno;
        free(j);
        errno = saved;
        return -1;
    }
    *out = j;
    if (len_out) *len_out = sz;
    return 0;
}

bool backmux_same_owned_files(const char *a, const char *b, size_t max) {
    char *x = NULL, *y = NULL;
    size_t xn = 0, yn = 0;
    bool same = backmux_read_owned_file_capped(a, max, &x, &xn) == 0 &&
                backmux_read_owned_file_capped(b, max, &y, &yn) == 0 && xn == yn && !memcmp(x, y, xn);
    free(x);
    free(y);
    return same;
}

int backmux_read_owned_file_no_symlink(const char *path, char **out) {
    int rc = backmux_read_owned_file_capped(path, MAX_RECORD_BYTES, out, NULL);
    if (rc != 0 && errno == EFBIG) errno = EINVAL; /* the record readers' old contract */
    return rc;
}

/* Temp naming is an on-disk contract: the purge sweep recognizes orphans by
 * the `.<prefix>.<pid>.<nonce>.tmp` shape. O_EXCL carries uniqueness; the
 * clock+counter nonce only keeps the retry loop short. */
int backmux_open_unique_temp(const char *dir, const char *prefix, mode_t mode, char *tmp, size_t tmp_n) {
    if (!dir || !*dir || !prefix || !*prefix || !tmp || tmp_n == 0 || strchr(prefix, '/')) {
        errno = EINVAL;
        return -1;
    }
    static _Atomic unsigned counter;
    for (int i = 0; i < 64; i++) {
        struct timespec ts;
        if (clock_gettime(CLOCK_MONOTONIC, &ts) != 0) return -1;
        unsigned long long nonce = (unsigned long long)ts.tv_sec * 1000000000ULL + (unsigned long long)ts.tv_nsec;
        if (backmux_checked_snprintf(tmp, tmp_n, "%s/.%s.%ld.%llx%x.tmp", dir, prefix, (long)getpid(), nonce, counter++) != 0) {
            return -1;
        }
        int fd = open(tmp, O_WRONLY | O_CREAT | O_EXCL | O_CLOEXEC | O_NOFOLLOW, mode);
        if (fd >= 0) return fd;
        if (errno != EEXIST) return -1;
    }
    errno = EEXIST;
    return -1;
}

/* Append-open a log path refusing symlinks on the directory and the file,
 * then verify the result is a regular file. Creates 0600 when absent. */
int backmux_open_append_no_symlink(const char *path) {
    const char *slash = path && *path ? strrchr(path, '/') : NULL;
    if (!slash || slash == path || !slash[1]) {
        errno = EINVAL;
        return -1;
    }
    if ((size_t)(slash - path) >= BACKMUX_PATH_MAX) {
        errno = ENAMETOOLONG;
        return -1;
    }
    char dir[BACKMUX_PATH_MAX];
    memcpy(dir, path, (size_t)(slash - path));
    dir[slash - path] = '\0';
    int dirfd = open(dir, O_RDONLY | O_DIRECTORY | O_CLOEXEC | O_NOFOLLOW);
    if (dirfd < 0) return -1;
    int fd = openat(dirfd, slash + 1, O_WRONLY | O_CREAT | O_APPEND | O_CLOEXEC | O_NONBLOCK | O_NOFOLLOW, 0600);
    int saved = errno;
    close(dirfd);
    if (fd < 0) {
        errno = saved;
        return -1;
    }
    struct stat st;
    if (fstat(fd, &st) != 0 || !S_ISREG(st.st_mode)) {
        saved = errno ? errno : EINVAL;
        close(fd);
        errno = saved;
        return -1;
    }
    return fd;
}

/* Open a close-on-exec log descriptor and take a shared liveness lock for
 * a broker or waiter. Direct detached launches acquire their output lock
 * separately in runtime/start.c. */
void backmux_supervisor_lock_log(const char *log_path) {
    if (!log_path || !*log_path) return;
    int fd = open(log_path, O_RDONLY | O_CLOEXEC | O_NOFOLLOW);
    if (fd >= 0 && flock(fd, LOCK_SH | LOCK_NB) != 0) close(fd);
}
