#include "backmux/config.h"
#include "backmux/core.h"
#include "sandbox_internal.h"

#ifdef __linux__
#include <sys/mount.h>

bool backmux_sandbox_is_under_rw_root(const struct backmux_sandbox_cfg *cfg, const char *p) {
    for (int i = 0; i < cfg->rw_root_count; i++) {
        if (backmux_sandbox_path_is_under(p, cfg->rw_roots[i]) && strcmp(p, cfg->rw_roots[i]) != 0) {
            return true;
        }
    }
    return false;
}

static bool is_under_hidden(const struct backmux_sandbox_cfg *cfg, const char *p) {
    for (int i = 0; i < cfg->hidden_count; i++) {
        if (cfg->hidden_paths[i][0] && backmux_sandbox_path_is_under(p, cfg->hidden_paths[i])) {
            return true;
        }
    }
    return false;
}

static bool entry_glob_matches(const char *pat, const char *str) {
    const char *star = NULL, *ss = str;
    while (*str) {
        if (*pat == '*') {
            star = pat++;
            ss = str;
        } else if (*pat == *str) {
            pat++;
            str++;
        } else if (star) {
            pat = star + 1;
            str = ++ss;
        } else {
            return false;
        }
    }
    while (*pat == '*') pat++;
    return *pat == '\0';
}

/* Return child name if path is a direct child of root (root + "/" + name, no further '/'). */
static const char *direct_child_name(const char *root, const char *path) {
    size_t rlen = strlen(root);
    if (rlen == 0 || strncmp(path, root, rlen) != 0 || path[rlen] != '/') return NULL;
    const char *name = path + rlen + 1;
    if (!name[0] || strchr(name, '/') != NULL) return NULL;
    return name;
}

static bool is_in_list_exact(char const (*arr)[BACKMUX_PATH_MAX], int count, const char *full) {
    for (int i = 0; i < count; i++) {
        if (strcmp(arr[i], full) == 0) return true;
    }
    return false;
}

static bool is_seed_dst_exact(const struct backmux_sandbox_cfg *cfg, const char *full) {
    for (int i = 0; i < cfg->seed_count; i++) {
        if (strcmp(cfg->seed_files[i].dst, full) == 0) return true;
    }
    return false;
}

static bool is_rw_entry_allowed(const struct backmux_sandbox_cfg *cfg,
                                const char *root, const char *name) {
    for (int i = 0; i < cfg->rw_entry_count; i++) {
        const char *pat = direct_child_name(root, cfg->rw_entries[i]);
        if (pat && entry_glob_matches(pat, name)) return true;
    }
    return false;
}

/* Resolve symlink target relative to base_dir without touching the filesystem. */
static int normalize_symlink_target(const char *base_dir, const char *target,
                                    char *out, size_t cap) {
    if (!target || !target[0] || cap < 2) return -1;
    char combined[BACKMUX_PATH_MAX * 2];
    if (target[0] == '/') {
        if (backmux_checked_snprintf(combined, sizeof(combined), "%s", target) != 0) return -1;
    } else {
        if (backmux_checked_snprintf(combined, sizeof(combined), "%s/%s", base_dir, target) != 0) return -1;
    }
    const char *segs[256];
    size_t slens[256];
    size_t depth = 0;
    const char *p = combined;
    while (*p) {
        while (*p == '/') p++;
        if (!*p) break;
        const char *end = p;
        while (*end && *end != '/') end++;
        size_t len = (size_t)(end - p);
        if (len == 1 && p[0] == '.') {
            /* skip */
        } else if (len == 2 && p[0] == '.' && p[1] == '.') {
            if (depth > 0) depth--;
        } else {
            if (depth >= 256) return -1;
            segs[depth] = p;
            slens[depth] = len;
            depth++;
        }
        p = end;
    }
    if (depth == 0) {
        out[0] = '/';
        out[1] = '\0';
        return 0;
    }
    size_t pos = 0;
    for (size_t i = 0; i < depth; i++) {
        if (pos + 1 + slens[i] >= cap) return -1;
        out[pos++] = '/';
        memcpy(out + pos, segs[i], slens[i]);
        pos += slens[i];
    }
    out[pos] = '\0';
    return 0;
}

