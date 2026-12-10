#include "backmux/config.h"
#include "backmux/core.h"
#include "sandbox_internal.h"

#ifdef __linux__
#include <sys/mount.h>

/* Only create mount target directories inside our private tmpfs mounts, never on host FS. */
static bool target_in_private_tmpfs(const struct backmux_sandbox_cfg *cfg, const char *target,
                                    char (*wsl_mps)[BACKMUX_PATH_MAX], int wsl_count) {
    if (backmux_sandbox_path_is_under(target, "/tmp") && strcmp(target, "/tmp") != 0) return true;
    for (int i = 0; i < cfg->tmpfs_count; i++) {
        if (backmux_sandbox_path_is_under(target, cfg->tmpfs[i]) && strcmp(target, cfg->tmpfs[i]) != 0) return true;
    }
    for (int i = 0; i < wsl_count; i++) {
        if (backmux_sandbox_path_is_under(target, wsl_mps[i]) && strcmp(target, wsl_mps[i]) != 0) return true;
    }
    return false;
}

static int ensure_target_safe(const struct backmux_sandbox_cfg *cfg, const char *target,
                              bool is_dir, char (*wsl_mps)[BACKMUX_PATH_MAX], int wsl_count,
                              char *err, size_t err_cap) {
    struct stat st;
    if (lstat(target, &st) == 0) {
        if (S_ISLNK(st.st_mode)) {
            backmux_sandbox_set_err(err, err_cap, "sandbox mount target '%s' must not be a symlink", target);
            errno = ELOOP;
            return -1;
        }
        return 0;
    }
    if (!target_in_private_tmpfs(cfg, target, wsl_mps, wsl_count)) {
        backmux_sandbox_set_err(err, err_cap, "sandbox mount target '%s' does not exist", target);
        errno = ENOENT;
        return -1;
    }
    if (is_dir) {
        if (backmux_sandbox_mkdir_p_tmpfs(target, 0755) != 0) {
            backmux_sandbox_set_err(err, err_cap, "failed to create tmpfs mount point '%s': %s",
                                    target, strerror(errno));
            return -1;
        }
        return 0;
    }
    char parent[BACKMUX_PATH_MAX];
    if (backmux_checked_snprintf(parent, sizeof(parent), "%s", target) != 0) {
        errno = ENAMETOOLONG;
        return -1;
    }
    char *slash = strrchr(parent, '/');
    if (slash && slash > parent) {
        *slash = '\0';
        if (backmux_sandbox_mkdir_p_tmpfs(parent, 0755) != 0) return -1;
    }
    int fd = open(target, O_WRONLY | O_CREAT | O_NOFOLLOW | O_CLOEXEC, 0600);
    if (fd < 0) return -1;
    close(fd);
    return 0;
}

static int hide_path(const char *path, bool allow_submounts, char *err, size_t err_cap) {
    if (!path || !path[0]) return 0;
    struct stat st;
    if (lstat(path, &st) != 0) return 0;
    if (S_ISDIR(st.st_mode)) {
        const char *opts = allow_submounts ? "size=64k,mode=0755" : "size=4k,nr_inodes=1,mode=0555";
        unsigned long flags = MS_NOSUID | MS_NODEV | MS_NOEXEC | (allow_submounts ? 0UL : MS_RDONLY);
        if (mount("tmpfs", path, "tmpfs", flags, opts) != 0) {
            backmux_sandbox_set_err(err, err_cap, "failed to hide directory '%s': %s", path, strerror(errno));
            return -1;
        }
    } else if (!S_ISLNK(st.st_mode)) {
        if (mount("/dev/null", path, NULL, MS_BIND, NULL) != 0) {
            backmux_sandbox_set_err(err, err_cap, "failed to hide file '%s': %s", path, strerror(errno));
            return -1;
        }
        unsigned long rf = MS_BIND | MS_REMOUNT | MS_RDONLY | backmux_sandbox_preserve_mount_flags(path);
        (void)mount(NULL, path, NULL, rf, NULL);
    }
    return 0;
}

