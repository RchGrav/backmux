#include "backmux/config.h"
#include "backmux/core.h"
#include "sandbox_internal.h"

#ifdef __linux__
#include <sys/mount.h>
#include <sys/syscall.h>

static int mount_system_dir_ro(const char *newroot, const char *path, bool required,
                               char *err, size_t err_cap) {
    struct stat st;
    if (lstat(path, &st) != 0) {
        if (!required && errno == ENOENT) return 0;
        backmux_sandbox_set_err(err, err_cap, "required system path '%s' missing: %s",
                                path, strerror(errno));
        return -1;
    }
    if (!S_ISDIR(st.st_mode)) {
        if (!required) return 0;
        errno = ENOTDIR;
        backmux_sandbox_set_err(err, err_cap, "required system path '%s' is not a directory", path);
        return -1;
    }
    char dst[BACKMUX_PATH_MAX];
    if (backmux_sandbox_join_newroot(newroot, path, dst, sizeof(dst)) != 0) return -1;
    return backmux_sandbox_bind_mount_path(path, dst, true, err, err_cap);
}

static int mount_symlink_or_dir_ro(const char *newroot, const char *path,
                                   char *err, size_t err_cap) {
    struct stat st;
    if (lstat(path, &st) != 0) return 0;
    char dst[BACKMUX_PATH_MAX];
    if (backmux_sandbox_join_newroot(newroot, path, dst, sizeof(dst)) != 0) return -1;
    if (S_ISLNK(st.st_mode)) {
        char target[BACKMUX_PATH_MAX];
        ssize_t n = readlink(path, target, sizeof(target) - 1);
        if (n <= 0) return 0;
        target[n] = '\0';
        if (symlink(target, dst) != 0) {
            backmux_sandbox_set_err(err, err_cap, "failed to recreate symlink '%s': %s",
                                    path, strerror(errno));
            return -1;
        }
        return 0;
    }
    if (S_ISDIR(st.st_mode)) {
        return backmux_sandbox_bind_mount_path(path, dst, true, err, err_cap);
    }
    return 0;
}

/* When /etc/resolv.conf is a symlink pointing outside /etc, /usr, and /run
 * (for example /mnt/wsl/resolv.conf), project /etc onto a read-only tmpfs
 * with resolv.conf bind-mounted directly from the pinned regular file so
 * /mnt never needs to exist in newroot. */
static int mount_etc_with_pinned_resolv(const char *newroot, int resolv_fd,
                                        char *err, size_t err_cap) {
    char dst_etc[BACKMUX_PATH_MAX];
    if (backmux_sandbox_join_newroot(newroot, "/etc", dst_etc, sizeof(dst_etc)) != 0 ||
        backmux_sandbox_mkdir_p(dst_etc, 0755) != 0) {
        backmux_sandbox_set_err(err, err_cap, "failed to create newroot /etc: %s", strerror(errno));
        return -1;
    }
    if (mount("tmpfs", dst_etc, "tmpfs", MS_NOSUID | MS_NODEV, "mode=0755,size=1m") != 0) {
        backmux_sandbox_set_err(err, err_cap, "failed to mount tmpfs for /etc: %s", strerror(errno));
        return -1;
    }
    DIR *d = opendir("/etc");
    if (!d) {
        backmux_sandbox_set_err(err, err_cap, "failed to open /etc: %s", strerror(errno));
        return -1;
    }
    int rc = 0;
    struct dirent *de;
    while ((de = readdir(d)) != NULL) {
        if (strcmp(de->d_name, ".") == 0 || strcmp(de->d_name, "..") == 0) continue;
        char dst[BACKMUX_PATH_MAX];
        if (backmux_checked_snprintf(dst, sizeof(dst), "%s/%s", dst_etc, de->d_name) != 0) continue;
        if (strcmp(de->d_name, "resolv.conf") == 0) {
            if (backmux_sandbox_bind_mount_fd(resolv_fd, false, dst, true, err, err_cap) != 0) {
                rc = -1;
                break;
            }
            continue;
        }
        char src[BACKMUX_PATH_MAX];
        if (backmux_checked_snprintf(src, sizeof(src), "/etc/%s", de->d_name) != 0) continue;
        struct stat st;
        if (lstat(src, &st) != 0) continue;
        if (S_ISLNK(st.st_mode)) {
            char target[BACKMUX_PATH_MAX];
            ssize_t n = readlink(src, target, sizeof(target) - 1);
            if (n > 0) {
                target[n] = '\0';
                if (symlink(target, dst) != 0 && errno != EEXIST) {
                    backmux_sandbox_set_err(err, err_cap, "failed to recreate /etc/%s symlink: %s",
                                            de->d_name, strerror(errno));
                    rc = -1;
                    break;
                }
            }
        } else if (S_ISDIR(st.st_mode) || S_ISREG(st.st_mode)) {
            if (backmux_sandbox_bind_mount_path(src, dst, true, err, err_cap) != 0) {
                rc = -1;
                break;
            }
        }
    }
    closedir(d);
    if (rc == 0) {
        (void)mount(NULL, dst_etc, NULL, MS_REMOUNT | MS_RDONLY | MS_NOSUID | MS_NODEV, NULL);
    }
    return rc;
}

