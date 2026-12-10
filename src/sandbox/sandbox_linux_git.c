#include "backmux/config.h"
#include "backmux/core.h"
#include "sandbox_internal.h"

#ifdef __linux__

static int read_small_text_nofollow(const char *path, char *buf, size_t cap) {
    int pfd = backmux_sandbox_open_nofollow(path, false);
    if (pfd < 0) return -1;
    struct stat st;
    if (fstat(pfd, &st) != 0 || !S_ISREG(st.st_mode)) {
        close(pfd);
        errno = EPERM;
        return -1;
    }
    char proc_path[64];
    snprintf(proc_path, sizeof(proc_path), "/proc/self/fd/%d", pfd);
    int rfd = open(proc_path, O_RDONLY | O_CLOEXEC);
    int saved = errno;
    close(pfd);
    if (rfd < 0) {
        errno = saved;
        return -1;
    }
    ssize_t n = read(rfd, buf, cap - 1);
    saved = errno;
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

static int resolve_rel_or_abs(const char *base_dir, const char *raw, char *out, size_t cap) {
    char joined[BACKMUX_PATH_MAX];
    if (raw[0] == '/') {
        if (backmux_checked_snprintf(joined, sizeof(joined), "%s", raw) != 0) return -1;
    } else {
        if (backmux_checked_snprintf(joined, sizeof(joined), "%s/%s", base_dir, raw) != 0) return -1;
    }
    char resolved[PATH_MAX];
    if (!realpath(joined, resolved)) return -1;
    if (backmux_checked_snprintf(out, cap, "%s", resolved) != 0) return -1;
    return 0;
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

/* Overmount .git/hooks, .git/config, and .git/info read-only inside an
 * already-mounted git metadata directory so commits still write objects and
 * refs while hooks and git config cannot be tampered with by the agent. */
static int protect_git_sensitive_paths(const char *newroot, const char *git_dir,
                                       char *err, size_t err_cap) {
    static const struct {
        const char *name;
        bool is_dir;
    } entries[] = {
        {"hooks", true},
        {"config", false},
        {"info", true},
    };
    for (size_t i = 0; i < sizeof(entries) / sizeof(entries[0]); i++) {
        char host_path[BACKMUX_PATH_MAX];
        if (backmux_checked_snprintf(host_path, sizeof(host_path), "%s/%s",
                                     git_dir, entries[i].name) != 0) {
            continue;
        }
        struct stat st;
        if (lstat(host_path, &st) != 0) {
            if (errno == ENOENT || errno == ENOTDIR) continue;
            backmux_sandbox_set_err(err, err_cap, "failed to stat '%s': %s",
                                    host_path, strerror(errno));
            return -1;
        }
        bool is_dir = S_ISDIR(st.st_mode);
        if (!is_dir && !S_ISREG(st.st_mode)) continue;
        int fd = backmux_sandbox_open_nofollow(host_path, is_dir);
        if (fd < 0) {
            backmux_sandbox_set_err(err, err_cap, "failed to open '%s': %s",
                                    host_path, strerror(errno));
            return -1;
        }
        char dst[BACKMUX_PATH_MAX];
        if (backmux_sandbox_join_newroot(newroot, host_path, dst, sizeof(dst)) != 0) {
            close(fd);
            backmux_sandbox_set_err(err, err_cap, "git path too long: '%s'", host_path);
            return -1;
        }
        int rc = backmux_sandbox_bind_mount_fd(fd, is_dir, dst, true, err, err_cap);
        int saved = errno;
        close(fd);
        if (rc != 0) {
            errno = saved;
            return -1;
        }
    }
    return 0;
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
    if (backmux_sandbox_bind_mount_path(root_to_mount, dst, false, err, err_cap) != 0) {
        return -1;
    }
    if (mounted_root && mounted_cap) {
        snprintf(mounted_root, mounted_cap, "%s", root_to_mount);
    }

    if (!linked_worktree) {
        if (worktree_top[0]) {
            char dotgit_dir[BACKMUX_PATH_MAX];
            if (backmux_checked_snprintf(dotgit_dir, sizeof(dotgit_dir), "%s/.git", worktree_top) == 0 &&
                protect_git_sensitive_paths(newroot, dotgit_dir, err, err_cap) != 0) {
                return -1;
            }
        }
        return 0;
    }

    char dotgit_file[BACKMUX_PATH_MAX];
    char buf[BACKMUX_PATH_MAX + 32];
    if (backmux_checked_snprintf(dotgit_file, sizeof(dotgit_file), "%s/.git", worktree_top) != 0 ||
        read_small_text_nofollow(dotgit_file, buf, sizeof(buf)) != 0) {
        return 0;
    }
    if (strncmp(buf, "gitdir:", 7) != 0) return 0;
    const char *raw_gitdir = buf + 7;
    while (*raw_gitdir == ' ' || *raw_gitdir == '\t') raw_gitdir++;
    if (!*raw_gitdir) return 0;

    char gitdir[BACKMUX_PATH_MAX] = "";
    if (resolve_rel_or_abs(worktree_top, raw_gitdir, gitdir, sizeof(gitdir)) != 0) return 0;

    char commondir[BACKMUX_PATH_MAX] = "";
    char common_file[BACKMUX_PATH_MAX];
    char common_raw[BACKMUX_PATH_MAX];
    if (backmux_checked_snprintf(common_file, sizeof(common_file), "%s/commondir", gitdir) == 0 &&
        read_small_text_nofollow(common_file, common_raw, sizeof(common_raw)) == 0 &&
        common_raw[0]) {
        (void)resolve_rel_or_abs(gitdir, common_raw, commondir, sizeof(commondir));
    }

    /* Mount commondir first when present; if gitdir sits inside it, one mount covers both. */
    if (commondir[0] && !backmux_sandbox_path_is_under(commondir, root_to_mount)) {
        if (mount_validated_git_dir(cfg, newroot, commondir, false, err, err_cap) != 0) {
            return -1;
        }
    }
    if (!backmux_sandbox_path_is_under(gitdir, root_to_mount) &&
        (!commondir[0] || !backmux_sandbox_path_is_under(gitdir, commondir))) {
        if (mount_validated_git_dir(cfg, newroot, gitdir, false, err, err_cap) != 0) {
            return -1;
        }
    }
    if (commondir[0] && protect_git_sensitive_paths(newroot, commondir, err, err_cap) != 0) {
        return -1;
    }
    if (protect_git_sensitive_paths(newroot, gitdir, err, err_cap) != 0) {
        return -1;
    }
    return 0;
}

#else
typedef int backmux_sandbox_linux_git_unused_t;
#endif /* __linux__ */