static int hide_runtime_dirs(char *err, size_t err_cap) {
    /* If /etc/resolv.conf is a symlink resolving to a regular file under /run,
     * /var/run, or /mnt/wsl, pin that single file before hiding those dirs so
     * DNS resolution keeps working without exposing /run, /mnt/wsl, or /mnt/wslg. */
    int resolv_fd = -1;
    char resolv_real[BACKMUX_PATH_MAX];
    const char *resolv_root = NULL;
    resolv_real[0] = '\0';
    struct stat rst;
    if (lstat("/etc/resolv.conf", &rst) == 0 && S_ISLNK(rst.st_mode)) {
        char rp[PATH_MAX];
        if (realpath("/etc/resolv.conf", rp) != NULL) {
            struct stat tst;
            if (lstat(rp, &tst) == 0 && S_ISREG(tst.st_mode)) {
                if (backmux_sandbox_path_is_under(rp, "/run") && strcmp(rp, "/run") != 0) {
                    resolv_root = "/run";
                } else if (backmux_sandbox_path_is_under(rp, "/var/run") && strcmp(rp, "/var/run") != 0) {
                    resolv_root = "/var/run";
                } else if (backmux_sandbox_path_is_under(rp, "/mnt/wsl") && strcmp(rp, "/mnt/wsl") != 0) {
                    resolv_root = "/mnt/wsl";
                }
                if (resolv_root && backmux_checked_snprintf(resolv_real, sizeof(resolv_real), "%s", rp) == 0) {
                    resolv_fd = backmux_sandbox_open_nofollow(resolv_real, false);
                    if (resolv_fd < 0) resolv_root = NULL;
                } else {
                    resolv_root = NULL;
                }
            }
        }
    }

    int rc = 0;
    bool run_allow_sub = (resolv_root && strcmp(resolv_root, "/run") == 0);
    bool var_run_allow_sub = (resolv_root && strcmp(resolv_root, "/var/run") == 0);
    bool wsl_allow_sub = (resolv_root && strcmp(resolv_root, "/mnt/wsl") == 0);
    if (hide_path("/run", run_allow_sub, err, err_cap) != 0 ||
        hide_path("/var/run", var_run_allow_sub, err, err_cap) != 0 ||
        hide_path("/mnt/wslg", false, err, err_cap) != 0 ||
        hide_path("/mnt/wsl", wsl_allow_sub, err, err_cap) != 0) {
        rc = -1;
        goto out;
    }

    if (resolv_fd >= 0 && resolv_root) {
        char parent[BACKMUX_PATH_MAX];
        if (backmux_checked_snprintf(parent, sizeof(parent), "%s", resolv_real) != 0) {
            errno = ENAMETOOLONG;
            backmux_sandbox_set_err(err, err_cap, "resolv.conf target path too long");
            rc = -1;
            goto out;
        }
        char *slash = strrchr(parent, '/');
        if (slash && slash > parent) {
            *slash = '\0';
            if (backmux_sandbox_mkdir_p_tmpfs(parent, 0755) != 0) {
                backmux_sandbox_set_err(err, err_cap, "failed to create resolv.conf dir '%s': %s",
                                        parent, strerror(errno));
                rc = -1;
                goto out;
            }
        }
        int mfd = open(resolv_real, O_WRONLY | O_CREAT | O_NOFOLLOW | O_CLOEXEC, 0444);
        if (mfd < 0) {
            backmux_sandbox_set_err(err, err_cap, "failed to create resolv.conf mount point '%s': %s",
                                    resolv_real, strerror(errno));
            rc = -1;
            goto out;
        }
        close(mfd);
        char fd_path[64];
        snprintf(fd_path, sizeof(fd_path), "/proc/self/fd/%d", resolv_fd);
        if (mount(fd_path, resolv_real, NULL, MS_BIND, NULL) != 0) {
            backmux_sandbox_set_err(err, err_cap, "failed to bind-mount resolv.conf '%s': %s",
                                    resolv_real, strerror(errno));
            rc = -1;
            goto out;
        }
        unsigned long rf = MS_BIND | MS_REMOUNT | MS_RDONLY | backmux_sandbox_preserve_mount_flags(resolv_real);
        (void)mount(NULL, resolv_real, NULL, rf, NULL);
        (void)mount(NULL, resolv_root, NULL, MS_REMOUNT | MS_RDONLY | MS_NOSUID | MS_NODEV | MS_NOEXEC, NULL);
    }

    const char *xdg_rt = getenv("XDG_RUNTIME_DIR");
    if (xdg_rt && xdg_rt[0] == '/' &&
        !backmux_sandbox_path_is_under(xdg_rt, "/run") &&
        !backmux_sandbox_path_is_under(xdg_rt, "/var/run") &&
        !backmux_sandbox_path_is_under(xdg_rt, "/mnt/wslg") &&
        !backmux_sandbox_path_is_under(xdg_rt, "/mnt/wsl")) {
        if (hide_path(xdg_rt, false, err, err_cap) != 0) {
            rc = -1;
            goto out;
        }
    }

out:
    if (resolv_fd >= 0) {
        int saved = errno;
        close(resolv_fd);
        errno = saved;
    }
    return rc;
}

