/* sandbox_linux_git_priv.c - private writable copy staging for Linux git mounts. */
#include "backmux/config.h"
#include "backmux/core.h"
#include "sandbox_internal.h"

#ifdef __linux__

#include <dirent.h>
#include <sys/mount.h>

#define GIT_COPY_MAX_FILE_BYTES (1024 * 1024)
#define GIT_COPY_MAX_FILES 256

int backmux_sandbox_git_open_nofollow_read(const char *path, bool want_dir,
                                           struct stat *st_out) {
    int pfd = backmux_sandbox_open_nofollow(path, want_dir);
    if (pfd < 0) return -1;
    struct stat st;
    if (fstat(pfd, &st) != 0 ||
        (want_dir ? !S_ISDIR(st.st_mode) : !S_ISREG(st.st_mode))) {
        close(pfd);
        errno = EPERM;
        return -1;
    }
    char proc_path[64];
    snprintf(proc_path, sizeof(proc_path), "/proc/self/fd/%d", pfd);
    int flags = O_RDONLY | O_CLOEXEC | (want_dir ? O_DIRECTORY : 0);
    int rfd = open(proc_path, flags);
    int saved = errno;
    close(pfd);
    if (rfd < 0) {
        errno = saved;
        return -1;
    }
    if (st_out) *st_out = st;
    return rfd;
}

int backmux_sandbox_git_read_small_text(const char *path, char *buf, size_t cap) {
    int rfd = backmux_sandbox_git_open_nofollow_read(path, false, NULL);
    if (rfd < 0) return -1;
    ssize_t n = read(rfd, buf, cap - 1);
    int saved = errno;
    close(rfd);
    if (n < 0) {
        errno = saved;
        return -1;
    }
    buf[n] = '\0';
    while (n > 0 && (buf[n - 1] == '\n' || buf[n - 1] == '\r' || buf[n - 1] == ' ')) {
        buf[--n] = '\0';
    }
    return 0;
}

static int copy_fd_to_file(int src_fd, const char *dst_path, mode_t mode) {
    int dfd = open(dst_path, O_WRONLY | O_CREAT | O_EXCL | O_NOFOLLOW | O_CLOEXEC,
                   (mode & 0777) | 0600);
    if (dfd < 0) return -1;
    char buf[8192];
    size_t total = 0;
    for (;;) {
        ssize_t n = read(src_fd, buf, sizeof(buf));
        if (n < 0) {
            if (errno == EINTR) continue;
            close(dfd);
            return -1;
        }
        if (n == 0) break;
        if (total + (size_t)n > GIT_COPY_MAX_FILE_BYTES) {
            close(dfd);
            errno = EFBIG;
            return -1;
        }
        for (size_t off = 0; off < (size_t)n;) {
            ssize_t w = write(dfd, buf + off, (size_t)n - off);
            if (w < 0) {
                if (errno == EINTR) continue;
                close(dfd);
                return -1;
            }
            off += (size_t)w;
        }
        total += (size_t)n;
    }
    (void)fchmod(dfd, (mode & 0777) | 0600);
    return close(dfd);
}

static void copy_dir_contents(int src_dfd, const char *dst_dir,
                              int depth, int *files_left) {
    if (depth > 4 || *files_left <= 0) return;
    int dup_fd = fcntl(src_dfd, F_DUPFD_CLOEXEC, 3);
    if (dup_fd < 0) return;
    DIR *d = fdopendir(dup_fd);
    if (!d) {
        close(dup_fd);
        return;
    }
    struct dirent *de;
    while (*files_left > 0 && (de = readdir(d)) != NULL) {
        if (strcmp(de->d_name, ".") == 0 || strcmp(de->d_name, "..") == 0) continue;
        struct stat st;
        if (fstatat(src_dfd, de->d_name, &st, AT_SYMLINK_NOFOLLOW) != 0) continue;
        char child_dst[BACKMUX_PATH_MAX];
        if (backmux_checked_snprintf(child_dst, sizeof(child_dst),
                                     "%s/%s", dst_dir, de->d_name) != 0) {
            continue;
        }
        if (S_ISREG(st.st_mode)) {
            int rfd = openat(src_dfd, de->d_name, O_RDONLY | O_NOFOLLOW | O_CLOEXEC);
            if (rfd >= 0) {
                if (copy_fd_to_file(rfd, child_dst, st.st_mode) == 0) (*files_left)--;
                close(rfd);
            }
        } else if (S_ISDIR(st.st_mode)) {
            int sub_fd = openat(src_dfd, de->d_name,
                                O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC);
            if (sub_fd >= 0) {
                if (mkdir(child_dst, (st.st_mode & 0777) | 0700) == 0) {
                    copy_dir_contents(sub_fd, child_dst, depth + 1, files_left);
                }
                close(sub_fd);
            }
        }
    }
    closedir(d);
}

