#include "backmux/config.h"
#include "backmux/core.h"
#include "sandbox_internal.h"

/* Safe no-symlink host filesystem preparation helpers for sandbox harnesses. */

static int open_dir_nofollow(const char *base_dir, const char *rel_dir,
                             bool create_missing, char *err, size_t err_cap) {
#ifdef __linux__
    int cur = backmux_sandbox_open_nofollow(base_dir, true);
#else
    int cur = open(base_dir, O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC);
#endif
    if (cur < 0) {
        backmux_sandbox_set_err(err, err_cap, "cannot open '%s' safely: %s", base_dir, strerror(errno));
        return -1;
    }
    const char *p = rel_dir ? rel_dir : "";
    while (*p) {
        while (*p == '/') p++;
        if (!*p) break;
        const char *end = p;
        while (*end && *end != '/') end++;
        size_t clen = (size_t)(end - p);
        if (clen == 0 || clen >= NAME_MAX + 1 ||
            (clen == 2 && p[0] == '.' && p[1] == '.') ||
            (clen == 1 && p[0] == '.')) {
            close(cur);
            errno = EINVAL;
            backmux_sandbox_set_err(err, err_cap, "invalid harness relative path '%s'", rel_dir);
            return -1;
        }
        char comp[NAME_MAX + 1];
        memcpy(comp, p, clen);
        comp[clen] = '\0';
        int open_flags = O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC;
#ifdef O_PATH
        open_flags = O_PATH | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC;
#endif
        int next = openat(cur, comp, open_flags);
        if (next < 0 && errno == ENOENT && create_missing) {
            if (mkdirat(cur, comp, 0700) != 0 && errno != EEXIST) {
                int saved = errno;
                close(cur);
                errno = saved;
                backmux_sandbox_set_err(err, err_cap, "failed to create harness directory '%s/%s': %s",
                                        base_dir, rel_dir, strerror(saved));
                return -1;
            }
            next = openat(cur, comp, open_flags);
        }
        if (next < 0) {
            int saved = errno;
            close(cur);
            errno = saved;
            backmux_sandbox_set_err(err, err_cap, "sandbox harness path '%s/%s' refused (symlink or non-directory): %s",
                                    base_dir, rel_dir, strerror(saved));
            return -1;
        }
        close(cur);
        cur = next;
        p = end;
    }
    return cur;
}

static bool has_json_suffix(const char *name) {
    size_t n = strlen(name);
    return n > 5 && strcmp(name + n - 5, ".json") == 0;
}

static int split_parent_leaf(const char *rel_path, char *parent, size_t parent_cap,
                             const char **leaf_out, char *err, size_t err_cap) {
    const char *slash = strrchr(rel_path, '/');
    const char *leaf = rel_path;
    parent[0] = '\0';
    if (slash) {
        size_t plen = (size_t)(slash - rel_path);
        if (plen >= parent_cap) {
            errno = ENAMETOOLONG;
            backmux_sandbox_set_err(err, err_cap, "harness path too long: '%s'", rel_path);
            return -1;
        }
        memcpy(parent, rel_path, plen);
        parent[plen] = '\0';
        leaf = slash + 1;
    }
    if (!leaf[0] || strcmp(leaf, ".") == 0 || strcmp(leaf, "..") == 0) {
        errno = EINVAL;
        backmux_sandbox_set_err(err, err_cap, "invalid harness file path '%s'", rel_path);
        return -1;
    }
    *leaf_out = leaf;
    return 0;
}

int backmux_sandbox_harness_ensure_dir(const char *base_dir, const char *rel_path,
                                       char *err, size_t err_cap) {
    int fd = open_dir_nofollow(base_dir, rel_path, true, err, err_cap);
    if (fd < 0) return -1;
    close(fd);
    return 0;
}

