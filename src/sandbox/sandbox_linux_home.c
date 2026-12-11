#include "backmux/config.h"
#include "backmux/core.h"
#include "sandbox_internal.h"

#ifdef __linux__
#include <sys/mount.h>
#include <time.h>

static void rm_tree_fd(int parent_fd, const char *name) {
    int fd = openat(parent_fd, name, O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC);
    if (fd < 0) {
        if (errno == EACCES && fchmodat(parent_fd, name, 0700, 0) == 0) {
            fd = openat(parent_fd, name, O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC);
        }
        if (fd < 0) {
            (void)unlinkat(parent_fd, name, 0);
            return;
        }
    }
    if (fchmod(fd, 0700) != 0) { /* best-effort */ }
    DIR *d = fdopendir(fd);
    if (!d) {
        close(fd);
        (void)unlinkat(parent_fd, name, AT_REMOVEDIR);
        return;
    }
    struct dirent *de;
    while ((de = readdir(d)) != NULL) {
        if (strcmp(de->d_name, ".") == 0 || strcmp(de->d_name, "..") == 0) continue;
        struct stat st;
        if (fstatat(dirfd(d), de->d_name, &st, AT_SYMLINK_NOFOLLOW) != 0) continue;
        if (S_ISDIR(st.st_mode)) {
            rm_tree_fd(dirfd(d), de->d_name);
        } else {
            (void)unlinkat(dirfd(d), de->d_name, 0);
        }
    }
    closedir(d);
    (void)unlinkat(parent_fd, name, AT_REMOVEDIR);
}

static void rm_tree_path(const char *path) {
    if (!path || path[0] != '/') return;
    const char *slash = strrchr(path, '/');
    if (!slash || slash == path || !slash[1]) return;
    char parent[BACKMUX_PATH_MAX];
    size_t plen = (size_t)(slash - path);
    if (plen >= sizeof(parent)) return;
    memcpy(parent, path, plen);
    parent[plen] = '\0';
    int pfd = open(parent, O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC);
    if (pfd < 0) return;
    rm_tree_fd(pfd, slash + 1);
    close(pfd);
}

static bool parse_stale_pid_entry(const char *name, pid_t *pid_out) {
    const char *rest = NULL;
    if (strncmp(name, "home.", 5) == 0) rest = name + 5;
    else if (strncmp(name, "root.", 5) == 0) rest = name + 5;
    else return false;
    if (!isdigit((unsigned char)*rest)) return false;
    char *end = NULL;
    long v = strtol(rest, &end, 10);
    if (!end || *end != '.' || v <= 1 || v > INT_MAX) return false;
    *pid_out = (pid_t)v;
    return true;
}

static void gc_stale_sandbox_dirs(const char *base_dir) {
    int dfd = open(base_dir, O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC);
    if (dfd < 0) return;
    DIR *d = fdopendir(dfd);
    if (!d) {
        close(dfd);
        return;
    }
    pid_t self = getpid();
    struct dirent *de;
    while ((de = readdir(d)) != NULL) {
        pid_t owner = 0;
        if (!parse_stale_pid_entry(de->d_name, &owner)) continue;
        if (owner == self) continue;
        if (kill(owner, 0) != 0 && errno == ESRCH) {
            rm_tree_fd(dirfd(d), de->d_name);
        }
    }
    closedir(d);
}

int backmux_sandbox_home_create(const struct backmux_sandbox_cfg *cfg,
                                char *home_dir, size_t home_cap,
                                char *root_dir, size_t root_cap,
                                char *err, size_t err_cap) {
    const char *base = (cfg && cfg->sandbox_dir[0]) ? cfg->sandbox_dir : NULL;
    if (!base) {
        errno = EINVAL;
        backmux_sandbox_set_err(err, err_cap, "sandbox staging directory is not configured");
        return -1;
    }
    if (backmux_sandbox_mkdir_p(base, 0700) != 0) {
        backmux_sandbox_set_err(err, err_cap, "failed to create sandbox directory '%s': %s",
                                base, strerror(errno));
        return -1;
    }
    gc_stale_sandbox_dirs(base);

    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    uint64_t mono_ns = (uint64_t)ts.tv_sec * 1000000000ULL + (uint64_t)ts.tv_nsec;
    unsigned long pid = (unsigned long)getpid();

    if (backmux_checked_snprintf(home_dir, home_cap, "%s/home.%lu.%llu",
                                 base, pid, (unsigned long long)mono_ns) != 0 ||
        backmux_checked_snprintf(root_dir, root_cap, "%s/root.%lu.%llu",
                                 base, pid, (unsigned long long)mono_ns) != 0) {
        errno = ENAMETOOLONG;
        backmux_sandbox_set_err(err, err_cap, "sandbox staging path too long");
        return -1;
    }
    if (mkdir(home_dir, 0700) != 0) {
        backmux_sandbox_set_err(err, err_cap, "failed to create private sandbox HOME '%s': %s",
                                home_dir, strerror(errno));
        return -1;
    }
    if (mkdir(root_dir, 0700) != 0) {
        int saved = errno;
        rm_tree_path(home_dir);
        errno = saved;
        backmux_sandbox_set_err(err, err_cap, "failed to create sandbox root mount point '%s': %s",
                                root_dir, strerror(saved));
        return -1;
    }
    return 0;
}

void backmux_sandbox_home_cleanup(const char *home_dir, const char *root_dir) {
    if (root_dir && root_dir[0]) rm_tree_path(root_dir);
    if (home_dir && home_dir[0]) rm_tree_path(home_dir);
}