static int mount_ro_overlay_entry(const struct backmux_sandbox_cfg *cfg,
                                  const char *newroot, const char *root,
                                  int root_fd, const char *dst_root,
                                  const char *name, char *err, size_t err_cap) {
    struct stat st;
    if (fstatat(root_fd, name, &st, AT_SYMLINK_NOFOLLOW) != 0) {
        if (errno == ENOENT) return 0;
        backmux_sandbox_set_err(err, err_cap, "failed to inspect '%s/%s': %s",
                                root, name, strerror(errno));
        return -1;
    }
    if (S_ISREG(st.st_mode) || S_ISDIR(st.st_mode)) {
        int efd = openat(root_fd, name, O_PATH | O_NOFOLLOW | O_CLOEXEC);
        if (efd < 0) {
            backmux_sandbox_set_err(err, err_cap, "openat failed for '%s/%s': %s",
                                    root, name, strerror(errno));
            return -1;
        }
        char dst[BACKMUX_PATH_MAX];
        if (backmux_checked_snprintf(dst, sizeof(dst), "%s/%s", dst_root, name) != 0) {
            close(efd);
            errno = ENAMETOOLONG;
            backmux_sandbox_set_err(err, err_cap, "overlay path too long: '%s/%s'", root, name);
            return -1;
        }
        int rc = backmux_sandbox_bind_mount_fd(efd, S_ISDIR(st.st_mode), dst, true, err, err_cap);
        int saved = errno;
        close(efd);
        if (rc != 0) errno = saved;
        return rc;
    }
    if (!S_ISLNK(st.st_mode)) return 0;

    char link_target[BACKMUX_PATH_MAX];
    ssize_t rlen = readlinkat(root_fd, name, link_target, sizeof(link_target) - 1);
    if (rlen <= 0) return 0;
    link_target[rlen] = '\0';

    char full[BACKMUX_PATH_MAX], resolved[PATH_MAX], mount_abs[BACKMUX_PATH_MAX];
    if (backmux_checked_snprintf(full, sizeof(full), "%s/%s", root, name) != 0 ||
        realpath(full, resolved) == NULL) {
        return 0; /* dangling symlink */
    }
    if (is_under_hidden(cfg, resolved)) return 0;
    if (normalize_symlink_target(root, link_target, mount_abs, sizeof(mount_abs)) != 0 ||
        strcmp(mount_abs, "/") == 0 || is_under_hidden(cfg, mount_abs)) {
        return 0;
    }
    int tfd = backmux_sandbox_open_nofollow(resolved, false);
    if (tfd < 0) return 0;
    struct stat tst;
    if (fstat(tfd, &tst) != 0 || (!S_ISREG(tst.st_mode) && !S_ISDIR(tst.st_mode))) {
        close(tfd);
        return 0;
    }
    char dst_target[BACKMUX_PATH_MAX];
    if (backmux_sandbox_join_newroot(newroot, mount_abs, dst_target, sizeof(dst_target)) != 0) {
        close(tfd);
        errno = ENAMETOOLONG;
        backmux_sandbox_set_err(err, err_cap, "symlink target path too long: '%s'", mount_abs);
        return -1;
    }
    int rc = backmux_sandbox_bind_mount_fd(tfd, S_ISDIR(tst.st_mode), dst_target, true, err, err_cap);
    int saved = errno;
    close(tfd);
    if (rc != 0) errno = saved;
    return rc;
}

static int mount_tmpfs_overlay_entry(const char *root, int root_fd,
                                     const char *dst_root, const char *name,
                                     char *err, size_t err_cap) {
    struct stat st;
    if (fstatat(root_fd, name, &st, AT_SYMLINK_NOFOLLOW) != 0 || !S_ISDIR(st.st_mode)) {
        errno = EPERM;
        backmux_sandbox_set_err(err, err_cap,
                                "sandbox tmpfs entry '%s/%s' refused (missing, symlink, or non-directory)",
                                root, name);
        return -1;
    }
    char dst[BACKMUX_PATH_MAX];
    if (backmux_checked_snprintf(dst, sizeof(dst), "%s/%s", dst_root, name) != 0) {
        errno = ENAMETOOLONG;
        backmux_sandbox_set_err(err, err_cap, "tmpfs entry path too long: '%s/%s'", root, name);
        return -1;
    }
    if (mount("tmpfs", dst, "tmpfs", MS_NOSUID | MS_NODEV, "mode=0700") != 0) {
        backmux_sandbox_set_err(err, err_cap, "failed to mount private tmpfs over '%s/%s': %s",
                                root, name, strerror(errno));
        return -1;
    }
    return 0;
}