int backmux_sandbox_git_mount_private_file(const char *stage_dir, int *counter,
                                           const char *host_path, const char *newroot,
                                           char *err, size_t err_cap) {
    struct stat st;
    if (lstat(host_path, &st) != 0) {
        if (errno == ENOENT || errno == ENOTDIR) return 0;
        backmux_sandbox_set_err(err, err_cap, "failed to stat '%s': %s",
                                host_path, strerror(errno));
        return -1;
    }
    if (!S_ISREG(st.st_mode)) return 0;
    int rfd = backmux_sandbox_git_open_nofollow_read(host_path, false, &st);
    if (rfd < 0) {
        backmux_sandbox_set_err(err, err_cap, "failed to open '%s': %s",
                                host_path, strerror(errno));
        return -1;
    }
    char sfile[BACKMUX_PATH_MAX];
    char dst[BACKMUX_PATH_MAX];
    int idx = (*counter)++;
    if (backmux_checked_snprintf(sfile, sizeof(sfile), "%s/f_%d", stage_dir, idx) != 0 ||
        backmux_sandbox_join_newroot(newroot, host_path, dst, sizeof(dst)) != 0) {
        close(rfd);
        backmux_sandbox_set_err(err, err_cap, "git path too long: '%s'", host_path);
        return -1;
    }
    int c_rc = copy_fd_to_file(rfd, sfile, st.st_mode);
    int saved = errno;
    close(rfd);
    if (c_rc != 0) {
        errno = saved;
        backmux_sandbox_set_err(err, err_cap, "failed to copy '%s': %s",
                                host_path, strerror(saved));
        return -1;
    }
    return backmux_sandbox_bind_mount_path(sfile, dst, false, err, err_cap);
}

static void record_created_git_dir(const char *newroot, const char *host_path) {
    char manifest[BACKMUX_PATH_MAX];
    if (backmux_checked_snprintf(manifest, sizeof(manifest), "%s.gitdirs", newroot) != 0) return;
    int fd = open(manifest, O_WRONLY | O_CREAT | O_APPEND | O_NOFOLLOW | O_CLOEXEC, 0600);
    if (fd < 0) return;
    char line[BACKMUX_PATH_MAX + 2];
    int n = snprintf(line, sizeof(line), "%s\n", host_path);
    if (n > 0 && (size_t)n < sizeof(line)) {
        ssize_t w = write(fd, line, (size_t)n);
        (void)w;
    }
    close(fd);
}

int backmux_sandbox_git_mount_private_dir(const char *host_path, const char *newroot,
                                          char *err, size_t err_cap) {
    struct stat st;
    int src_fd = -1;
    if (lstat(host_path, &st) != 0) {
        if (errno != ENOENT) {
            if (errno == ENOTDIR) return 0;
            backmux_sandbox_set_err(err, err_cap, "failed to stat '%s': %s",
                                    host_path, strerror(errno));
            return -1;
        }
        /* Create an empty directory so a missing host hooks/info dir gets an
         * isolated tmpfs mount and the agent cannot create host hooks. Record
         * it outside newroot so backmux_sandbox_home_cleanup rmdirs it on exit. */
        if (mkdir(host_path, 0700) == 0) {
            record_created_git_dir(newroot, host_path);
        } else if (errno != EEXIST) {
            if (errno == EROFS || errno == EACCES) return 0;
            backmux_sandbox_set_err(err, err_cap, "failed to create '%s': %s",
                                    host_path, strerror(errno));
            return -1;
        }
        if (lstat(host_path, &st) != 0 || !S_ISDIR(st.st_mode)) return 0;
    } else if (!S_ISDIR(st.st_mode)) {
        return 0;
    } else {
        src_fd = backmux_sandbox_git_open_nofollow_read(host_path, true, NULL);
    }

    char dst[BACKMUX_PATH_MAX];
    if (backmux_sandbox_join_newroot(newroot, host_path, dst, sizeof(dst)) != 0) {
        if (src_fd >= 0) close(src_fd);
        backmux_sandbox_set_err(err, err_cap, "git path too long: '%s'", host_path);
        return -1;
    }
    if (mount("tmpfs", dst, "tmpfs", MS_NOSUID | MS_NODEV, "mode=0755,size=16m") != 0) {
        int saved = errno;
        if (src_fd >= 0) close(src_fd);
        errno = saved;
        backmux_sandbox_set_err(err, err_cap, "failed to mount private tmpfs over '%s': %s",
                                host_path, strerror(saved));
        return -1;
    }
    if (src_fd >= 0) {
        int files_left = GIT_COPY_MAX_FILES;
        copy_dir_contents(src_fd, dst, 0, &files_left);
        close(src_fd);
    }
    return 0;
}

#else
typedef int backmux_sandbox_linux_git_priv_unused_t;
#endif /* __linux__ */
