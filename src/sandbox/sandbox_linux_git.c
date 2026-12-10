#include "backmux/config.h"
#include "backmux/core.h"
#include "sandbox_internal.h"

#ifdef __linux__

#include <dirent.h>
#include <sys/mount.h>

#define GIT_COPY_MAX_FILE_BYTES (1024 * 1024)
#define GIT_COPY_MAX_FILES 256
#define GIT_WALK_MAX_DEPTH 8

static int open_nofollow_read(const char *path, bool want_dir, struct stat *st_out) {
    int pfd = backmux_sandbox_open_nofollow(path, want_dir);
    if (pfd < 0) return -1;
    struct stat st;
    if (fstat(pfd, &st) != 0 || (want_dir ? !S_ISDIR(st.st_mode) : !S_ISREG(st.st_mode))) {
        close(pfd); errno = EPERM; return -1;
    }
    char proc_path[64];
    snprintf(proc_path, sizeof(proc_path), "/proc/self/fd/%d", pfd);
    int rfd = open(proc_path, O_RDONLY | O_CLOEXEC | (want_dir ? O_DIRECTORY : 0));
    int saved = errno;
    close(pfd);
    if (rfd < 0) { errno = saved; return -1; }
    if (st_out) *st_out = st;
    return rfd;
}

static int read_small_text_nofollow(const char *path, char *buf, size_t cap) {
    int rfd = open_nofollow_read(path, false, NULL);
    if (rfd < 0) return -1;
    ssize_t n = read(rfd, buf, cap - 1);
    int saved = errno;
    close(rfd);
    if (n < 0) { errno = saved; return -1; }
    buf[n] = '\0';
    while (n > 0 && (buf[n - 1] == '\n' || buf[n - 1] == '\r' || buf[n - 1] == ' ')) buf[--n] = '\0';
    return 0;
}

static int resolve_rel_or_abs(const char *base_dir, const char *raw, char *out, size_t cap) {
    char joined[BACKMUX_PATH_MAX], resolved[PATH_MAX];
    int rc = raw[0] == '/'
        ? backmux_checked_snprintf(joined, sizeof(joined), "%s", raw)
        : backmux_checked_snprintf(joined, sizeof(joined), "%s/%s", base_dir, raw);
    if (rc != 0 || !realpath(joined, resolved)) return -1;
    return backmux_checked_snprintf(out, cap, "%s", resolved) == 0 ? 0 : -1;
}

static int copy_fd_to_file(int src_fd, const char *dst_path, mode_t mode) {
    int dfd = open(dst_path, O_WRONLY | O_CREAT | O_EXCL | O_NOFOLLOW | O_CLOEXEC, (mode & 0777) | 0600);
    if (dfd < 0) return -1;
    char buf[8192];
    size_t total = 0;
    for (;;) {
        ssize_t n = read(src_fd, buf, sizeof(buf));
        if (n < 0) { if (errno == EINTR) continue; close(dfd); return -1; }
        if (n == 0) break;
        if (total + (size_t)n > GIT_COPY_MAX_FILE_BYTES) { close(dfd); errno = EFBIG; return -1; }
        for (size_t off = 0; off < (size_t)n;) {
            ssize_t w = write(dfd, buf + off, (size_t)n - off);
            if (w < 0) { if (errno == EINTR) continue; close(dfd); return -1; }
            off += (size_t)w;
        }
        total += (size_t)n;
    }
    (void)fchmod(dfd, (mode & 0777) | 0600);
    return close(dfd);
}