static int mount_staged_files(const struct backmux_sandbox_cfg *cfg,
                              const char *newroot, const char *root,
                              int root_fd, const char *dst_root,
                              char *err, size_t err_cap) {
    bool need_stage = false;
    for (int i = 0; i < cfg->ephemeral_file_count; i++) {
        if (direct_child_name(root, cfg->ephemeral_files[i])) { need_stage = true; break; }
    }
    if (!need_stage) {
        for (int i = 0; i < cfg->seed_count; i++) {
            if (direct_child_name(root, cfg->seed_files[i].dst)) { need_stage = true; break; }
        }
    }
    if (!need_stage) return 0;

    char stage_dir[BACKMUX_PATH_MAX] = "";
    if (backmux_sandbox_join_newroot(newroot, "/.bm_eph", stage_dir, sizeof(stage_dir)) != 0) {
        errno = ENAMETOOLONG;
        backmux_sandbox_set_err(err, err_cap, "ephemeral file staging path too long");
        return -1;
    }
    if (mkdir(stage_dir, 0700) != 0 ||
        mount("tmpfs", stage_dir, "tmpfs", MS_NOSUID | MS_NODEV, "mode=0700,size=32m") != 0) {
        backmux_sandbox_set_err(err, err_cap, "failed to mount ephemeral file staging tmpfs: %s",
                                strerror(errno));
        (void)rmdir(stage_dir);
        return -1;
    }

    int rc = 0;
    for (int i = 0; i < cfg->ephemeral_file_count && rc == 0; i++) {
        const char *name = direct_child_name(root, cfg->ephemeral_files[i]);
        if (!name) continue;
        struct stat st;
        if (fstatat(root_fd, name, &st, AT_SYMLINK_NOFOLLOW) != 0) {
            if (errno == ENOENT) continue;
            backmux_sandbox_set_err(err, err_cap, "failed to inspect ephemeral file '%s/%s': %s",
                                    root, name, strerror(errno));
            rc = -1;
            break;
        }
        if (!S_ISREG(st.st_mode)) {
            errno = EPERM;
            backmux_sandbox_set_err(err, err_cap,
                                    "sandbox ephemeral file '%s/%s' refused (symlink or non-regular file)",
                                    root, name);
            rc = -1;
            break;
        }
        char sfile[BACKMUX_PATH_MAX], dst[BACKMUX_PATH_MAX];
        if (backmux_checked_snprintf(sfile, sizeof(sfile), "%s/e_%d", stage_dir, i) != 0 ||
            backmux_checked_snprintf(dst, sizeof(dst), "%s/%s", dst_root, name) != 0) {
            errno = ENAMETOOLONG;
            rc = -1;
            break;
        }
        int fd = open(sfile, O_WRONLY | O_CREAT | O_EXCL | O_NOFOLLOW | O_CLOEXEC, 0600);
        if (fd < 0) {
            backmux_sandbox_set_err(err, err_cap, "failed to create ephemeral file '%s': %s",
                                    name, strerror(errno));
            rc = -1;
            break;
        }
        close(fd);
        if (backmux_sandbox_bind_mount_path(sfile, dst, false, err, err_cap) != 0) {
            rc = -1;
            break;
        }
    }

    for (int i = 0; i < cfg->seed_count && rc == 0; i++) {
        const char *name = direct_child_name(root, cfg->seed_files[i].dst);
        if (!name) continue;
        struct stat st;
        if (fstatat(root_fd, name, &st, AT_SYMLINK_NOFOLLOW) != 0) {
            if (errno == ENOENT) continue;
            backmux_sandbox_set_err(err, err_cap, "failed to inspect seeded file '%s/%s': %s",
                                    root, name, strerror(errno));
            rc = -1;
            break;
        }
        if (!S_ISREG(st.st_mode)) {
            errno = EPERM;
            backmux_sandbox_set_err(err, err_cap,
                                    "sandbox seeded file '%s/%s' refused (symlink or non-regular file)",
                                    root, name);
            rc = -1;
            break;
        }
        char sfile[BACKMUX_PATH_MAX], dst[BACKMUX_PATH_MAX];
        if (backmux_checked_snprintf(sfile, sizeof(sfile), "%s/s_%d", stage_dir, i) != 0 ||
            backmux_checked_snprintf(dst, sizeof(dst), "%s/%s", dst_root, name) != 0) {
            errno = ENAMETOOLONG;
            rc = -1;
            break;
        }
        if (backmux_sandbox_copy_seed_to_path(cfg->seed_files[i].src, sfile, err, err_cap) != 0) {
            rc = -1;
            break;
        }
        struct stat sst;
        if (lstat(sfile, &sst) == 0 &&
            backmux_sandbox_bind_mount_path(sfile, dst, false, err, err_cap) != 0) {
            rc = -1;
            break;
        }
    }

    int saved = errno;
    (void)umount2(stage_dir, MNT_DETACH);
    (void)rmdir(stage_dir);
    if (rc != 0) errno = saved;
    return rc;
}

