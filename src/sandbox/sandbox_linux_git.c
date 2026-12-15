/* sandbox_linux_git.c - Linux git worktree discovery and metadata isolation. */
#include "backmux/config.h"
#include "backmux/core.h"
#include "sandbox_internal.h"

#ifdef __linux__

#include <dirent.h>
#include <sys/mount.h>

#define GIT_WALK_MAX_DEPTH 8

static int resolve_rel_or_abs(const char *base_dir, const char *raw,
                              char *out, size_t cap) {
    char joined[BACKMUX_PATH_MAX];
    char resolved[PATH_MAX];
    int rc = raw[0] == '/'
        ? backmux_checked_snprintf(joined, sizeof(joined), "%s", raw)
        : backmux_checked_snprintf(joined, sizeof(joined), "%s/%s", base_dir, raw);
    if (rc != 0 || !realpath(joined, resolved)) return -1;
    return backmux_checked_snprintf(out, cap, "%s", resolved) == 0 ? 0 : -1;
}

static int protect_git_dir_private(const char *stage_dir, int *counter,
                                   const char *newroot, const char *git_dir,
                                   bool protect_wt_links,
                                   char *err, size_t err_cap) {
    char p[BACKMUX_PATH_MAX];
    if (backmux_checked_snprintf(p, sizeof(p), "%s/config", git_dir) == 0 &&
        backmux_sandbox_git_mount_private_file(stage_dir, counter, p, newroot,
                                               err, err_cap) != 0) {
        return -1;
    }
    if (backmux_checked_snprintf(p, sizeof(p), "%s/config.worktree", git_dir) == 0 &&
        backmux_sandbox_git_mount_private_file(stage_dir, counter, p, newroot,
                                               err, err_cap) != 0) {
        return -1;
    }
    if (backmux_checked_snprintf(p, sizeof(p), "%s/commondir", git_dir) == 0 &&
        backmux_sandbox_git_mount_private_file(stage_dir, counter, p, newroot,
                                               err, err_cap) != 0) {
        return -1;
    }
    if (backmux_checked_snprintf(p, sizeof(p), "%s/hooks", git_dir) == 0 &&
        backmux_sandbox_git_mount_private_dir(p, newroot, err, err_cap) != 0) {
        return -1;
    }
    if (backmux_checked_snprintf(p, sizeof(p), "%s/info", git_dir) == 0 &&
        backmux_sandbox_git_mount_private_dir(p, newroot, err, err_cap) != 0) {
        return -1;
    }
    if (protect_wt_links &&
        backmux_checked_snprintf(p, sizeof(p), "%s/gitdir", git_dir) == 0 &&
        backmux_sandbox_git_mount_private_file(stage_dir, counter, p, newroot,
                                               err, err_cap) != 0) {
        return -1;
    }
    return 0;
}

static bool dir_has_entry(const char *dir, const char *name) {
    char p[BACKMUX_PATH_MAX];
    struct stat st;
    return backmux_checked_snprintf(p, sizeof(p), "%s/%s", dir, name) == 0 &&
           lstat(p, &st) == 0;
}

