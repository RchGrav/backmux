#include "backmux/config.h"
#include "backmux/core.h"
#include "sandbox_internal.h"

#ifdef __linux__
#include <sched.h>
#include <sys/mount.h>
#include <sys/statvfs.h>

static const char *userns_apparmor_msg(void) {
    return "sandbox requires unprivileged user namespaces (unshare failed: Permission denied). "
           "On Ubuntu 24.04+, kernel.apparmor_restrict_unprivileged_userns=1 blocks unprivileged "
           "user namespaces; install the Backmux AppArmor profile to allow userns for backmux";
}

static int write_proc_file(const char *path, const char *data, bool ignore_enoent) {
    int fd = open(path, O_WRONLY | O_CLOEXEC);
    if (fd < 0) {
        if (ignore_enoent && errno == ENOENT) return 0;
        return -1;
    }
    size_t len = strlen(data);
    ssize_t n = write(fd, data, len);
    int saved = errno;
    close(fd);
    if (n != (ssize_t)len) {
        errno = (n < 0) ? saved : EIO;
        return -1;
    }
    return 0;
}

static int mkdir_p(const char *path, mode_t mode) {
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

static int ensure_mount_target(const char *target, bool is_dir) {
    struct stat st;
    if (stat(target, &st) == 0) return 0;
    if (is_dir) return mkdir_p(target, 0755);
    char parent[BACKMUX_PATH_MAX];
    if (backmux_checked_snprintf(parent, sizeof(parent), "%s", target) != 0) {
        errno = ENAMETOOLONG;
        return -1;
    }
    char *slash = strrchr(parent, '/');
    if (slash && slash > parent) {
        *slash = '\0';
        if (mkdir_p(parent, 0755) != 0) return -1;
    }
    int fd = open(target, O_WRONLY | O_CREAT | O_CLOEXEC, 0600);
    if (fd < 0) return -1;
    close(fd);
    return 0;
}

static unsigned long preserve_mount_flags(const char *path) {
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

static bool is_under_tmp(const char *p) {
    return p && (strncmp(p, "/tmp/", 5) == 0 || strcmp(p, "/tmp") == 0);
}

static int hide_one_path(const char *path, char *err, size_t err_cap) {
    if (!path || !path[0]) return 0;
    struct stat st;
    if (stat(path, &st) != 0) return 0; /* absent path needs no hiding */
    if (S_ISDIR(st.st_mode)) {
        if (mount("tmpfs", path, "tmpfs", MS_RDONLY | MS_NOSUID | MS_NODEV | MS_NOEXEC,
                  "size=4k,nr_inodes=1,mode=000") != 0) {
            backmux_sandbox_set_err(err, err_cap, "failed to hide directory '%s': %s", path, strerror(errno));
            return -1;
        }
    } else {
        if (mount("/dev/null", path, NULL, MS_BIND, NULL) != 0) {
            backmux_sandbox_set_err(err, err_cap, "failed to hide file '%s': %s", path, strerror(errno));
            return -1;
        }
        unsigned long rf = MS_BIND | MS_REMOUNT | MS_RDONLY | preserve_mount_flags(path);
        (void)mount(NULL, path, NULL, rf, NULL);
    }
    return 0;
}

static int apply_mounts(const struct backmux_sandbox_cfg *cfg, char *err, size_t err_cap) {
    /* Pin cwd and any -v host paths located inside /tmp before /tmp is overmounted. */
    int cwd_fd = -1;
    bool restore_tmp_cwd = cfg->cwd[0] && strncmp(cfg->cwd, "/tmp/", 5) == 0;
    if (restore_tmp_cwd) {
        cwd_fd = open(cfg->cwd, O_RDONLY | O_DIRECTORY | O_CLOEXEC);
    }
    int host_fds[BACKMUX_SANDBOX_MAX_MOUNTS];
    bool host_is_dir[BACKMUX_SANDBOX_MAX_MOUNTS];
    for (int i = 0; i < BACKMUX_SANDBOX_MAX_MOUNTS; i++) {
        host_fds[i] = -1;
        host_is_dir[i] = true;
    }
    for (int i = 0; i < cfg->mount_count; i++) {
        struct stat st;
        if (stat(cfg->mounts[i].host, &st) != 0) {
            int saved = errno;
            backmux_sandbox_set_err(err, err_cap, "sandbox mount host '%s' not accessible: %s",
                                    cfg->mounts[i].host, strerror(saved));
            if (cwd_fd >= 0) close(cwd_fd);
            for (int j = 0; j < i; j++) if (host_fds[j] >= 0) close(host_fds[j]);
            errno = saved;
            return -1;
        }
        host_is_dir[i] = S_ISDIR(st.st_mode);
        if (is_under_tmp(cfg->mounts[i].host)) {
            host_fds[i] = open(cfg->mounts[i].host, O_PATH | O_CLOEXEC);
        }
    }

    int rc = 0;
    /* 1. Hide store, config, and vault paths. */
    for (int i = 0; i < cfg->hidden_count; i++) {
        if (hide_one_path(cfg->hidden_paths[i], err, err_cap) != 0) {
            rc = -1;
            goto cleanup;
        }
    }

    /* 2. Mount private tmpfs on /tmp. */
    if (mount("tmpfs", "/tmp", "tmpfs", MS_NOSUID | MS_NODEV, "mode=1777") != 0) {
        backmux_sandbox_set_err(err, err_cap, "failed to mount private /tmp: %s", strerror(errno));
        rc = -1;
        goto cleanup;
    }

    /* Restore cwd if it lives inside /tmp so the working directory remains writable. */
    if (restore_tmp_cwd && cwd_fd >= 0) {
        char fd_path[64];
        snprintf(fd_path, sizeof(fd_path), "/proc/self/fd/%d", cwd_fd);
        if (mkdir_p(cfg->cwd, 0755) != 0 ||
            mount(fd_path, cfg->cwd, NULL, MS_BIND | MS_REC, NULL) != 0 ||
            chdir(cfg->cwd) != 0) {
            backmux_sandbox_set_err(err, err_cap, "failed to expose cwd '%s' in sandbox: %s",
                                    cfg->cwd, strerror(errno));
            rc = -1;
            goto cleanup;
        }
    }

    /* 3. Mount each --tmpfs target. */
    for (int i = 0; i < cfg->tmpfs_count; i++) {
        if (strcmp(cfg->tmpfs[i], "/tmp") == 0) continue;
        if (ensure_mount_target(cfg->tmpfs[i], true) != 0 ||
            mount("tmpfs", cfg->tmpfs[i], "tmpfs", MS_NOSUID | MS_NODEV, "mode=1777") != 0) {
            backmux_sandbox_set_err(err, err_cap, "failed to mount --tmpfs '%s': %s",
                                    cfg->tmpfs[i], strerror(errno));
            rc = -1;
            goto cleanup;
        }
    }

    /* 4. Bind-mount each -v HOST:PATH[:ro]. */
    for (int i = 0; i < cfg->mount_count; i++) {
        const struct backmux_sandbox_mount *m = &cfg->mounts[i];
        char src_buf[64];
        const char *src = m->host;
        if (host_fds[i] >= 0) {
            snprintf(src_buf, sizeof(src_buf), "/proc/self/fd/%d", host_fds[i]);
            src = src_buf;
        }
        if (ensure_mount_target(m->target, host_is_dir[i]) != 0 ||
            mount(src, m->target, NULL, MS_BIND | MS_REC, NULL) != 0) {
            backmux_sandbox_set_err(err, err_cap, "failed to bind-mount '%s' -> '%s': %s",
                                    m->host, m->target, strerror(errno));
            rc = -1;
            goto cleanup;
        }
        if (m->read_only) {
            unsigned long rf = MS_BIND | MS_REMOUNT | MS_RDONLY | preserve_mount_flags(m->target);
            if (mount(NULL, m->target, NULL, rf, NULL) != 0) {
                backmux_sandbox_set_err(err, err_cap, "failed to remount '%s' read-only: %s",
                                        m->target, strerror(errno));
                rc = -1;
                goto cleanup;
            }
        }
    }

cleanup:
    {
        int saved = errno;
        if (cwd_fd >= 0) close(cwd_fd);
        for (int i = 0; i < cfg->mount_count; i++) {
            if (host_fds[i] >= 0) close(host_fds[i]);
        }
        errno = saved;
    }
    return rc;
}

static int apply_linux(const struct backmux_sandbox_cfg *cfg, int keep_fd,
                       char *err, size_t err_cap) {
    if (!cfg || !cfg->enabled) return 0;
    if (backmux_sandbox_validate_cfg(cfg, err, err_cap) != 0) {
        errno = EINVAL;
        return -1;
    }

#ifdef BACKMUX_TESTING
    const char *no_userns = getenv("BACKMUX_TEST_NO_USERNS");
    if (no_userns && no_userns[0]) {
        errno = EPERM;
        backmux_sandbox_set_err(err, err_cap, "%s", userns_apparmor_msg());
        return -1;
    }
#endif

    uid_t orig_uid = geteuid();
    gid_t orig_gid = getegid();

    /* User + mount namespaces are mandatory; never fall back to Landlock/seccomp alone. */
    int ns_flags = CLONE_NEWUSER | CLONE_NEWNS;
    if (!cfg->network[0] || strcmp(cfg->network, "none") == 0) {
        ns_flags |= CLONE_NEWNET;
    }
    if (unshare(ns_flags) != 0) {
        int saved = errno;
        if (saved == EPERM || saved == EACCES) {
            backmux_sandbox_set_err(err, err_cap, "%s", userns_apparmor_msg());
        } else {
            backmux_sandbox_set_err(err, err_cap,
                                    "sandbox requires user and mount namespaces (unshare failed: %s)",
                                    strerror(saved));
        }
        errno = saved;
        return -1;
    }

    char map_buf[64];
    if (write_proc_file("/proc/self/setgroups", "deny", true) != 0) {
        backmux_sandbox_set_err(err, err_cap, "failed to write /proc/self/setgroups: %s", strerror(errno));
        return -1;
    }
    snprintf(map_buf, sizeof(map_buf), "%u %u 1\n", (unsigned)orig_uid, (unsigned)orig_uid);
    if (write_proc_file("/proc/self/uid_map", map_buf, false) != 0) {
        backmux_sandbox_set_err(err, err_cap, "failed to write /proc/self/uid_map: %s", strerror(errno));
        return -1;
    }
    snprintf(map_buf, sizeof(map_buf), "%u %u 1\n", (unsigned)orig_gid, (unsigned)orig_gid);
    if (write_proc_file("/proc/self/gid_map", map_buf, false) != 0) {
        backmux_sandbox_set_err(err, err_cap, "failed to write /proc/self/gid_map: %s", strerror(errno));
        return -1;
    }

    if (mount(NULL, "/", NULL, MS_REC | MS_PRIVATE, NULL) != 0) {
        backmux_sandbox_set_err(err, err_cap, "failed to make mounts private: %s", strerror(errno));
        return -1;
    }

    if (apply_mounts(cfg, err, err_cap) != 0) return -1;
    if (backmux_sandbox_linux_landlock(cfg, err, err_cap) != 0) return -1;

    backmux_sandbox_close_extra_fds(keep_fd);
    backmux_sandbox_filter_env();

    if (backmux_sandbox_linux_seccomp(err, err_cap) != 0) return -1;
    return 0;
}

int backmux_sandbox_apply(const struct backmux_sandbox_cfg *cfg,
                          char *err, size_t err_cap) {
    return apply_linux(cfg, cfg ? cfg->keep_fd : -1, err, err_cap);
}

int backmux_sandbox_exec(const struct backmux_sandbox_cfg *cfg, int keep_fd,
                         const char *exec_path, char *const *argv,
                         char *err, size_t err_cap) {
    if (apply_linux(cfg, keep_fd, err, err_cap) != 0) return -1;
    if (exec_path && *exec_path) {
        execv(exec_path, argv);
    } else {
        execvp(argv[0], argv);
    }
    return -1;
}

#else
typedef int backmux_sandbox_linux_unused_t;
#endif /* __linux__ */