static int mount_one_rw_root(const struct backmux_sandbox_cfg *cfg,
                             const char *newroot, const char *root,
                             char *err, size_t err_cap) {
    int root_fd = backmux_sandbox_open_nofollow(root, true);
    if (root_fd < 0) {
        backmux_sandbox_set_err(err, err_cap, "failed to open harness root '%s' safely: %s",
                                root, strerror(errno));
        return -1;
    }
    char proc_path[64];
    snprintf(proc_path, sizeof(proc_path), "/proc/self/fd/%d", root_fd);
    int scan_fd = open(proc_path, O_RDONLY | O_DIRECTORY | O_CLOEXEC);
    if (scan_fd < 0) {
        int saved = errno;
        close(root_fd);
        errno = saved;
        backmux_sandbox_set_err(err, err_cap, "failed to scan harness root '%s': %s",
                                root, strerror(saved));
        return -1;
    }
    DIR *d = fdopendir(scan_fd);
    if (!d) {
        int saved = errno;
        close(scan_fd);
        close(root_fd);
        errno = saved;
        backmux_sandbox_set_err(err, err_cap, "fdopendir failed for harness root '%s': %s",
                                root, strerror(saved));
        return -1;
    }

    char dst_root[BACKMUX_PATH_MAX];
    if (backmux_sandbox_join_newroot(newroot, root, dst_root, sizeof(dst_root)) != 0 ||
        backmux_sandbox_bind_mount_fd(root_fd, true, dst_root, false, err, err_cap) != 0) {
        int saved = errno;
        closedir(d);
        close(root_fd);
        errno = saved;
        return -1;
    }

    /* Default-deny read-only for every existing entry in root unless explicitly
     * allow-listed as writable (rw_entry) or overmounted as private tmpfs/file. */
    int rc = 0;
    struct dirent *de;
    while (rc == 0 && (de = readdir(d)) != NULL) {
        if (strcmp(de->d_name, ".") == 0 || strcmp(de->d_name, "..") == 0) continue;
        char full[BACKMUX_PATH_MAX];
        if (backmux_checked_snprintf(full, sizeof(full), "%s/%s", root, de->d_name) != 0) continue;
        if (is_in_list_exact(cfg->rw_tmpfs_entries, cfg->rw_tmpfs_entry_count, full) ||
            is_in_list_exact(cfg->ephemeral_files, cfg->ephemeral_file_count, full) ||
            is_seed_dst_exact(cfg, full) ||
            is_rw_entry_allowed(cfg, root, de->d_name)) {
            continue;
        }
        rc = mount_ro_overlay_entry(cfg, newroot, root, dirfd(d), dst_root, de->d_name, err, err_cap);
    }
    for (int i = 0; i < cfg->rw_tmpfs_entry_count && rc == 0; i++) {
        const char *name = direct_child_name(root, cfg->rw_tmpfs_entries[i]);
        if (!name) continue;
        rc = mount_tmpfs_overlay_entry(root, dirfd(d), dst_root, name, err, err_cap);
    }
    if (rc == 0) {
        rc = mount_staged_files(cfg, newroot, root, dirfd(d), dst_root, err, err_cap);
    }

    int saved = errno;
    closedir(d);
    close(root_fd);
    if (rc != 0) errno = saved;
    return rc;
}

int backmux_sandbox_linux_rw_roots(const struct backmux_sandbox_cfg *cfg,
                                   const char *newroot,
                                   char *err, size_t err_cap) {
    for (int i = 0; i < cfg->rw_root_count; i++) {
        if (mount_one_rw_root(cfg, newroot, cfg->rw_roots[i], err, err_cap) != 0) return -1;
    }
    /* Copy standalone seed files whose destination is outside tmpfs_root and rw_root
     * (e.g. host ~/.claude.json seeded into private per-launch HOME). */
    for (int i = 0; i < cfg->seed_count; i++) {
        if (backmux_sandbox_is_under_tmpfs_root(cfg, cfg->seed_files[i].dst) ||
            backmux_sandbox_is_under_rw_root(cfg, cfg->seed_files[i].dst)) {
            continue;
        }
        char dst[BACKMUX_PATH_MAX];
        if (backmux_sandbox_join_newroot(newroot, cfg->seed_files[i].dst, dst, sizeof(dst)) != 0) {
            backmux_sandbox_set_err(err, err_cap, "seed destination path too long: '%s'",
                                    cfg->seed_files[i].dst);
            return -1;
        }
        char parent[BACKMUX_PATH_MAX];
        snprintf(parent, sizeof(parent), "%s", dst);
        char *slash = strrchr(parent, '/');
        if (slash && slash > parent) {
            *slash = '\0';
            if (backmux_sandbox_mkdir_p(parent, 0700) != 0) {
                backmux_sandbox_set_err(err, err_cap, "failed to create seed parent for '%s': %s",
                                        cfg->seed_files[i].dst, strerror(errno));
                return -1;
            }
        }
        if (backmux_sandbox_copy_seed_to_path(cfg->seed_files[i].src, dst, err, err_cap) != 0) {
            return -1;
        }
    }
    return 0;
}

#else
typedef int backmux_sandbox_linux_rw_root_unused_t;
#endif /* __linux__ */