static int protect_git_modules_walk(const char *stage_dir, int *counter,
                                    const char *newroot, const char *mod_dir,
                                    int depth, char *err, size_t err_cap) {
    if (depth > GIT_WALK_MAX_DEPTH) return 0;
    int dfd = backmux_sandbox_git_open_nofollow_read(mod_dir, true, NULL);
    if (dfd < 0) return 0;
    DIR *d = fdopendir(dfd);
    if (!d) {
        close(dfd);
        return 0;
    }
    int rc = 0;
    struct dirent *de;
    while (rc == 0 && (de = readdir(d)) != NULL) {
        if (strcmp(de->d_name, ".") == 0 || strcmp(de->d_name, "..") == 0) continue;
        struct stat st;
        if (fstatat(dirfd(d), de->d_name, &st, AT_SYMLINK_NOFOLLOW) != 0 ||
            !S_ISDIR(st.st_mode)) {
            continue;
        }
        char sub[BACKMUX_PATH_MAX];
        if (backmux_checked_snprintf(sub, sizeof(sub), "%s/%s", mod_dir, de->d_name) != 0) {
            continue;
        }
        if (dir_has_entry(sub, "HEAD") || dir_has_entry(sub, "config") ||
            dir_has_entry(sub, "hooks")) {
            /* Bind-mount submodule git dir onto itself so it cannot be renamed. */
            char dst_sub[BACKMUX_PATH_MAX];
            if (backmux_sandbox_join_newroot(newroot, sub, dst_sub, sizeof(dst_sub)) == 0) {
                rc = backmux_sandbox_bind_mount_path(sub, dst_sub, false, err, err_cap);
            }
            if (rc == 0) {
                rc = protect_git_dir_private(stage_dir, counter, newroot, sub,
                                             false, err, err_cap);
            }
            char nested[BACKMUX_PATH_MAX];
            if (rc == 0 &&
                backmux_checked_snprintf(nested, sizeof(nested), "%s/modules", sub) == 0) {
                rc = protect_git_modules_walk(stage_dir, counter, newroot, nested,
                                              depth + 1, err, err_cap);
            }
        } else {
            rc = protect_git_modules_walk(stage_dir, counter, newroot, sub,
                                          depth + 1, err, err_cap);
        }
    }
    closedir(d);
    return rc;
}