static void copy_dir_contents(int src_dfd, const char *dst_dir, int depth, int *files_left) {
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
        if (!strcmp(de->d_name, ".") || !strcmp(de->d_name, "..")) continue;
        struct stat st;
        if (fstatat(src_dfd, de->d_name, &st, AT_SYMLINK_NOFOLLOW) != 0) continue;
        char child_dst[BACKMUX_PATH_MAX];
        if (backmux_checked_snprintf(child_dst, sizeof(child_dst), "%s/%s", dst_dir, de->d_name) != 0) continue;
        if (S_ISREG(st.st_mode)) {
            int rfd = openat(src_dfd, de->d_name, O_RDONLY | O_NOFOLLOW | O_CLOEXEC);
            if (rfd >= 0) {
                if (copy_fd_to_file(rfd, child_dst, st.st_mode) == 0) (*files_left)--;
                close(rfd);
            }
        } else if (S_ISDIR(st.st_mode)) {
            int sub_fd = openat(src_dfd, de->d_name, O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC);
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

static void record_git_placeholder(const char *newroot, char kind, const char *host_path) {
    char manifest[BACKMUX_PATH_MAX];
    if (backmux_checked_snprintf(manifest, sizeof(manifest), "%s.gitph", newroot) != 0) return;
    int fd = open(manifest, O_WRONLY | O_CREAT | O_APPEND | O_NOFOLLOW | O_CLOEXEC, 0600);
    if (fd < 0) return;
    char line[BACKMUX_PATH_MAX + 8];
    int n = snprintf(line, sizeof(line), "%c %s\n", kind, host_path);
    if (n > 0 && (size_t)n < sizeof(line)) {
        ssize_t w = write(fd, line, (size_t)n);
        (void)w;
    }
    close(fd);
}

static int mount_private_file_copy(const char *stage_dir, int *counter,
                                   const char *host_path, const char *newroot,
                                   const char *placeholder_content, char placeholder_kind,
                                   char *err, size_t err_cap) {
    struct stat st;
    if (lstat(host_path, &st) != 0) {
        if (errno != ENOENT) {
            if (errno == ENOTDIR) return 0;
            backmux_sandbox_set_err(err, err_cap, "failed to stat '%s': %s", host_path, strerror(errno));
            return -1;
        }
        if (!placeholder_content) return 0;
        int pfd = open(host_path, O_WRONLY | O_CREAT | O_EXCL | O_NOFOLLOW | O_CLOEXEC, 0600);
        if (pfd < 0) {
            if (errno == EROFS || errno == EACCES) return 0;
            if (errno != EEXIST) {
                backmux_sandbox_set_err(err, err_cap, "failed to create placeholder '%s': %s",
                                        host_path, strerror(errno));
                return -1;
            }
        } else {
            size_t plen = strlen(placeholder_content);
            if (plen > 0) {
                ssize_t w = write(pfd, placeholder_content, plen);
                (void)w;
            }
            close(pfd);
            record_git_placeholder(newroot, placeholder_kind, host_path);
        }
        if (lstat(host_path, &st) != 0 || !S_ISREG(st.st_mode)) return 0;
    }
    if (!S_ISREG(st.st_mode)) return 0;
    int rfd = open_nofollow_read(host_path, false, &st);
    if (rfd < 0) {
        backmux_sandbox_set_err(err, err_cap, "failed to open '%s': %s", host_path, strerror(errno));
        return -1;
    }
    char sfile[BACKMUX_PATH_MAX], dst[BACKMUX_PATH_MAX];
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
        backmux_sandbox_set_err(err, err_cap, "failed to copy '%s': %s", host_path, strerror(saved));
        return -1;
    }
    return backmux_sandbox_bind_mount_path(sfile, dst, false, err, err_cap);
}

static int mount_private_dir_copy(const char *host_path, const char *newroot,
                                  char *err, size_t err_cap) {
    struct stat st;
    int src_fd = -1;
    if (lstat(host_path, &st) != 0) {
        if (errno != ENOENT) {
            if (errno == ENOTDIR) return 0;
            backmux_sandbox_set_err(err, err_cap, "failed to stat '%s': %s", host_path, strerror(errno));
            return -1;
        }
        /* Create an empty placeholder dir so a missing host hooks/info dir gets
         * an isolated tmpfs mount and the agent cannot create host hooks. */
        if (mkdir(host_path, 0700) != 0 && errno != EEXIST) {
            if (errno == EROFS || errno == EACCES) return 0;
            backmux_sandbox_set_err(err, err_cap, "failed to create placeholder '%s': %s",
                                    host_path, strerror(errno));
            return -1;
        }
        if (lstat(host_path, &st) != 0 || !S_ISDIR(st.st_mode)) return 0;
    } else if (!S_ISDIR(st.st_mode)) {
        return 0;
    } else {
        src_fd = open_nofollow_read(host_path, true, NULL);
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

static int protect_git_dir_private(const char *stage_dir, int *counter,
                                   const char *newroot, const char *git_dir,
                                   bool protect_wt_links, char *err, size_t err_cap) {
    char p[BACKMUX_PATH_MAX];
    if (backmux_checked_snprintf(p, sizeof(p), "%s/config", git_dir) == 0 &&
        mount_private_file_copy(stage_dir, counter, p, newroot, NULL, 0, err, err_cap) != 0) return -1;
    if (backmux_checked_snprintf(p, sizeof(p), "%s/config.worktree", git_dir) == 0 &&
        mount_private_file_copy(stage_dir, counter, p, newroot, "", 'E', err, err_cap) != 0) return -1;
    if (backmux_checked_snprintf(p, sizeof(p), "%s/commondir", git_dir) == 0 &&
        mount_private_file_copy(stage_dir, counter, p, newroot, ".\n", 'D', err, err_cap) != 0) return -1;
    if (backmux_checked_snprintf(p, sizeof(p), "%s/hooks", git_dir) == 0 &&
        mount_private_dir_copy(p, newroot, err, err_cap) != 0) return -1;
    if (backmux_checked_snprintf(p, sizeof(p), "%s/info", git_dir) == 0 &&
        mount_private_dir_copy(p, newroot, err, err_cap) != 0) return -1;
    if (protect_wt_links) {
        if (backmux_checked_snprintf(p, sizeof(p), "%s/gitdir", git_dir) == 0 &&
            mount_private_file_copy(stage_dir, counter, p, newroot, NULL, 0, err, err_cap) != 0) return -1;
    }
    return 0;
}

static bool dir_has_entry(const char *dir, const char *name) {
    char p[BACKMUX_PATH_MAX];
    struct stat st;
    return backmux_checked_snprintf(p, sizeof(p), "%s/%s", dir, name) == 0 && lstat(p, &st) == 0;
}

static int protect_git_modules_walk(const char *stage_dir, int *counter,
                                    const char *newroot, const char *mod_dir,
                                    int depth, char *err, size_t err_cap) {
    if (depth > GIT_WALK_MAX_DEPTH) return 0;
    int dfd = open_nofollow_read(mod_dir, true, NULL);
    if (dfd < 0) return 0;
    DIR *d = fdopendir(dfd);
    if (!d) {
        close(dfd);
        return 0;
    }
    int rc = 0;
    struct dirent *de;
    while (rc == 0 && (de = readdir(d)) != NULL) {
        if (!strcmp(de->d_name, ".") || !strcmp(de->d_name, "..")) continue;
        struct stat st;
        if (fstatat(dirfd(d), de->d_name, &st, AT_SYMLINK_NOFOLLOW) != 0 || !S_ISDIR(st.st_mode)) continue;
        char sub[BACKMUX_PATH_MAX];
        if (backmux_checked_snprintf(sub, sizeof(sub), "%s/%s", mod_dir, de->d_name) != 0) continue;
        if (dir_has_entry(sub, "HEAD") || dir_has_entry(sub, "config") || dir_has_entry(sub, "hooks")) {
            /* Bind-mount submodule git dir onto itself so it cannot be renamed. */
            char dst_sub[BACKMUX_PATH_MAX];
            if (backmux_sandbox_join_newroot(newroot, sub, dst_sub, sizeof(dst_sub)) == 0) {
                rc = backmux_sandbox_bind_mount_path(sub, dst_sub, false, err, err_cap);
            }
            if (rc == 0) rc = protect_git_dir_private(stage_dir, counter, newroot, sub, false, err, err_cap);
            char nested[BACKMUX_PATH_MAX];
            if (rc == 0 && backmux_checked_snprintf(nested, sizeof(nested), "%s/modules", sub) == 0) {
                rc = protect_git_modules_walk(stage_dir, counter, newroot, nested, depth + 1, err, err_cap);
            }
        } else {
            rc = protect_git_modules_walk(stage_dir, counter, newroot, sub, depth + 1, err, err_cap);
        }
    }
    closedir(d);
    return rc;
}

static int protect_git_worktrees(const char *stage_dir, int *counter,
                                 const char *newroot, const char *git_dir,
                                 char *err, size_t err_cap) {
    char wt_root[BACKMUX_PATH_MAX];
    if (backmux_checked_snprintf(wt_root, sizeof(wt_root), "%s/worktrees", git_dir) != 0) return 0;
    int dfd = open_nofollow_read(wt_root, true, NULL);
    if (dfd < 0) return 0;
    DIR *d = fdopendir(dfd);
    if (!d) {
        close(dfd);
        return 0;
    }
    int rc = 0;
    struct dirent *de;
    while (rc == 0 && (de = readdir(d)) != NULL) {
        if (!strcmp(de->d_name, ".") || !strcmp(de->d_name, "..")) continue;
        struct stat st;
        if (fstatat(dirfd(d), de->d_name, &st, AT_SYMLINK_NOFOLLOW) != 0 || !S_ISDIR(st.st_mode)) continue;
        char sub[BACKMUX_PATH_MAX];
        if (backmux_checked_snprintf(sub, sizeof(sub), "%s/%s", wt_root, de->d_name) == 0) {
            /* Bind-mount worktree metadata dir onto itself so it cannot be renamed. */
            char dst_sub[BACKMUX_PATH_MAX];
            if (backmux_sandbox_join_newroot(newroot, sub, dst_sub, sizeof(dst_sub)) == 0) {
                rc = backmux_sandbox_bind_mount_path(sub, dst_sub, false, err, err_cap);
            }
            if (rc == 0) rc = protect_git_dir_private(stage_dir, counter, newroot, sub, true, err, err_cap);
        }
    }
    closedir(d);
    return rc;
}

static int mount_validated_git_dir(const struct backmux_sandbox_cfg *cfg,
                                   const char *newroot, const char *host_dir,
                                   bool ro, char *err, size_t err_cap) {
    const char *reason = NULL;
    if (backmux_sandbox_is_dangerous_host_path(cfg, host_dir, &reason)) {
        errno = EPERM;
        backmux_sandbox_set_err(err, err_cap, "git metadata directory '%s' refused: %s",
                                host_dir, reason);
        return -1;
    }
    int fd = backmux_sandbox_open_nofollow(host_dir, true);
    if (fd < 0) {
        backmux_sandbox_set_err(err, err_cap, "git metadata directory '%s' rejected: %s",
                                host_dir, strerror(errno));
        return -1;
    }
    char dst[BACKMUX_PATH_MAX];
    if (backmux_sandbox_join_newroot(newroot, host_dir, dst, sizeof(dst)) != 0) {
        close(fd);
        backmux_sandbox_set_err(err, err_cap, "git metadata path too long: '%s'", host_dir);
        return -1;
    }
    int rc = backmux_sandbox_bind_mount_fd(fd, true, dst, ro, err, err_cap);
    int saved = errno;
    close(fd);
    errno = saved;
    return rc;
}

static int protect_git_tree(const char *newroot, const char *worktree_top,
                            bool linked_worktree, const char *gitdir,
                            const char *commondir, char *err, size_t err_cap) {
    char stage_dir[BACKMUX_PATH_MAX];
    if (backmux_sandbox_join_newroot(newroot, "/.bm_git", stage_dir, sizeof(stage_dir)) != 0) {
        errno = ENAMETOOLONG;
        backmux_sandbox_set_err(err, err_cap, "git staging path too long");
        return -1;
    }
    if (mkdir(stage_dir, 0700) != 0 ||
        mount("tmpfs", stage_dir, "tmpfs", MS_NOSUID | MS_NODEV, "mode=0700,size=16m") != 0) {
        backmux_sandbox_set_err(err, err_cap, "failed to mount git staging tmpfs: %s", strerror(errno));
        (void)rmdir(stage_dir);
        return -1;
    }

    int counter = 0;
    int rc = 0;
    char dotgit[BACKMUX_PATH_MAX];
    if (backmux_checked_snprintf(dotgit, sizeof(dotgit), "%s/.git", worktree_top) != 0) {
        rc = -1;
    } else if (!linked_worktree) {
        /* Bind-mount .git onto itself so mv .git .gitx fails with EBUSY. */
        char dst_dotgit[BACKMUX_PATH_MAX];
        if (backmux_sandbox_join_newroot(newroot, dotgit, dst_dotgit, sizeof(dst_dotgit)) != 0 ||
            backmux_sandbox_bind_mount_path(dotgit, dst_dotgit, false, err, err_cap) != 0) {
            rc = -1;
        }
        if (rc == 0) rc = protect_git_dir_private(stage_dir, &counter, newroot, dotgit, false, err, err_cap);
        char mod_dir[BACKMUX_PATH_MAX];
        if (rc == 0 && backmux_checked_snprintf(mod_dir, sizeof(mod_dir), "%s/modules", dotgit) == 0) {
            rc = protect_git_modules_walk(stage_dir, &counter, newroot, mod_dir, 0, err, err_cap);
        }
        if (rc == 0) rc = protect_git_worktrees(stage_dir, &counter, newroot, dotgit, err, err_cap);
    } else {
        /* Private copy over linked worktree .git file blocks rename AND host rewrite. */
        rc = mount_private_file_copy(stage_dir, &counter, dotgit, newroot, NULL, 0, err, err_cap);
        if (rc == 0 && commondir && commondir[0]) {
            rc = protect_git_dir_private(stage_dir, &counter, newroot, commondir, false, err, err_cap);
            char mod_dir[BACKMUX_PATH_MAX];
            if (rc == 0 && backmux_checked_snprintf(mod_dir, sizeof(mod_dir), "%s/modules", commondir) == 0) {
                rc = protect_git_modules_walk(stage_dir, &counter, newroot, mod_dir, 0, err, err_cap);
            }
            if (rc == 0) rc = protect_git_worktrees(stage_dir, &counter, newroot, commondir, err, err_cap);
        }
        if (rc == 0 && gitdir && gitdir[0]) {
            rc = protect_git_dir_private(stage_dir, &counter, newroot, gitdir, true, err, err_cap);
        }
    }

    int saved = errno;
    (void)umount2(stage_dir, MNT_DETACH);
    (void)rmdir(stage_dir);
    if (rc != 0) errno = saved;
    return rc;
}

int backmux_sandbox_linux_mount_cwd_and_git(const struct backmux_sandbox_cfg *cfg,
                                            const char *newroot,
                                            char *mounted_root, size_t mounted_cap,
                                            char *err, size_t err_cap) {
    if (mounted_root && mounted_cap) mounted_root[0] = '\0';
    if (!cfg->cwd[0]) return 0;

    /* Walk upward from cwd to locate a git worktree top without crossing HOME or '/'. */
    char cur[BACKMUX_PATH_MAX];
    if (backmux_checked_snprintf(cur, sizeof(cur), "%s", cfg->cwd) != 0) {
        errno = ENAMETOOLONG;
        backmux_sandbox_set_err(err, err_cap, "sandbox cwd path too long");
        return -1;
    }
    char worktree_top[BACKMUX_PATH_MAX] = "";
    bool linked_worktree = false;

    for (;;) {
        if (backmux_sandbox_is_dangerous_host_path(cfg, cur, NULL)) break;
        char dotgit[BACKMUX_PATH_MAX];
        if (backmux_checked_snprintf(dotgit, sizeof(dotgit), "%s/.git", cur) == 0) {
            struct stat st;
            if (lstat(dotgit, &st) == 0 && (S_ISDIR(st.st_mode) || S_ISREG(st.st_mode))) {
                snprintf(worktree_top, sizeof(worktree_top), "%s", cur);
                linked_worktree = S_ISREG(st.st_mode);
                break;
            }
        }
        char *slash = strrchr(cur, '/');
        if (!slash || slash == cur) break;
        *slash = '\0';
    }

    const char *root_to_mount = worktree_top[0] ? worktree_top : cfg->cwd;
    const char *reason = NULL;
    if (backmux_sandbox_is_dangerous_host_path(cfg, root_to_mount, &reason)) {
        errno = EPERM;
        backmux_sandbox_set_err(err, err_cap, "sandbox working directory '%s' refused: %s",
                                root_to_mount, reason);
        return -1;
    }

    char dst[BACKMUX_PATH_MAX];
    if (backmux_sandbox_join_newroot(newroot, root_to_mount, dst, sizeof(dst)) != 0) {
        backmux_sandbox_set_err(err, err_cap, "sandbox working directory path too long");
        return -1;
    }
    if (backmux_sandbox_bind_mount_path(root_to_mount, dst, false, err, err_cap) != 0) return -1;
    if (mounted_root && mounted_cap) snprintf(mounted_root, mounted_cap, "%s", root_to_mount);

    if (!worktree_top[0]) return 0;
    if (!linked_worktree) {
        return protect_git_tree(newroot, worktree_top, false, NULL, NULL, err, err_cap);
    }

    char dotgit_file[BACKMUX_PATH_MAX], buf[BACKMUX_PATH_MAX + 32];
    if (backmux_checked_snprintf(dotgit_file, sizeof(dotgit_file), "%s/.git", worktree_top) != 0 ||
        read_small_text_nofollow(dotgit_file, buf, sizeof(buf)) != 0 ||
        strncmp(buf, "gitdir:", 7) != 0) {
        return protect_git_tree(newroot, worktree_top, true, NULL, NULL, err, err_cap);
    }
    const char *raw_gitdir = buf + 7;
    while (*raw_gitdir == ' ' || *raw_gitdir == '\t') raw_gitdir++;
    char gitdir[BACKMUX_PATH_MAX] = "", commondir[BACKMUX_PATH_MAX] = "";
    if (*raw_gitdir && resolve_rel_or_abs(worktree_top, raw_gitdir, gitdir, sizeof(gitdir)) == 0) {
        char common_file[BACKMUX_PATH_MAX], common_raw[BACKMUX_PATH_MAX];
        if (backmux_checked_snprintf(common_file, sizeof(common_file), "%s/commondir", gitdir) == 0 &&
            read_small_text_nofollow(common_file, common_raw, sizeof(common_raw)) == 0 &&
            common_raw[0]) {
            (void)resolve_rel_or_abs(gitdir, common_raw, commondir, sizeof(commondir));
        }
        if (commondir[0] && !backmux_sandbox_path_is_under(commondir, root_to_mount) &&
            mount_validated_git_dir(cfg, newroot, commondir, false, err, err_cap) != 0) {
            return -1;
        }
        if (!backmux_sandbox_path_is_under(gitdir, root_to_mount) &&
            (!commondir[0] || !backmux_sandbox_path_is_under(gitdir, commondir)) &&
            mount_validated_git_dir(cfg, newroot, gitdir, false, err, err_cap) != 0) {
            return -1;
        }
    }
    return protect_git_tree(newroot, worktree_top, true, gitdir, commondir, err, err_cap);
}

#else
typedef int backmux_sandbox_linux_git_unused_t;
#endif /* __linux__ */
