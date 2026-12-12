#include "backmux/config.h"
#include "backmux/core.h"
#include "sandbox_internal.h"

#ifdef __linux__
#include <sys/mount.h>

static bool is_system_ro_path(const char *path) {
    static const char *const sys_dirs[] = {
        "/usr", "/bin", "/sbin", "/lib", "/lib64", "/lib32", "/libx32",
        "/opt", "/snap", "/nix"
    };
    for (size_t i = 0; i < sizeof(sys_dirs) / sizeof(sys_dirs[0]); i++) {
        if (backmux_sandbox_path_is_under(path, sys_dirs[i])) return true;
    }
    return false;
}

static int resolve_program_path(const struct backmux_sandbox_cfg *cfg,
                                const char *exec_path, char *const *argv,
                                char *out, size_t cap) {
    const char *cand = (exec_path && exec_path[0]) ? exec_path : (argv && argv[0] ? argv[0] : NULL);
    if (!cand || !cand[0]) return -1;
    if (cand[0] == '/') {
        return backmux_checked_snprintf(out, cap, "%s", cand);
    }
    if (strchr(cand, '/')) {
        const char *base = (cfg && cfg->cwd[0]) ? cfg->cwd : "/";
        return backmux_checked_snprintf(out, cap, "%s/%s", base, cand);
    }
    const char *path_env = getenv("PATH");
    if (!path_env || !path_env[0]) path_env = "/usr/local/bin:/usr/bin:/bin";
    const char *p = path_env;
    while (*p) {
        const char *colon = strchr(p, ':');
        size_t len = colon ? (size_t)(colon - p) : strlen(p);
        if (len > 0 && len < BACKMUX_PATH_MAX) {
            char dir[BACKMUX_PATH_MAX];
            memcpy(dir, p, len);
            dir[len] = '\0';
            char probe[BACKMUX_PATH_MAX];
            if (backmux_checked_snprintf(probe, sizeof(probe), "%s/%s", dir, cand) == 0 &&
                access(probe, X_OK) == 0) {
                struct stat st;
                if (stat(probe, &st) == 0 && S_ISREG(st.st_mode)) {
                    return backmux_checked_snprintf(out, cap, "%s", probe);
                }
            }
        }
        if (!colon) break;
        p = colon + 1;
    }
    return -1;
}

static int ensure_symlink_in_newroot(const char *newroot, const char *abs_link,
                                     const char *link_target, char *err, size_t err_cap) {
    char dst[BACKMUX_PATH_MAX];
    if (backmux_sandbox_join_newroot(newroot, abs_link, dst, sizeof(dst)) != 0) {
        backmux_sandbox_set_err(err, err_cap, "program symlink path too long: '%s'", abs_link);
        return -1;
    }
    struct stat st;
    if (lstat(dst, &st) == 0) return 0; /* already present (e.g. from toolchain mount) */
    char parent[BACKMUX_PATH_MAX];
    if (backmux_checked_snprintf(parent, sizeof(parent), "%s", dst) != 0) return -1;
    char *slash = strrchr(parent, '/');
    char dst_run[BACKMUX_PATH_MAX] = "";
    bool unlocked_run = false;
    int rc = 0;
    if (slash && slash > parent) {
        *slash = '\0';
        if (backmux_sandbox_mkdir_p(parent, 0755) != 0) {
            if (errno == EROFS && backmux_sandbox_path_is_under(abs_link, "/run") &&
                backmux_sandbox_join_newroot(newroot, "/run", dst_run, sizeof(dst_run)) == 0 &&
                mount(NULL, dst_run, NULL, MS_REMOUNT | MS_NOSUID | MS_NODEV | MS_NOEXEC, "mode=0755,size=1m,nr_inodes=64") == 0) {
                unlocked_run = true;
                if (backmux_sandbox_mkdir_p(parent, 0755) != 0) {
                    backmux_sandbox_set_err(err, err_cap, "failed to create program symlink parent '%s': %s",
                                            parent, strerror(errno));
                    rc = -1;
                }
            } else {
                backmux_sandbox_set_err(err, err_cap, "failed to create program symlink parent '%s': %s",
                                        parent, strerror(errno));
                return -1;
            }
        }
    }
    if (rc == 0 && symlink(link_target, dst) != 0 && errno != EEXIST) {
        backmux_sandbox_set_err(err, err_cap, "failed to create program symlink '%s': %s",
                                dst, strerror(errno));
        rc = -1;
    }
    if (unlocked_run) {
        if (mount(NULL, dst_run, NULL, MS_REMOUNT | MS_RDONLY | MS_NOSUID | MS_NODEV | MS_NOEXEC, NULL) != 0 &&
            rc == 0) {
            backmux_sandbox_set_err(err, err_cap, "failed to re-lock /run read-only: %s", strerror(errno));
            rc = -1;
        }
    }
    return rc;
}