static int mount_etc_and_run(const char *newroot, char *err, size_t err_cap) {
    int resolv_fd = -1;
    char resolv_run_rel[BACKMUX_PATH_MAX] = "";
    bool project_etc = false;

    struct stat rst;
    if (lstat("/etc/resolv.conf", &rst) == 0 && S_ISLNK(rst.st_mode)) {
        char rp[PATH_MAX];
        if (realpath("/etc/resolv.conf", rp) != NULL) {
            struct stat tst;
            if (lstat(rp, &tst) == 0 && S_ISREG(tst.st_mode)) {
                if (backmux_sandbox_path_is_under(rp, "/run") && strcmp(rp, "/run") != 0) {
                    resolv_fd = backmux_sandbox_open_nofollow(rp, false);
                    if (resolv_fd >= 0) snprintf(resolv_run_rel, sizeof(resolv_run_rel), "%s", rp);
                } else if (backmux_sandbox_path_is_under(rp, "/var/run") && strcmp(rp, "/var/run") != 0) {
                    resolv_fd = backmux_sandbox_open_nofollow(rp, false);
                    if (resolv_fd >= 0) {
                        snprintf(resolv_run_rel, sizeof(resolv_run_rel), "/run%s", rp + 8);
                    }
                } else if (!backmux_sandbox_path_is_under(rp, "/etc") &&
                           !backmux_sandbox_path_is_under(rp, "/usr")) {
                    resolv_fd = backmux_sandbox_open_nofollow(rp, false);
                    if (resolv_fd >= 0) project_etc = true;
                }
            }
        }
    }

    int rc = 0;
    if (project_etc && resolv_fd >= 0) {
        rc = mount_etc_with_pinned_resolv(newroot, resolv_fd, err, err_cap);
    } else {
        rc = mount_system_dir_ro(newroot, "/etc", true, err, err_cap);
    }
    if (rc != 0) goto out;

    char dst_run[BACKMUX_PATH_MAX];
    if (backmux_sandbox_join_newroot(newroot, "/run", dst_run, sizeof(dst_run)) != 0 ||
        backmux_sandbox_mkdir_p(dst_run, 0755) != 0) {
        backmux_sandbox_set_err(err, err_cap, "failed to create /run: %s", strerror(errno));
        rc = -1;
        goto out;
    }
    if (resolv_fd >= 0 && resolv_run_rel[0]) {
        if (mount("tmpfs", dst_run, "tmpfs", MS_NOSUID | MS_NODEV | MS_NOEXEC, "mode=0755,size=64k") != 0) {
            backmux_sandbox_set_err(err, err_cap, "failed to mount /run tmpfs: %s", strerror(errno));
            rc = -1;
            goto out;
        }
        char dst_res[BACKMUX_PATH_MAX];
        if (backmux_sandbox_join_newroot(newroot, resolv_run_rel, dst_res, sizeof(dst_res)) != 0 ||
            backmux_sandbox_bind_mount_fd(resolv_fd, false, dst_res, true, err, err_cap) != 0) {
            rc = -1;
            goto out;
        }
        if (mount(NULL, dst_run, NULL, MS_REMOUNT | MS_RDONLY | MS_NOSUID | MS_NODEV | MS_NOEXEC, NULL) != 0) {
            backmux_sandbox_set_err(err, err_cap, "failed to lock /run read-only: %s", strerror(errno));
            rc = -1;
            goto out;
        }
    } else {
        if (mount("tmpfs", dst_run, "tmpfs",
                  MS_RDONLY | MS_NOSUID | MS_NODEV | MS_NOEXEC, "mode=0555,size=4k,nr_inodes=1") != 0) {
            backmux_sandbox_set_err(err, err_cap, "failed to mount read-only /run: %s", strerror(errno));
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

static int mount_minimal_dev(const char *newroot, char *err, size_t err_cap) {
    char dst_dev[BACKMUX_PATH_MAX];
    if (backmux_sandbox_join_newroot(newroot, "/dev", dst_dev, sizeof(dst_dev)) != 0 ||
        backmux_sandbox_mkdir_p(dst_dev, 0755) != 0 ||
        mount("tmpfs", dst_dev, "tmpfs", MS_NOSUID | MS_NOEXEC, "mode=0755,size=1m") != 0) {
        backmux_sandbox_set_err(err, err_cap, "failed to mount minimal /dev: %s", strerror(errno));
        return -1;
    }

    static const char *const devs[] = {"null", "zero", "full", "random", "urandom", "tty"};
    for (size_t i = 0; i < sizeof(devs) / sizeof(devs[0]); i++) {
        char src[64], dst[BACKMUX_PATH_MAX];
        snprintf(src, sizeof(src), "/dev/%s", devs[i]);
        if (backmux_checked_snprintf(dst, sizeof(dst), "%s/%s", dst_dev, devs[i]) != 0) return -1;
        int fd = open(dst, O_WRONLY | O_CREAT | O_NOFOLLOW | O_CLOEXEC, 0666);
        if (fd < 0) {
            backmux_sandbox_set_err(err, err_cap, "failed to create %s: %s", src, strerror(errno));
            return -1;
        }
        close(fd);
        if (mount(src, dst, NULL, MS_BIND, NULL) != 0) {
            backmux_sandbox_set_err(err, err_cap, "failed to bind-mount %s: %s", src, strerror(errno));
            return -1;
        }
    }

    /* Fresh devpts instance — host /dev/pts is never exposed. */
    char dst_pts[BACKMUX_PATH_MAX], dst_ptmx[BACKMUX_PATH_MAX];
    if (backmux_checked_snprintf(dst_pts, sizeof(dst_pts), "%s/pts", dst_dev) != 0 ||
        backmux_checked_snprintf(dst_ptmx, sizeof(dst_ptmx), "%s/ptmx", dst_dev) != 0) return -1;
    if (mkdir(dst_pts, 0755) != 0 ||
        mount("devpts", dst_pts, "devpts", MS_NOSUID | MS_NOEXEC, "newinstance,ptmxmode=0666,mode=0620") != 0 ||
        symlink("pts/ptmx", dst_ptmx) != 0) {
        backmux_sandbox_set_err(err, err_cap, "failed to mount private /dev/pts: %s", strerror(errno));
        return -1;
    }

    static const struct { const char *name; const char *target; } links[] = {
        {"fd", "/proc/self/fd"},
        {"stdin", "/proc/self/fd/0"},
        {"stdout", "/proc/self/fd/1"},
        {"stderr", "/proc/self/fd/2"},
    };
    for (size_t i = 0; i < sizeof(links) / sizeof(links[0]); i++) {
        char lpath[BACKMUX_PATH_MAX];
        if (backmux_checked_snprintf(lpath, sizeof(lpath), "%s/%s", dst_dev, links[i].name) != 0 ||
            symlink(links[i].target, lpath) != 0) {
            backmux_sandbox_set_err(err, err_cap, "failed to create /dev/%s symlink: %s",
                                    links[i].name, strerror(errno));
            return -1;
        }
    }

    char dst_shm[BACKMUX_PATH_MAX];
    if (backmux_checked_snprintf(dst_shm, sizeof(dst_shm), "%s/shm", dst_dev) != 0 ||
        mkdir(dst_shm, 01777) != 0 ||
        mount("tmpfs", dst_shm, "tmpfs", MS_NOSUID | MS_NODEV, "mode=1777") != 0) {
        backmux_sandbox_set_err(err, err_cap, "failed to mount private /dev/shm: %s", strerror(errno));
        return -1;
    }
    return 0;
}

static int mount_toolchains_ro(const struct backmux_sandbox_cfg *cfg,
                               const char *newroot, char *err, size_t err_cap) {
    if (!cfg->home[0]) return 0;
    for (size_t i = 0; backmux_toolchain_paths_lines[i]; i++) {
        char buf[512];
        snprintf(buf, sizeof(buf), "%s", backmux_toolchain_paths_lines[i]);
        char *hash = strchr(buf, '#');
        if (hash) *hash = '\0';
        char *p = buf;
        while (*p && isspace((unsigned char)*p)) p++;
        size_t len = strlen(p);
        while (len > 0 && isspace((unsigned char)p[len - 1])) p[--len] = '\0';
        if (len == 0) continue;

        bool want_dir = false;
        const char *rel = NULL;
        if (strncmp(p, "dir ~/", 6) == 0 && p[6]) {
            want_dir = true;
            rel = p + 6;
        } else if (strncmp(p, "file ~/", 7) == 0 && p[7]) {
            want_dir = false;
            rel = p + 7;
        } else {
            continue;
        }

        char host_path[BACKMUX_PATH_MAX], dst_path[BACKMUX_PATH_MAX];
        if (backmux_checked_snprintf(host_path, sizeof(host_path), "%s/%s", cfg->home, rel) != 0 ||
            backmux_sandbox_join_newroot(newroot, host_path, dst_path, sizeof(dst_path)) != 0) {
            continue;
        }
        int fd = backmux_sandbox_open_nofollow(host_path, want_dir);
        if (fd < 0) continue; /* optional: skip absent or symlinked host toolchain paths */
        struct stat st;
        if (fstat(fd, &st) != 0 || (want_dir ? !S_ISDIR(st.st_mode) : !S_ISREG(st.st_mode))) {
            close(fd);
            continue;
        }
        int rc = backmux_sandbox_bind_mount_fd(fd, want_dir, dst_path, true, err, err_cap);
        int saved = errno;
        close(fd);
        if (rc != 0) {
            errno = saved;
            return -1;
        }
    }
    return 0;
}

static int mount_tmp_and_var(const char *newroot, char *err, size_t err_cap) {
    char p[BACKMUX_PATH_MAX];
    if (backmux_sandbox_join_newroot(newroot, "/tmp", p, sizeof(p)) != 0 ||
        backmux_sandbox_mkdir_p(p, 01777) != 0 ||
        mount("tmpfs", p, "tmpfs", MS_NOSUID | MS_NODEV, "mode=1777") != 0) {
        backmux_sandbox_set_err(err, err_cap, "failed to mount private /tmp: %s", strerror(errno));
        return -1;
    }
    if (backmux_sandbox_join_newroot(newroot, "/var/tmp", p, sizeof(p)) != 0 ||
        backmux_sandbox_mkdir_p(p, 01777) != 0 ||
        mount("tmpfs", p, "tmpfs", MS_NOSUID | MS_NODEV, "mode=1777") != 0) {
        backmux_sandbox_set_err(err, err_cap, "failed to mount private /var/tmp: %s", strerror(errno));
        return -1;
    }
    if (backmux_sandbox_join_newroot(newroot, "/var/run", p, sizeof(p)) != 0 ||
        symlink("/run", p) != 0) {
        backmux_sandbox_set_err(err, err_cap, "failed to create /var/run symlink: %s", strerror(errno));
        return -1;
    }
    return 0;
}

int backmux_sandbox_linux_root(const struct backmux_sandbox_cfg *cfg,
                               const char *private_home,
                               const char *newroot_mp,
                               const char *exec_path,
                               char *const *argv,
                               bool with_pidns,
                               char *err, size_t err_cap) {
    if (!private_home || !private_home[0] || !newroot_mp || !newroot_mp[0]) {
        errno = EINVAL;
        backmux_sandbox_set_err(err, err_cap, "missing private sandbox root or HOME directory");
        return -1;
    }
    if (mount("tmpfs", newroot_mp, "tmpfs", MS_NOSUID | MS_NODEV, "mode=0755,size=32m") != 0 ||
        mount(NULL, newroot_mp, NULL, MS_PRIVATE, NULL) != 0) {
        backmux_sandbox_set_err(err, err_cap, "failed to mount private newroot tmpfs: %s", strerror(errno));
        return -1;
    }

    /* 1. Read-only system directories and usrmerge symlinks. */
    if (mount_system_dir_ro(newroot_mp, "/usr", true, err, err_cap) != 0 ||
        mount_etc_and_run(newroot_mp, err, err_cap) != 0 ||
        mount_system_dir_ro(newroot_mp, "/opt", false, err, err_cap) != 0 ||
        mount_system_dir_ro(newroot_mp, "/snap", false, err, err_cap) != 0 ||
        mount_system_dir_ro(newroot_mp, "/nix", false, err, err_cap) != 0) {
        return -1;
    }
    static const char *const root_links[] = {"/bin", "/sbin", "/lib", "/lib64", "/lib32", "/libx32"};
    for (size_t i = 0; i < sizeof(root_links) / sizeof(root_links[0]); i++) {
        if (mount_symlink_or_dir_ro(newroot_mp, root_links[i], err, err_cap) != 0) return -1;
    }

    /* 2. /proc, /dev, /tmp, /var/tmp, /var/run. With a PID namespace, a fresh /proc is
     * mounted now, while the host's /proc is still visible: Linux 6.1 and 6.8 refuse a
     * proc mount in a user namespace that can see no other one (after step 7). */
    char dst_proc[BACKMUX_PATH_MAX];
    if (backmux_sandbox_join_newroot(newroot_mp, "/proc", dst_proc, sizeof(dst_proc)) != 0 ||
        mkdir(dst_proc, 0555) != 0) {
        backmux_sandbox_set_err(err, err_cap, "failed to create /proc mount point: %s", strerror(errno));
        return -1;
    }
    if (with_pidns ? mount("proc", dst_proc, "proc", MS_NOSUID | MS_NOEXEC | MS_NODEV, NULL) != 0
                   : mount("/proc", dst_proc, NULL, MS_BIND | MS_REC, NULL) != 0) {
        backmux_sandbox_set_err(err, err_cap, "failed to %s /proc: %s", with_pidns ? "mount private" : "bind-mount",
                                strerror(errno));
        return -1;
    }
    if (mount_minimal_dev(newroot_mp, err, err_cap) != 0 ||
        mount_tmp_and_var(newroot_mp, err, err_cap) != 0) {
        return -1;
    }

    /* 2a. Mount host proxy bridge directory into private /tmp/.backmux-net (remounted RO by PID 1). */
    if (cfg->proxy_bridge_dir[0]) {
        char dst_bridge[BACKMUX_PATH_MAX];
        if (backmux_sandbox_join_newroot(newroot_mp, BACKMUX_SANDBOX_NET_BRIDGE_DIR,
                                         dst_bridge, sizeof(dst_bridge)) != 0 ||
            backmux_sandbox_mkdir_p(dst_bridge, 0700) != 0 ||
            backmux_sandbox_bind_mount_path(cfg->proxy_bridge_dir, dst_bridge, false, err, err_cap) != 0) {
            return -1;
        }
    }

    /* 3. Private disk-backed HOME + read-only toolchains + matched harness folders. */
    char dst_home[BACKMUX_PATH_MAX] = "";
    if (cfg->home[0]) {
        if (backmux_sandbox_join_newroot(newroot_mp, cfg->home, dst_home, sizeof(dst_home)) != 0 ||
            backmux_sandbox_bind_mount_path(private_home, dst_home, false, err, err_cap) != 0) {
            return -1;
        }
        if (mount_toolchains_ro(cfg, newroot_mp, err, err_cap) != 0) return -1;
    }
    if (backmux_sandbox_linux_tmpfs_roots(cfg, newroot_mp, err, err_cap) != 0) return -1;
    if (backmux_sandbox_linux_rw_roots(cfg, newroot_mp, err, err_cap) != 0) return -1;
    for (int i = 0; i < cfg->rw_count; i++) {
        if (backmux_sandbox_is_under_tmpfs_root(cfg, cfg->rw_paths[i]) ||
            backmux_sandbox_is_under_rw_root(cfg, cfg->rw_paths[i])) continue;
        if (!cfg->rw_paths[i][0]) continue;
        char dst[BACKMUX_PATH_MAX];
        if (backmux_sandbox_join_newroot(newroot_mp, cfg->rw_paths[i], dst, sizeof(dst)) != 0 ||
            backmux_sandbox_bind_mount_path(cfg->rw_paths[i], dst, false, err, err_cap) != 0) {
            return -1;
        }
    }

    /* 4. Working directory (and git worktree / linked worktree metadata) + launched program. */
    char mounted_root[BACKMUX_PATH_MAX] = "";
    if (backmux_sandbox_linux_mount_cwd_and_git(cfg, newroot_mp, mounted_root, sizeof(mounted_root),
                                                err, err_cap) != 0) {
        return -1;
    }
    if (backmux_sandbox_linux_mount_exec(cfg, newroot_mp, mounted_root, exec_path, argv,
                                         err, err_cap) != 0) {
        return -1;
    }

    /* 5. User --tmpfs and -v HOST:TARGET[:ro] mounts. */
    for (int i = 0; i < cfg->tmpfs_count; i++) {
        if (strcmp(cfg->tmpfs[i], "/tmp") == 0) continue;
        char dst[BACKMUX_PATH_MAX];
        if (backmux_sandbox_join_newroot(newroot_mp, cfg->tmpfs[i], dst, sizeof(dst)) != 0 ||
            backmux_sandbox_mkdir_p(dst, 01777) != 0 ||
            mount("tmpfs", dst, "tmpfs", MS_NOSUID | MS_NODEV, "mode=1777") != 0) {
            backmux_sandbox_set_err(err, err_cap, "failed to mount --tmpfs '%s': %s",
                                    cfg->tmpfs[i], strerror(errno));
            return -1;
        }
    }
    for (int i = 0; i < cfg->mount_count; i++) {
        const struct backmux_sandbox_mount *m = &cfg->mounts[i];
        char dst[BACKMUX_PATH_MAX];
        if (backmux_sandbox_join_newroot(newroot_mp, m->target, dst, sizeof(dst)) != 0) {
            backmux_sandbox_set_err(err, err_cap, "sandbox mount target too long: '%s'", m->target);
            return -1;
        }
        if (backmux_sandbox_bind_mount_path(m->host, dst, m->read_only, err, err_cap) != 0) {
            return -1;
        }
    }

    /* 6. Under --read-only, lock private HOME read-only (submounts stay as configured). */
    if (cfg->read_only && dst_home[0]) {
        unsigned long rf = MS_BIND | MS_REMOUNT | MS_RDONLY | backmux_sandbox_preserve_mount_flags(dst_home);
        if (mount(NULL, dst_home, NULL, rf, NULL) != 0) {
            backmux_sandbox_set_err(err, err_cap, "failed to remount sandbox HOME read-only: %s",
                                    strerror(errno));
            return -1;
        }
    }

    /* 7. Switch to the allow-listed root and detach the host root completely. */
    char oldroot[BACKMUX_PATH_MAX];
    if (backmux_sandbox_join_newroot(newroot_mp, "/.oldroot", oldroot, sizeof(oldroot)) != 0 ||
        mkdir(oldroot, 0700) != 0) {
        backmux_sandbox_set_err(err, err_cap, "failed to create /.oldroot: %s", strerror(errno));
        return -1;
    }
    if (syscall(SYS_pivot_root, newroot_mp, oldroot) != 0) {
        backmux_sandbox_set_err(err, err_cap, "pivot_root failed: %s", strerror(errno));
        return -1;
    }
    if (chdir("/") != 0) {
        backmux_sandbox_set_err(err, err_cap, "chdir('/') after pivot_root failed: %s", strerror(errno));
        return -1;
    }
    if (umount2("/.oldroot", MNT_DETACH) != 0) {
        backmux_sandbox_set_err(err, err_cap, "umount2('/.oldroot') failed: %s", strerror(errno));
        return -1;
    }
    (void)rmdir("/.oldroot");
    (void)mount(NULL, "/", NULL, MS_REMOUNT | MS_RDONLY | MS_NOSUID | MS_NODEV, NULL);

    if (cfg->cwd[0] && chdir(cfg->cwd) != 0) {
        backmux_sandbox_set_err(err, err_cap, "failed to chdir to '%s' in sandbox: %s",
                                cfg->cwd, strerror(errno));
        return -1;
    }
    return 0;
}

#else
typedef int backmux_sandbox_linux_root_unused_t;
#endif /* __linux__ */