int backmux_sandbox_harness_ensure_placeholder(const char *base_dir, const char *name,
                                               int kind, char *err, size_t err_cap) {
    int pfd = open_dir_nofollow(base_dir, "", false, err, err_cap);
    if (pfd < 0) return -1;
    struct stat st;
    if (fstatat(pfd, name, &st, AT_SYMLINK_NOFOLLOW) == 0) {
        close(pfd);
        return 0; /* already exists (file, dir, or symlink); default-deny RO handles it */
    }
    if (errno != ENOENT) {
        int saved = errno;
        close(pfd);
        errno = saved;
        backmux_sandbox_set_err(err, err_cap, "failed to inspect '%s/%s': %s",
                                base_dir, name, strerror(saved));
        return -1;
    }
    if (kind == 0) {
        int rc = mkdirat(pfd, name, 0700);
        int saved = errno;
        close(pfd);
        if (rc != 0 && saved != EEXIST) {
            errno = saved;
            backmux_sandbox_set_err(err, err_cap, "failed to create placeholder dir '%s/%s': %s",
                                    base_dir, name, strerror(saved));
            return -1;
        }
        return 0;
    }
    int fd = openat(pfd, name, O_WRONLY | O_CREAT | O_EXCL | O_NOFOLLOW | O_CLOEXEC, 0600);
    int saved = errno;
    close(pfd);
    if (fd < 0) {
        if (saved == EEXIST) return 0;
        errno = saved;
        backmux_sandbox_set_err(err, err_cap, "failed to create placeholder file '%s/%s': %s",
                                base_dir, name, strerror(saved));
        return -1;
    }
    if (kind == 2 && backmux_write_all(fd, "{}\n", 3) != 0) {
        int werr = errno;
        close(fd);
        errno = werr;
        backmux_sandbox_set_err(err, err_cap, "failed to initialize placeholder JSON '%s/%s': %s",
                                base_dir, name, strerror(werr));
        return -1;
    }
    close(fd);
    return 0;
}

int backmux_sandbox_harness_ensure_file(const char *home, const char *rel_path,
                                        char *err, size_t err_cap) {
    char parent[BACKMUX_PATH_MAX];
    const char *leaf = NULL;
    if (split_parent_leaf(rel_path, parent, sizeof(parent), &leaf, err, err_cap) != 0) return -1;
    int pfd = open_dir_nofollow(home, parent, true, err, err_cap);
    if (pfd < 0) return -1;

    struct stat st;
    if (fstatat(pfd, leaf, &st, AT_SYMLINK_NOFOLLOW) == 0) {
        close(pfd);
        if (!S_ISREG(st.st_mode)) {
            errno = EPERM;
            backmux_sandbox_set_err(err, err_cap, "sandbox harness file '%s/%s' refused (symlink or non-regular file)",
                                    home, rel_path);
            return -1;
        }
        return 0;
    }
    if (errno != ENOENT) {
        int saved = errno;
        close(pfd);
        errno = saved;
        backmux_sandbox_set_err(err, err_cap, "failed to inspect harness file '%s/%s': %s",
                                home, rel_path, strerror(saved));
        return -1;
    }
    int fd = openat(pfd, leaf, O_WRONLY | O_CREAT | O_EXCL | O_NOFOLLOW | O_CLOEXEC, 0600);
    int saved = errno;
    close(pfd);
    if (fd < 0) {
        if (saved == EEXIST) return 0;
        errno = saved;
        backmux_sandbox_set_err(err, err_cap, "failed to create harness file '%s/%s': %s",
                                home, rel_path, strerror(saved));
        return -1;
    }
    if (has_json_suffix(leaf) && backmux_write_all(fd, "{}\n", 3) != 0) {
        int werr = errno;
        close(fd);
        errno = werr;
        backmux_sandbox_set_err(err, err_cap, "failed to initialize harness JSON '%s/%s': %s",
                                home, rel_path, strerror(werr));
        return -1;
    }
    close(fd);
    return 0;
}

int backmux_sandbox_harness_check_file(const char *home, const char *rel_path,
                                       char *err, size_t err_cap) {
    char parent[BACKMUX_PATH_MAX];
    const char *leaf = NULL;
    if (split_parent_leaf(rel_path, parent, sizeof(parent), &leaf, err, err_cap) != 0) return -1;
    int pfd = open_dir_nofollow(home, parent, false, err, err_cap);
    if (pfd < 0) {
        if (errno == ENOENT) {
            if (err && err_cap) err[0] = '\0';
            return 0; /* parent absent -> optional file absent */
        }
        return -1;
    }
    struct stat st;
    int rc = fstatat(pfd, leaf, &st, AT_SYMLINK_NOFOLLOW);
    int saved = errno;
    close(pfd);
    if (rc != 0) {
        if (saved == ENOENT) return 0;
        errno = saved;
        backmux_sandbox_set_err(err, err_cap, "failed to inspect harness file '%s/%s': %s",
                                home, rel_path, strerror(saved));
        return -1;
    }
    if (!S_ISREG(st.st_mode)) {
        errno = EPERM;
        backmux_sandbox_set_err(err, err_cap, "sandbox harness file '%s/%s' refused (symlink or non-regular file)",
                                home, rel_path);
        return -1;
    }
    return 1;
}