static int expose_one_executable(const struct backmux_sandbox_cfg *cfg,
                                 const char *newroot, const char *mounted_root,
                                 const char *orig_path, char *resolved_out, size_t resolved_cap,
                                 char *err, size_t err_cap) {
    if (resolved_out && resolved_cap) resolved_out[0] = '\0';
    if (!orig_path || orig_path[0] != '/') return 0;

    char resolved[PATH_MAX];
    if (!realpath(orig_path, resolved)) return 0;
    if (resolved_out && resolved_cap) {
        snprintf(resolved_out, resolved_cap, "%s", resolved);
    }

    if (is_system_ro_path(orig_path) && is_system_ro_path(resolved)) return 0;

    for (int i = 0; i < cfg->hidden_count; i++) {
        if (cfg->hidden_paths[i][0] && backmux_sandbox_path_is_under(resolved, cfg->hidden_paths[i])) {
            errno = EPERM;
            backmux_sandbox_set_err(err, err_cap, "program '%s' resolves into protected Backmux path", orig_path);
            return -1;
        }
    }

    /* Walk symlink chain (both intermediate dir symlinks and leaf symlinks), up to 16 hops. */
    char cur[BACKMUX_PATH_MAX];
    if (backmux_checked_snprintf(cur, sizeof(cur), "%s", orig_path) != 0) return 0;
    for (int hop = 0; hop < 16; hop++) {
        bool followed = false;
        char prefix[BACKMUX_PATH_MAX] = "";
        const char *p = cur;
        while (*p) {
            while (*p == '/') p++;
            if (!*p) break;
            const char *end = p;
            while (*end && *end != '/') end++;
            size_t clen = (size_t)(end - p);
            char next_prefix[BACKMUX_PATH_MAX];
            if (backmux_checked_snprintf(next_prefix, sizeof(next_prefix), "%s/%.*s",
                                         prefix, (int)clen, p) != 0) {
                return 0;
            }
            struct stat st;
            if (lstat(next_prefix, &st) == 0 && S_ISLNK(st.st_mode)) {
                char target[BACKMUX_PATH_MAX];
                ssize_t rlen = readlink(next_prefix, target, sizeof(target) - 1);
                if (rlen <= 0) return 0;
                target[rlen] = '\0';
                if (!is_system_ro_path(next_prefix)) {
                    if (ensure_symlink_in_newroot(newroot, next_prefix, target, err, err_cap) != 0) {
                        return -1;
                    }
                }
                char rebuilt[BACKMUX_PATH_MAX];
                if (target[0] == '/') {
                    if (backmux_checked_snprintf(rebuilt, sizeof(rebuilt), "%s%s", target, end) != 0) return 0;
                } else {
                    if (backmux_checked_snprintf(rebuilt, sizeof(rebuilt), "%s/%s%s",
                                                 prefix[0] ? prefix : "", target, end) != 0) return 0;
                }
                snprintf(cur, sizeof(cur), "%s", rebuilt);
                followed = true;
                break;
            }
            snprintf(prefix, sizeof(prefix), "%s", next_prefix);
            p = end;
        }
        if (!followed) break;
    }

    if (is_system_ro_path(resolved)) return 0;
    if (mounted_root && mounted_root[0] && backmux_sandbox_path_is_under(resolved, mounted_root)) {
        return 0;
    }
    char dst[BACKMUX_PATH_MAX];
    if (backmux_sandbox_join_newroot(newroot, resolved, dst, sizeof(dst)) != 0) {
        backmux_sandbox_set_err(err, err_cap, "program path too long: '%s'", resolved);
        return -1;
    }
    struct stat dst_st;
    if (lstat(dst, &dst_st) == 0 && S_ISREG(dst_st.st_mode)) {
        return 0; /* already mounted (e.g. inside ~/.local/bin toolchain mount) */
    }
    return backmux_sandbox_bind_mount_path(resolved, dst, true, err, err_cap);
}

static bool extract_shebang_interp(const char *path, char *interp, size_t cap) {
    int fd = open(path, O_RDONLY | O_CLOEXEC);
    if (fd < 0) return false;
    char buf[256];
    ssize_t n = read(fd, buf, sizeof(buf) - 1);
    close(fd);
    if (n < 3 || buf[0] != '#' || buf[1] != '!') return false;
    buf[n] = '\0';
    char *nl = strchr(buf, '\n');
    if (nl) *nl = '\0';
    char *p = buf + 2;
    while (*p == ' ' || *p == '\t') p++;
    char *end = p;
    while (*end && *end != ' ' && *end != '\t' && *end != '\r') end++;
    size_t len = (size_t)(end - p);
    if (len == 0 || len >= cap || p[0] != '/') return false;
    memcpy(interp, p, len);
    interp[len] = '\0';
    return true;
}

int backmux_sandbox_linux_mount_exec(const struct backmux_sandbox_cfg *cfg,
                                     const char *newroot,
                                     const char *mounted_root,
                                     const char *exec_path,
                                     char *const *argv,
                                     char *err, size_t err_cap) {
    char prog[BACKMUX_PATH_MAX];
    if (resolve_program_path(cfg, exec_path, argv, prog, sizeof(prog)) != 0) return 0;

    char resolved[BACKMUX_PATH_MAX] = "";
    if (expose_one_executable(cfg, newroot, mounted_root, prog,
                              resolved, sizeof(resolved), err, err_cap) != 0) {
        return -1;
    }
    if (resolved[0]) {
        char interp[BACKMUX_PATH_MAX];
        if (extract_shebang_interp(resolved, interp, sizeof(interp))) {
            if (expose_one_executable(cfg, newroot, mounted_root, interp,
                                      NULL, 0, err, err_cap) != 0) {
                return -1;
            }
        }
    }
    return 0;
}

#else
typedef int backmux_sandbox_linux_exec_unused_t;
#endif /* __linux__ */