static int protect_git_worktrees(const char *stage_dir, int *counter,
                                 const char *newroot, const char *git_dir,
                                 char *err, size_t err_cap) {
    char wt_root[BACKMUX_PATH_MAX];
    if (backmux_checked_snprintf(wt_root, sizeof(wt_root), "%s/worktrees", git_dir) != 0) {
        return 0;
    }
    int dfd = backmux_sandbox_git_open_nofollow_read(wt_root, true, NULL);
    if (dfd < 0) return 0;
    DIR *d = fdopendir(dfd);
    if (!d) {
        close(dfd);
        return 0;
    }
    int rc = 0;
    struct dirent *de;
    while (rc == 0 && (de = readdir(d)) != NULL) {
        if (strcmp(de->d_name, ".") == 0 || strcmp(de->d_name, "..") == 0) continue;
        struct stat st;
        if (fstatat(dirfd(d), de->d_name, &st, AT_SYMLINK_NOFOLLOW) != 0 ||
            !S_ISDIR(st.st_mode)) {
            continue;
        }
        char sub[BACKMUX_PATH_MAX];
        if (backmux_checked_snprintf(sub, sizeof(sub), "%s/%s", wt_root, de->d_name) == 0) {
            /* Bind-mount worktree metadata dir onto itself so it cannot be renamed. */
            char dst_sub[BACKMUX_PATH_MAX];
            if (backmux_sandbox_join_newroot(newroot, sub, dst_sub, sizeof(dst_sub)) == 0) {
                rc = backmux_sandbox_bind_mount_path(sub, dst_sub, false, err, err_cap);
            }
            if (rc == 0) {
                rc = protect_git_dir_private(stage_dir, counter, newroot, sub,
                                             true, err, err_cap);
            }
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
        backmux_sandbox_set_err(err, err_cap, "failed to mount git staging tmpfs: %s",
                                strerror(errno));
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
        if (rc == 0) {
            rc = protect_git_dir_private(stage_dir, &counter, newroot, dotgit,
                                         false, err, err_cap);
        }
        char mod_dir[BACKMUX_PATH_MAX];
        if (rc == 0 &&
            backmux_checked_snprintf(mod_dir, sizeof(mod_dir), "%s/modules", dotgit) == 0) {
            rc = protect_git_modules_walk(stage_dir, &counter, newroot, mod_dir,
                                          0, err, err_cap);
        }
        if (rc == 0) {
            rc = protect_git_worktrees(stage_dir, &counter, newroot, dotgit, err, err_cap);
        }
    } else {
        /* Private copy over linked worktree .git file blocks rename AND host rewrite. */
        rc = backmux_sandbox_git_mount_private_file(stage_dir, &counter, dotgit,
                                                    newroot, err, err_cap);
        if (rc == 0 && commondir && commondir[0]) {
            rc = protect_git_dir_private(stage_dir, &counter, newroot, commondir,
                                         false, err, err_cap);
            char mod_dir[BACKMUX_PATH_MAX];
            if (rc == 0 &&
                backmux_checked_snprintf(mod_dir, sizeof(mod_dir), "%s/modules", commondir) == 0) {
                rc = protect_git_modules_walk(stage_dir, &counter, newroot, mod_dir,
                                              0, err, err_cap);
            }
            if (rc == 0) {
                rc = protect_git_worktrees(stage_dir, &counter, newroot, commondir,
                                           err, err_cap);
            }
        }
        if (rc == 0 && gitdir && gitdir[0]) {
            rc = protect_git_dir_private(stage_dir, &counter, newroot, gitdir,
                                         true, err, err_cap);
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

    /* When cwd == HOME, Step 3 already mounted host HOME and layered hidden-path,
     * credential, and harness protections on top. Do not overmount it; only
     * protect $HOME/.git if present. */
    if (backmux_sandbox_cwd_is_home(cfg)) {
        if (mounted_root && mounted_cap) snprintf(mounted_root, mounted_cap, "%s", cfg->cwd);
        char dotgit[BACKMUX_PATH_MAX];
        struct stat st;
        if (backmux_checked_snprintf(dotgit, sizeof(dotgit), "%s/.git", cfg->cwd) == 0 &&
            lstat(dotgit, &st) == 0 && (S_ISDIR(st.st_mode) || S_ISREG(st.st_mode))) {
            return protect_git_tree(newroot, cfg->cwd, S_ISREG(st.st_mode), NULL, NULL, err, err_cap);
        }
        return 0;
    }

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
    if (cfg->stage_dir[0]) {
        if (linked_worktree || strcmp(root_to_mount, cfg->stage_view)) {
            backmux_sandbox_set_err(err, err_cap, "Stage the project root. Linked worktrees require a shared launch.");
            return -1;
        }
        if (backmux_sandbox_stage_mount(root_to_mount, cfg->stage_dir, dst, err, err_cap) != 0) return -1;
        if (mounted_root && mounted_cap) snprintf(mounted_root, mounted_cap, "%s", root_to_mount);
        return 0;
    }
    if (backmux_sandbox_bind_mount_path(root_to_mount, dst, false, err, err_cap) != 0) {
        return -1;
    }
    if (mounted_root && mounted_cap) snprintf(mounted_root, mounted_cap, "%s", root_to_mount);

    if (!worktree_top[0]) return 0;
    if (!linked_worktree) {
        return protect_git_tree(newroot, worktree_top, false, NULL, NULL, err, err_cap);
    }

    char dotgit_file[BACKMUX_PATH_MAX];
    char buf[BACKMUX_PATH_MAX + 32];
    if (backmux_checked_snprintf(dotgit_file, sizeof(dotgit_file), "%s/.git", worktree_top) != 0 ||
        backmux_sandbox_git_read_small_text(dotgit_file, buf, sizeof(buf)) != 0 ||
        strncmp(buf, "gitdir:", 7) != 0) {
        return protect_git_tree(newroot, worktree_top, true, NULL, NULL, err, err_cap);
    }
    const char *raw_gitdir = buf + 7;
    while (*raw_gitdir == ' ' || *raw_gitdir == '\t') raw_gitdir++;
    char gitdir[BACKMUX_PATH_MAX] = "";
    char commondir[BACKMUX_PATH_MAX] = "";
    if (*raw_gitdir && resolve_rel_or_abs(worktree_top, raw_gitdir, gitdir, sizeof(gitdir)) == 0) {
        char common_file[BACKMUX_PATH_MAX];
        char common_raw[BACKMUX_PATH_MAX];
        if (backmux_checked_snprintf(common_file, sizeof(common_file), "%s/commondir", gitdir) == 0 &&
            backmux_sandbox_git_read_small_text(common_file, common_raw, sizeof(common_raw)) == 0 &&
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