static int mask_existing_home_entry(const char *dst, char *err, size_t err_cap) {
    struct stat st;
    if (lstat(dst, &st) != 0) {
        if (errno == ENOENT || errno == ENOTDIR) return 0;
        backmux_sandbox_set_err(err, err_cap, "failed to stat protected path '%s': %s",
                                dst, strerror(errno));
        return -1;
    }
    if (S_ISLNK(st.st_mode)) {
        if (stat(dst, &st) != 0) return 0; /* dangling symlink */
    }
    if (S_ISDIR(st.st_mode)) {
        if (mount("tmpfs", dst, "tmpfs", MS_NOSUID | MS_NODEV | MS_NOEXEC, "mode=0000,size=4k") != 0 ||
            mount(NULL, dst, NULL, MS_REMOUNT | MS_RDONLY | MS_NOSUID | MS_NODEV | MS_NOEXEC, NULL) != 0) {
            backmux_sandbox_set_err(err, err_cap, "failed to mask protected directory '%s': %s",
                                    dst, strerror(errno));
            return -1;
        }
        return 0;
    }
    if (S_ISREG(st.st_mode)) {
        if (mount("/dev/null", dst, NULL, MS_BIND, NULL) != 0) {
            backmux_sandbox_set_err(err, err_cap, "failed to mask protected file '%s': %s",
                                    dst, strerror(errno));
            return -1;
        }
        unsigned long rf = MS_BIND | MS_REMOUNT | MS_RDONLY | MS_NOSUID | MS_NODEV | MS_NOEXEC |
                           backmux_sandbox_preserve_mount_flags(dst);
        if (mount(NULL, dst, NULL, rf, NULL) != 0) {
            backmux_sandbox_set_err(err, err_cap, "failed to lock masked file '%s' read-only: %s",
                                    dst, strerror(errno));
            return -1;
        }
    }
    return 0;
}

static int mask_home_path_in_newroot(const struct backmux_sandbox_cfg *cfg,
                                     const char *newroot, const char *abs_path,
                                     char *err, size_t err_cap) {
    if (!abs_path || abs_path[0] != '/') return 0;
    if (!backmux_sandbox_path_is_under(abs_path, cfg->home) ||
        strcmp(abs_path, cfg->home) == 0) {
        return 0;
    }
    char dst[BACKMUX_PATH_MAX];
    if (backmux_sandbox_join_newroot(newroot, abs_path, dst, sizeof(dst)) != 0) return 0;
    return mask_existing_home_entry(dst, err, err_cap);
}

int backmux_sandbox_linux_mount_home_cwd(const struct backmux_sandbox_cfg *cfg,
                                         const char *newroot,
                                         char *dst_home, size_t dst_cap,
                                         char *err, size_t err_cap) {
    if (backmux_sandbox_join_newroot(newroot, cfg->home, dst_home, dst_cap) != 0 ||
        backmux_sandbox_bind_mount_path(cfg->home, dst_home, false, err, err_cap) != 0) {
        return -1;
    }
    /* Always hide Backmux store, config, and vault paths under HOME. */
    for (int i = 0; i < cfg->hidden_count; i++) {
        if (!cfg->hidden_paths[i][0]) continue;
        if (mask_home_path_in_newroot(cfg, newroot, cfg->hidden_paths[i], err, err_cap) != 0) {
            return -1;
        }
        char resolved[PATH_MAX];
        if (realpath(cfg->hidden_paths[i], resolved) != NULL &&
            strcmp(resolved, cfg->hidden_paths[i]) != 0) {
            if (mask_home_path_in_newroot(cfg, newroot, resolved, err, err_cap) != 0) {
                return -1;
            }
        }
    }
    /* Mask high-value host credential directories and files under HOME so
     * sandboxed agents running in HOME cannot exfiltrate SSH/cloud/package keys. */
    static const char *const cred_rel[] = {
        ".ssh", ".aws", ".gnupg", ".kube", ".azure",
        ".config/gcloud", ".config/gh", ".config/hub",
        ".netrc", ".git-credentials", ".npmrc", ".pypirc",
        ".docker/config.json", ".cargo/credentials", ".cargo/credentials.toml"
    };
    for (size_t i = 0; i < sizeof(cred_rel) / sizeof(cred_rel[0]); i++) {
        char hp[BACKMUX_PATH_MAX];
        if (backmux_checked_snprintf(hp, sizeof(hp), "%s/%s", cfg->home, cred_rel[i]) != 0) continue;
        if (mask_home_path_in_newroot(cfg, newroot, hp, err, err_cap) != 0) return -1;
    }
    return 0;
}

int backmux_sandbox_linux_mount_toolchains_ro(const struct backmux_sandbox_cfg *cfg,
                                              const char *newroot,
                                              char *err, size_t err_cap) {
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
        bool want_tmpfs = false;
        const char *rel = NULL;
        if (strncmp(p, "dir ~/", 6) == 0 && p[6]) {
            want_dir = true;
            rel = p + 6;
        } else if (strncmp(p, "tmpfs_dir ~/", 12) == 0 && p[12]) {
            want_tmpfs = true;
            rel = p + 12;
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
        if (want_tmpfs) {
            if (backmux_sandbox_project_dir_tmpfs(host_path, dst_path, err, err_cap) != 0) return -1;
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

#else
typedef int backmux_sandbox_linux_home_unused_t;
#endif /* __linux__ */
