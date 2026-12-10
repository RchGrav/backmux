#include "backmux/config.h"
#include "backmux/core.h"
#include "sandbox_internal.h"

#ifdef __linux__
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

static void cleanup_created_git_dirs(const char *root_dir) {
    char manifest[BACKMUX_PATH_MAX];
    if (!root_dir || !root_dir[0] ||
        backmux_checked_snprintf(manifest, sizeof(manifest), "%s.gitdirs", root_dir) != 0) {
        return;
    }
    FILE *f = fopen(manifest, "r");
    if (!f) return;
    char line[BACKMUX_PATH_MAX + 2];
    while (fgets(line, sizeof(line), f) != NULL) {
        size_t len = strlen(line);
        while (len > 0 && (line[len - 1] == '\n' || line[len - 1] == '\r')) line[--len] = '\0';
        if (len > 0 && line[0] == '/') {
            /* rmdir only succeeds if the directory is still empty. */
            (void)rmdir(line);
        }
    }
    fclose(f);
    (void)unlink(manifest);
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
            if (strncmp(de->d_name, "root.", 5) == 0) {
                char root_path[BACKMUX_PATH_MAX];
                if (backmux_checked_snprintf(root_path, sizeof(root_path), "%s/%s",
                                             base_dir, de->d_name) == 0) {
                    cleanup_created_git_dirs(root_path);
                }
            }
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
    cleanup_created_git_dirs(root_dir);
    if (root_dir && root_dir[0]) rm_tree_path(root_dir);
    if (home_dir && home_dir[0]) rm_tree_path(home_dir);
}

#else
typedef int backmux_sandbox_linux_home_unused_t;
#endif /* __linux__ */
