#include "backmux/config.h"
#include "backmux/core.h"
#include "sandbox_internal.h"

#ifdef __linux__
#include <sys/mount.h>

#define SEED_FILE_MAX_BYTES (16U * 1024U * 1024U)

bool backmux_sandbox_is_under_tmpfs_root(const struct backmux_sandbox_cfg *cfg, const char *p) {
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

static bool is_ephemeral_exact(const struct backmux_sandbox_cfg *cfg, const char *p) {
    for (int i = 0; i < cfg->ephemeral_count; i++) {
        if (strcmp(cfg->ephemeral_paths[i], p) == 0) return true;
    }
    return false;
}

static bool is_seed_dst_exact(const struct backmux_sandbox_cfg *cfg, const char *p) {
    for (int i = 0; i < cfg->seed_count; i++) {
        if (strcmp(cfg->seed_files[i].dst, p) == 0) return true;
    }
    return false;
}

enum proj_kind { PROJ_REG, PROJ_DIR, PROJ_SYMLINK };

struct root_proj_entry {
    char name[NAME_MAX + 1];
    enum proj_kind kind;
    int fd;
    bool is_rw;
    char link_target[BACKMUX_PATH_MAX];
};

static int copy_seed_file(const struct backmux_sandbox_seed *seed, char *err, size_t err_cap) {
    int pfd = backmux_sandbox_open_nofollow(seed->src, false);
    if (pfd < 0) {
        if (errno == ENOENT) return 0; /* optional: user has no source file yet */
        backmux_sandbox_set_err(err, err_cap, "failed to open seed source '%s': %s",
                                seed->src, strerror(errno));
        return -1;
    }
    struct stat st;
    if (fstat(pfd, &st) != 0) {
        int saved = errno;
        close(pfd);
        errno = saved;
        backmux_sandbox_set_err(err, err_cap, "failed to stat seed source '%s': %s",
                                seed->src, strerror(saved));
        return -1;
    }
    if (!S_ISREG(st.st_mode)) {
        close(pfd);
        errno = EPERM;
        backmux_sandbox_set_err(err, err_cap, "seed source '%s' is not a regular file", seed->src);
        return -1;
    }
    if ((uint64_t)st.st_size > SEED_FILE_MAX_BYTES) {
        close(pfd);
        errno = EFBIG;
        backmux_sandbox_set_err(err, err_cap, "seed source '%s' exceeds 16 MiB limit", seed->src);
        return -1;
    }
    char proc_path[64];
    snprintf(proc_path, sizeof(proc_path), "/proc/self/fd/%d", pfd);
    int rfd = open(proc_path, O_RDONLY | O_CLOEXEC);
    int rerr = errno;
    close(pfd);
    if (rfd < 0) {
        errno = rerr;
        backmux_sandbox_set_err(err, err_cap, "failed to read seed source '%s': %s",
                                seed->src, strerror(rerr));
        return -1;
    }
    int wfd = open(seed->dst, O_WRONLY | O_CREAT | O_TRUNC | O_NOFOLLOW | O_CLOEXEC, 0600);
    if (wfd < 0) {
        int saved = errno;
        close(rfd);
        errno = saved;
        backmux_sandbox_set_err(err, err_cap, "failed to create seeded file '%s': %s",
                                seed->dst, strerror(saved));
        return -1;
    }
    char buf[8192];
    size_t total = 0;
    for (;;) {
        ssize_t nr = read(rfd, buf, sizeof(buf));
        if (nr == 0) break;
        if (nr < 0) {
            if (errno == EINTR) continue;
            int saved = errno;
            close(rfd);
            close(wfd);
            errno = saved;
            backmux_sandbox_set_err(err, err_cap, "failed reading seed source '%s': %s",
                                    seed->src, strerror(saved));
            return -1;
        }
        total += (size_t)nr;
        if (total > SEED_FILE_MAX_BYTES) {
            close(rfd);
            close(wfd);
            errno = EFBIG;
            backmux_sandbox_set_err(err, err_cap, "seed source '%s' exceeded 16 MiB while reading", seed->src);
            return -1;
        }
        if (backmux_write_all(wfd, buf, (size_t)nr) != 0) {
            int saved = errno;
            close(rfd);
            close(wfd);
            errno = saved;
            backmux_sandbox_set_err(err, err_cap, "failed writing seeded file '%s': %s",
                                    seed->dst, strerror(saved));
            return -1;
        }
    }
    close(rfd);
    close(wfd);
    return 0;
}

static int mount_one_tmpfs_root(const struct backmux_sandbox_cfg *cfg, const char *root,
                                char *err, size_t err_cap) {
    int dir_fd = open(root, O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC);
    if (dir_fd < 0) {
        if (errno == ENOENT) return 0;
        backmux_sandbox_set_err(err, err_cap, "failed to open harness root '%s': %s", root, strerror(errno));
        return -1;
    }
    int dup_fd = dup(dir_fd);
    if (dup_fd < 0) {
        int saved = errno;
        close(dir_fd);
        errno = saved;
        backmux_sandbox_set_err(err, err_cap, "dup failed for harness root '%s': %s", root, strerror(saved));
        return -1;
    }
    DIR *d = fdopendir(dup_fd);
    if (!d) {
        int saved = errno;
        close(dup_fd);
        close(dir_fd);
        errno = saved;
        backmux_sandbox_set_err(err, err_cap, "fdopendir failed for harness root '%s': %s", root, strerror(saved));
        return -1;
    }

    size_t cap = 32;
    size_t n = 0;
    struct root_proj_entry *ents = calloc(cap, sizeof(*ents));
    if (!ents) {
        closedir(d);
        close(dir_fd);
        errno = ENOMEM;
        backmux_sandbox_set_err(err, err_cap, "out of memory projecting harness root '%s'", root);
        return -1;
    }

    int rc = 0;
    struct dirent *de;
    while ((de = readdir(d)) != NULL) {
        if (strcmp(de->d_name, ".") == 0 || strcmp(de->d_name, "..") == 0) continue;
        char full[BACKMUX_PATH_MAX];
        if (backmux_checked_snprintf(full, sizeof(full), "%s/%s", root, de->d_name) != 0) continue;
        if (is_ephemeral_exact(cfg, full) || is_seed_dst_exact(cfg, full)) continue;

        struct stat st;
        if (fstatat(dir_fd, de->d_name, &st, AT_SYMLINK_NOFOLLOW) != 0) continue;
        if (!S_ISDIR(st.st_mode) && !S_ISREG(st.st_mode) && !S_ISLNK(st.st_mode)) continue;

        if (n == cap) {
            size_t ncap = cap * 2;
            struct root_proj_entry *next = realloc(ents, ncap * sizeof(*ents));
            if (!next) {
                errno = ENOMEM;
                backmux_sandbox_set_err(err, err_cap, "out of memory growing harness projection for '%s'", root);
                rc = -1;
                break;
            }
            ents = next;
            cap = ncap;
        }
        struct root_proj_entry *e = &ents[n];
        memset(e, 0, sizeof(*e));
        e->fd = -1;
        snprintf(e->name, sizeof(e->name), "%s", de->d_name);

        if (S_ISLNK(st.st_mode)) {
            ssize_t rlen = readlinkat(dir_fd, de->d_name, e->link_target, sizeof(e->link_target) - 1);
            if (rlen < 0) {
                backmux_sandbox_set_err(err, err_cap, "readlinkat failed for '%s': %s", full, strerror(errno));
                rc = -1;
                break;
            }
            e->link_target[rlen] = '\0';
            e->kind = PROJ_SYMLINK;
        } else {
            int efd = openat(dir_fd, de->d_name, O_PATH | O_NOFOLLOW | O_CLOEXEC);
            if (efd < 0) {
                backmux_sandbox_set_err(err, err_cap, "openat failed for '%s': %s", full, strerror(errno));
                rc = -1;
                break;
            }
            e->fd = efd;
            e->kind = S_ISDIR(st.st_mode) ? PROJ_DIR : PROJ_REG;
            e->is_rw = is_rw_path_exact(cfg, full);
        }
        n++;
    }
    closedir(d);
    close(dir_fd);
    if (rc != 0) goto out;

    if (mount("tmpfs", root, "tmpfs", MS_NOSUID | MS_NODEV, "mode=0700") != 0) {
        backmux_sandbox_set_err(err, err_cap, "failed to mount tmpfs over harness root '%s': %s",
                                root, strerror(errno));
        rc = -1;
        goto out;
    }

    for (size_t i = 0; i < n; i++) {
        char dst[BACKMUX_PATH_MAX];
        if (backmux_checked_snprintf(dst, sizeof(dst), "%s/%s", root, ents[i].name) != 0) continue;
        if (ents[i].kind == PROJ_SYMLINK) {
            if (symlink(ents[i].link_target, dst) != 0) {
                backmux_sandbox_set_err(err, err_cap, "failed to recreate symlink '%s': %s", dst, strerror(errno));
                rc = -1;
                goto out;
            }
            continue;
        }
        char src[64];
        snprintf(src, sizeof(src), "/proc/self/fd/%d", ents[i].fd);
        if (ents[i].kind == PROJ_DIR) {
            if (mkdir(dst, 0700) != 0 && errno != EEXIST) {
                backmux_sandbox_set_err(err, err_cap, "mkdir failed for harness entry '%s': %s", dst, strerror(errno));
                rc = -1;
                goto out;
            }
        } else {
            int f = open(dst, O_WRONLY | O_CREAT | O_EXCL | O_NOFOLLOW | O_CLOEXEC, 0600);
            if (f < 0) {
                backmux_sandbox_set_err(err, err_cap, "open failed for harness entry '%s': %s", dst, strerror(errno));
                rc = -1;
                goto out;
            }
            close(f);
        }
        unsigned long bflags = (ents[i].kind == PROJ_DIR) ? (MS_BIND | MS_REC) : MS_BIND;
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

    /* Copy any seed_file entries whose destination lies inside this tmpfs root. */
    for (int i = 0; i < cfg->seed_count; i++) {
        if (backmux_sandbox_path_is_under(cfg->seed_files[i].dst, root) &&
            strcmp(cfg->seed_files[i].dst, root) != 0) {
            if (copy_seed_file(&cfg->seed_files[i], err, err_cap) != 0) {
                rc = -1;
                goto out;
            }
        }
    }

out:
    for (size_t i = 0; i < n; i++) {
        if (ents[i].fd >= 0) close(ents[i].fd);
    }
    free(ents);
    return rc;
}

int backmux_sandbox_linux_tmpfs_roots(const struct backmux_sandbox_cfg *cfg,
                                      char *err, size_t err_cap) {
    for (int i = 0; i < cfg->tmpfs_root_count; i++) {
        if (mount_one_tmpfs_root(cfg, cfg->tmpfs_roots[i], err, err_cap) != 0) return -1;
    }
    return 0;
}

#else
typedef int backmux_sandbox_linux_tmpfs_root_unused_t;
#endif /* __linux__ */