static bool has_mount_target_under(const struct backmux_sandbox_cfg *cfg, const char *prefix) {
    for (int i = 0; i < cfg->mount_count; i++) {
        if (backmux_sandbox_path_is_under(cfg->mounts[i].target, prefix)) return true;
    }
    return false;
}

static bool is_writable_target(const struct backmux_sandbox_cfg *cfg, const char *mp) {
    if (cfg->cwd[0] && strcmp(mp, cfg->cwd) == 0 && strcmp(mp, cfg->home) != 0) return true;
    for (int i = 0; i < cfg->mount_count; i++) {
        if (!cfg->mounts[i].read_only && strcmp(mp, cfg->mounts[i].target) == 0) return true;
    }
    for (int i = 0; i < cfg->rw_count; i++) {
        if (strcmp(mp, cfg->rw_paths[i]) == 0) return true;
    }
    return false;
}

int backmux_sandbox_linux_mounts(const struct backmux_sandbox_cfg *cfg,
                                 char *err, size_t err_cap) {
    char (*wsl_mps)[BACKMUX_PATH_MAX] = calloc(BACKMUX_SANDBOX_MAX_SCAN_MOUNTS, sizeof(*wsl_mps));
    char (*host_mps)[BACKMUX_PATH_MAX] = calloc(BACKMUX_SANDBOX_MAX_SCAN_MOUNTS, sizeof(*host_mps));
    if (!wsl_mps || !host_mps) {
        free(wsl_mps);
        free(host_mps);
        errno = ENOMEM;
        backmux_sandbox_set_err(err, err_cap, "out of memory scanning mountinfo");
        return -1;
    }
    int wsl_count = 0, host_count = 0;
    backmux_sandbox_scan_mountinfo(wsl_mps, &wsl_count, host_mps, &host_count);

    /* Pin cwd, home (when under /tmp), proxy bridge dir, and all -v host sources BEFORE hiding. */
    int cwd_fd = -1, home_fd = -1, bridge_fd = -1;
    bool tmp_cwd = cfg->cwd[0] && backmux_sandbox_path_is_under(cfg->cwd, "/tmp") && strcmp(cfg->cwd, "/tmp") != 0;
    bool tmp_home = cfg->home[0] && backmux_sandbox_path_is_under(cfg->home, "/tmp") && strcmp(cfg->home, "/tmp") != 0;
    if (tmp_cwd) cwd_fd = backmux_sandbox_open_nofollow(cfg->cwd, true);
    if (tmp_home) home_fd = backmux_sandbox_open_nofollow(cfg->home, true);
    if (cfg->proxy_bridge_dir[0]) {
        bridge_fd = backmux_sandbox_open_nofollow(cfg->proxy_bridge_dir, true);
        if (bridge_fd < 0) {
            backmux_sandbox_set_err(err, err_cap, "failed to open sandbox proxy bridge dir '%s': %s",
                                    cfg->proxy_bridge_dir, strerror(errno));
            if (cwd_fd >= 0) close(cwd_fd);
            if (home_fd >= 0) close(home_fd);
            free(wsl_mps);
            free(host_mps);
            return -1;
        }
    }

    int host_fds[BACKMUX_SANDBOX_MAX_MOUNTS];
    bool host_is_dir[BACKMUX_SANDBOX_MAX_MOUNTS];
    for (int i = 0; i < BACKMUX_SANDBOX_MAX_MOUNTS; i++) {
        host_fds[i] = -1;
        host_is_dir[i] = true;
    }
    int rc = 0;
    for (int i = 0; i < cfg->mount_count; i++) {
        host_fds[i] = backmux_sandbox_open_nofollow(cfg->mounts[i].host, false);
        if (host_fds[i] < 0) {
            backmux_sandbox_set_err(err, err_cap, "sandbox mount source '%s' rejected: %s",
                                    cfg->mounts[i].host, strerror(errno));
            rc = -1;
            goto cleanup;
        }
        struct stat st;
        if (fstat(host_fds[i], &st) != 0) {
            backmux_sandbox_set_err(err, err_cap, "failed to stat mount source '%s': %s",
                                    cfg->mounts[i].host, strerror(errno));
            rc = -1;
            goto cleanup;
        }
        host_is_dir[i] = S_ISDIR(st.st_mode);
    }

    /* 1. If HOME is outside /tmp, bind-mount it onto itself first so submounts survive HOME ro remount. */
    bool have_home = false;
    if (cfg->home[0] && !tmp_home && strcmp(cfg->home, "/") != 0) {
        struct stat hst;
        if (lstat(cfg->home, &hst) == 0 && S_ISDIR(hst.st_mode)) {
            if (mount(cfg->home, cfg->home, NULL, MS_BIND | MS_REC, NULL) != 0) {
                backmux_sandbox_set_err(err, err_cap, "failed to isolate HOME '%s': %s", cfg->home, strerror(errno));
                rc = -1;
                goto cleanup;
            }
            have_home = true;
        }
    }

    /* 2. Hide /run (and /var/run if real dir), XDG_RUNTIME_DIR, and WSL 9p/drvfs mounts. */
    if (hide_runtime_dirs(err, err_cap) != 0) {
        rc = -1;
        goto cleanup;
    }
    for (int i = 0; i < wsl_count; i++) {
        if (strcmp(wsl_mps[i], "/mnt/wsl") == 0 || strcmp(wsl_mps[i], "/mnt/wslg") == 0) continue;
        bool allow_sub = has_mount_target_under(cfg, wsl_mps[i]);
        if (hide_path(wsl_mps[i], allow_sub, err, err_cap) != 0) {
            rc = -1;
            goto cleanup;
        }
    }

    /* 3. Private /dev/shm and /tmp. */
    struct stat shm_st;
    if (lstat("/dev/shm", &shm_st) == 0 && S_ISDIR(shm_st.st_mode)) {
        if (mount("tmpfs", "/dev/shm", "tmpfs", MS_NOSUID | MS_NODEV, "mode=1777") != 0) {
            backmux_sandbox_set_err(err, err_cap, "failed to mount private /dev/shm: %s", strerror(errno));
            rc = -1;
            goto cleanup;
        }
    }
    if (mount("tmpfs", "/tmp", "tmpfs", MS_NOSUID | MS_NODEV, "mode=1777") != 0) {
        backmux_sandbox_set_err(err, err_cap, "failed to mount private /tmp: %s", strerror(errno));
        rc = -1;
        goto cleanup;
    }

    /* Restore HOME and/or cwd when located inside /tmp (in our private tmpfs, never host FS). */
    if (tmp_home && home_fd >= 0) {
        char fd_path[64];
        snprintf(fd_path, sizeof(fd_path), "/proc/self/fd/%d", home_fd);
        if (backmux_sandbox_mkdir_p_tmpfs(cfg->home, 0755) != 0 ||
            mount(fd_path, cfg->home, NULL, MS_BIND | MS_REC, NULL) != 0) {
            backmux_sandbox_set_err(err, err_cap, "failed to expose HOME '%s': %s", cfg->home, strerror(errno));
            rc = -1;
            goto cleanup;
        }
        have_home = true;
    }
    if (tmp_cwd && cwd_fd >= 0 && (!tmp_home || !backmux_sandbox_path_is_under(cfg->cwd, cfg->home))) {
        char fd_path[64];
        snprintf(fd_path, sizeof(fd_path), "/proc/self/fd/%d", cwd_fd);
        if (backmux_sandbox_mkdir_p_tmpfs(cfg->cwd, 0755) != 0 ||
            mount(fd_path, cfg->cwd, NULL, MS_BIND | MS_REC, NULL) != 0) {
            backmux_sandbox_set_err(err, err_cap, "failed to expose cwd '%s': %s", cfg->cwd, strerror(errno));
            rc = -1;
            goto cleanup;
        }
    }

    /* 4. Hide store, config, vault, and user Docker socket dirs. */
    for (int i = 0; i < cfg->hidden_count; i++) {
        if (hide_path(cfg->hidden_paths[i], false, err, err_cap) != 0) {
            rc = -1;
            goto cleanup;
        }
    }
    if (cfg->home[0] && strcmp(cfg->home, "/") != 0) {
        char docker_run[BACKMUX_PATH_MAX];
        if (backmux_checked_snprintf(docker_run, sizeof(docker_run), "%s/.docker/run", cfg->home) == 0) {
            if (hide_path(docker_run, false, err, err_cap) != 0) {
                rc = -1;
                goto cleanup;
            }
        }
    }

    /* 4a. Mount pinned host proxy bridge dir inside private /tmp/.backmux-net. */
    if (bridge_fd >= 0) {
        char fd_path[64];
        snprintf(fd_path, sizeof(fd_path), "/proc/self/fd/%d", bridge_fd);
        if (backmux_sandbox_mkdir_p_tmpfs(BACKMUX_SANDBOX_NET_BRIDGE_DIR, 0700) != 0 ||
            mount(fd_path, BACKMUX_SANDBOX_NET_BRIDGE_DIR, NULL, MS_BIND, NULL) != 0) {
            backmux_sandbox_set_err(err, err_cap, "failed to mount sandbox proxy bridge: %s", strerror(errno));
            rc = -1;
            goto cleanup;
        }
    }

    /* 5. Mount each --tmpfs target. */
    for (int i = 0; i < cfg->tmpfs_count; i++) {
        if (strcmp(cfg->tmpfs[i], "/tmp") == 0) continue;
        if (ensure_target_safe(cfg, cfg->tmpfs[i], true, wsl_mps, wsl_count, err, err_cap) != 0 ||
            mount("tmpfs", cfg->tmpfs[i], "tmpfs", MS_NOSUID | MS_NODEV, "mode=1777") != 0) {
            if (!err[0]) backmux_sandbox_set_err(err, err_cap, "failed to mount --tmpfs '%s': %s",
                                                 cfg->tmpfs[i], strerror(errno));
            rc = -1;
            goto cleanup;
        }
    }

    /* 6. Bind-mount each -v HOST:PATH[:ro] from pinned O_NOFOLLOW fd. */
    for (int i = 0; i < cfg->mount_count; i++) {
        const struct backmux_sandbox_mount *m = &cfg->mounts[i];
        char fd_path[64];
        snprintf(fd_path, sizeof(fd_path), "/proc/self/fd/%d", host_fds[i]);
        if (ensure_target_safe(cfg, m->target, host_is_dir[i], wsl_mps, wsl_count, err, err_cap) != 0 ||
            mount(fd_path, m->target, NULL, MS_BIND | MS_REC, NULL) != 0) {
            if (!err[0]) backmux_sandbox_set_err(err, err_cap, "failed to bind-mount '%s' -> '%s': %s",
                                                 m->host, m->target, strerror(errno));
            rc = -1;
            goto cleanup;
        }
        if (m->read_only) {
            unsigned long rf = MS_BIND | MS_REMOUNT | MS_RDONLY | backmux_sandbox_preserve_mount_flags(m->target);
            if (mount(NULL, m->target, NULL, rf, NULL) != 0) {
                backmux_sandbox_set_err(err, err_cap, "failed to remount '%s' read-only: %s",
                                        m->target, strerror(errno));
                rc = -1;
                goto cleanup;
            }
        }
    }
    for (int i = 0; i < wsl_count; i++) {
        if (strcmp(wsl_mps[i], "/mnt/wsl") == 0 || strcmp(wsl_mps[i], "/mnt/wslg") == 0) continue;
        if (has_mount_target_under(cfg, wsl_mps[i])) {
            (void)mount(NULL, wsl_mps[i], NULL, MS_REMOUNT | MS_RDONLY | MS_NOSUID | MS_NODEV | MS_NOEXEC, NULL);
        }
    }

    /* 7. Bind-mount writable cwd (distinct from HOME and /tmp) and rw_paths onto themselves. */
    if (cfg->cwd[0] && strcmp(cfg->cwd, "/") != 0 && strcmp(cfg->cwd, "/tmp") != 0 &&
        (!have_home || strcmp(cfg->cwd, cfg->home) != 0)) {
        if (!tmp_cwd || (tmp_home && backmux_sandbox_path_is_under(cfg->cwd, cfg->home))) {
            if (mount(cfg->cwd, cfg->cwd, NULL, MS_BIND | MS_REC, NULL) != 0) {
                backmux_sandbox_set_err(err, err_cap, "failed to bind-mount cwd '%s': %s", cfg->cwd, strerror(errno));
                rc = -1;
                goto cleanup;
            }
        }
    }
    /* 7a. Project tmpfs_root harness folders (ephemeral tmpfs with host configs ro and state rw). */
    if (backmux_sandbox_linux_tmpfs_roots(cfg, err, err_cap) != 0) {
        rc = -1;
        goto cleanup;
    }
    for (int i = 0; i < cfg->rw_count; i++) {
        if (backmux_sandbox_is_under_tmpfs_root(cfg, cfg->rw_paths[i])) continue;
        struct stat rst;
        if (cfg->rw_paths[i][0] && lstat(cfg->rw_paths[i], &rst) == 0 && !S_ISLNK(rst.st_mode)) {
            unsigned long bflags = S_ISDIR(rst.st_mode) ? (MS_BIND | MS_REC) : MS_BIND;
            if (mount(cfg->rw_paths[i], cfg->rw_paths[i], NULL, bflags, NULL) != 0) {
                backmux_sandbox_set_err(err, err_cap, "failed to bind-mount rw path '%s': %s",
                                        cfg->rw_paths[i], strerror(errno));
                rc = -1;
                goto cleanup;
            }
        }
    }

    /* 8. Default HOME read-only (submounts like cwd / writable -v / rw_paths remain rw). */
    if (have_home) {
        unsigned long hrf = MS_BIND | MS_REMOUNT | MS_RDONLY | backmux_sandbox_preserve_mount_flags(cfg->home);
        if (mount(NULL, cfg->home, NULL, hrf, NULL) != 0) {
            backmux_sandbox_set_err(err, err_cap, "failed to remount HOME '%s' read-only: %s",
                                    cfg->home, strerror(errno));
            rc = -1;
            goto cleanup;
        }
    }

    /* 9. --read-only: remount '/' and non-virtual host mounts read-only at the VFS layer. */
    if (cfg->read_only) {
        unsigned long rrf = MS_BIND | MS_REMOUNT | MS_RDONLY | backmux_sandbox_preserve_mount_flags("/");
        if (mount(NULL, "/", NULL, rrf, NULL) != 0) {
            backmux_sandbox_set_err(err, err_cap, "failed to remount '/' read-only: %s", strerror(errno));
            rc = -1;
            goto cleanup;
        }
        for (int i = 0; i < host_count; i++) {
            if (is_writable_target(cfg, host_mps[i])) continue;
            if (have_home && strcmp(host_mps[i], cfg->home) == 0) continue;
            unsigned long mrf = MS_BIND | MS_REMOUNT | MS_RDONLY | backmux_sandbox_preserve_mount_flags(host_mps[i]);
            (void)mount(NULL, host_mps[i], NULL, mrf, NULL);
        }
    }

    if (cfg->cwd[0] && chdir(cfg->cwd) != 0) {
        backmux_sandbox_set_err(err, err_cap, "failed to chdir to '%s' in sandbox: %s", cfg->cwd, strerror(errno));
        rc = -1;
    }

cleanup:
    {
        int saved = errno;
        if (cwd_fd >= 0) close(cwd_fd);
        if (home_fd >= 0) close(home_fd);
        if (bridge_fd >= 0) close(bridge_fd);
        for (int i = 0; i < cfg->mount_count; i++) {
            if (host_fds[i] >= 0) close(host_fds[i]);
        }
        free(wsl_mps);
        free(host_mps);
        errno = saved;
    }
    return rc;
}

#else
typedef int backmux_sandbox_linux_mounts_unused_t;
#endif /* __linux__ */
