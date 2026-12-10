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
        const char *opts = allow_submounts ? "size=64k,mode=0755" : "size=4k,nr_inodes=1,mode=000";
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

static bool has_mount_target_under(const struct backmux_sandbox_cfg *cfg, const char *prefix) {
    for (int i = 0; i < cfg->mount_count; i++) {
        if (backmux_sandbox_path_is_under(cfg->mounts[i].target, prefix)) return true;
    }
    return false;
}

static bool is_under_any_tmpfs_root(const struct backmux_sandbox_cfg *cfg, const char *p) {
    for (int i = 0; i < cfg->tmpfs_root_count; i++) {
        if (backmux_sandbox_path_is_under(p, cfg->tmpfs_roots[i]) && strcmp(p, cfg->tmpfs_roots[i]) != 0) {
            return true;
        }
    }
    return false;
}

static bool is_rw_path_exact(const struct backmux_sandbox_cfg *cfg, const char *p) {
    for (int i = 0; i < cfg->rw_count; i++) {
        if (strcmp(cfg->rw_paths[i], p) == 0) return true;
    }
    return false;
}

#define MAX_TMPFS_ROOT_ENTRIES 128

struct root_proj_entry {
    char name[NAME_MAX + 1];
    int fd;
    bool is_dir;
    bool is_rw;
};

static int mount_tmpfs_root_projection(const struct backmux_sandbox_cfg *cfg, const char *root,
                                       char *err, size_t err_cap) {
    int dir_fd = open(root, O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC);
    if (dir_fd < 0) return 0;
    int dup_fd = dup(dir_fd);
    if (dup_fd < 0) {
        close(dir_fd);
        return -1;
    }
    DIR *d = fdopendir(dup_fd);
    if (!d) {
        close(dup_fd);
        close(dir_fd);
        return -1;
    }
    struct root_proj_entry *ents = calloc(MAX_TMPFS_ROOT_ENTRIES, sizeof(*ents));
    if (!ents) {
        closedir(d);
        close(dir_fd);
        errno = ENOMEM;
        return -1;
    }
    int n = 0;
    struct dirent *de;
    while ((de = readdir(d)) != NULL && n < MAX_TMPFS_ROOT_ENTRIES) {
        if (strcmp(de->d_name, ".") == 0 || strcmp(de->d_name, "..") == 0) continue;
        struct stat st;
        if (fstatat(dir_fd, de->d_name, &st, AT_SYMLINK_NOFOLLOW) != 0) continue;
        if (!S_ISDIR(st.st_mode) && !S_ISREG(st.st_mode)) continue;
        int efd = openat(dir_fd, de->d_name, O_PATH | O_NOFOLLOW | O_CLOEXEC);
        if (efd < 0) continue;
        char full[BACKMUX_PATH_MAX];
        snprintf(full, sizeof(full), "%s/%s", root, de->d_name);
        snprintf(ents[n].name, sizeof(ents[n].name), "%s", de->d_name);
        ents[n].fd = efd;
        ents[n].is_dir = S_ISDIR(st.st_mode);
        ents[n].is_rw = is_rw_path_exact(cfg, full);
        n++;
    }
    closedir(d);
    close(dir_fd);

    int rc = 0;
    if (mount("tmpfs", root, "tmpfs", MS_NOSUID | MS_NODEV, "mode=0700") != 0) {
        backmux_sandbox_set_err(err, err_cap, "failed to mount tmpfs over harness root '%s': %s",
                                root, strerror(errno));
        rc = -1;
        goto out;
    }
    for (int i = 0; i < n; i++) {
        char dst[BACKMUX_PATH_MAX], src[64];
        if (backmux_checked_snprintf(dst, sizeof(dst), "%s/%s", root, ents[i].name) != 0) continue;
        snprintf(src, sizeof(src), "/proc/self/fd/%d", ents[i].fd);
        if (ents[i].is_dir) {
            if (mkdir(dst, 0700) != 0 && errno != EEXIST) { rc = -1; goto out; }
        } else {
            int f = open(dst, O_WRONLY | O_CREAT | O_EXCL | O_NOFOLLOW | O_CLOEXEC, 0600);
            if (f < 0) { rc = -1; goto out; }
            close(f);
        }
        unsigned long bflags = ents[i].is_dir ? (MS_BIND | MS_REC) : MS_BIND;
        if (mount(src, dst, NULL, bflags, NULL) != 0) {
            backmux_sandbox_set_err(err, err_cap, "failed to project harness entry '%s': %s", dst, strerror(errno));
            rc = -1;
            goto out;
        }
        if (!ents[i].is_rw) {
            unsigned long rf = MS_BIND | MS_REMOUNT | MS_RDONLY | backmux_sandbox_preserve_mount_flags(dst);
            if (mount(NULL, dst, NULL, rf, NULL) != 0) {
                backmux_sandbox_set_err(err, err_cap, "failed to lock harness entry '%s' read-only: %s",
                                        dst, strerror(errno));
                rc = -1;
                goto out;
            }
        }
    }
out:
    for (int i = 0; i < n; i++) close(ents[i].fd);
    free(ents);
    return rc;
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

    /* Pin cwd, home (when under /tmp), and all -v host sources with O_NOFOLLOW BEFORE hiding. */
    int cwd_fd = -1, home_fd = -1;
    bool tmp_cwd = cfg->cwd[0] && backmux_sandbox_path_is_under(cfg->cwd, "/tmp") && strcmp(cfg->cwd, "/tmp") != 0;
    bool tmp_home = cfg->home[0] && backmux_sandbox_path_is_under(cfg->home, "/tmp") && strcmp(cfg->home, "/tmp") != 0;
    if (tmp_cwd) cwd_fd = backmux_sandbox_open_nofollow(cfg->cwd, true);
    if (tmp_home) home_fd = backmux_sandbox_open_nofollow(cfg->home, true);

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

    /* 2. Hide WSL interop (/run/WSL + all 9p/drvfs mounts) and D-Bus runtime dirs (/run/user + XDG_RUNTIME_DIR). */
    if (hide_path("/run/WSL", false, err, err_cap) != 0 ||
        hide_path("/run/user", false, err, err_cap) != 0) {
        rc = -1;
        goto cleanup;
    }
    const char *xdg_rt = getenv("XDG_RUNTIME_DIR");
    if (xdg_rt && xdg_rt[0] == '/' && !backmux_sandbox_path_is_under(xdg_rt, "/run/user")) {
        if (hide_path(xdg_rt, false, err, err_cap) != 0) {
            rc = -1;
            goto cleanup;
        }
    }
    for (int i = 0; i < wsl_count; i++) {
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

    /* 4. Hide store, config, and vault paths. */
    for (int i = 0; i < cfg->hidden_count; i++) {
        if (hide_path(cfg->hidden_paths[i], false, err, err_cap) != 0) {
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
    for (int i = 0; i < cfg->tmpfs_root_count; i++) {
        if (mount_tmpfs_root_projection(cfg, cfg->tmpfs_roots[i], err, err_cap) != 0) {
            rc = -1;
            goto cleanup;
        }
    }
    for (int i = 0; i < cfg->rw_count; i++) {
        if (is_under_any_tmpfs_root(cfg, cfg->rw_paths[i])) continue;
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
