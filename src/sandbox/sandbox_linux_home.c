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

static void cleanup_git_placeholders(const char *root_dir) {
    char manifest[BACKMUX_PATH_MAX];
    if (!root_dir || !root_dir[0] ||
        backmux_checked_snprintf(manifest, sizeof(manifest), "%s.gitph", root_dir) != 0) {
        return;
    }
    FILE *f = fopen(manifest, "r");
    if (!f) return;
    char line[BACKMUX_PATH_MAX + 8];
    while (fgets(line, sizeof(line), f) != NULL) {
        size_t len = strlen(line);
        while (len > 0 && (line[len - 1] == '\n' || line[len - 1] == '\r')) line[--len] = '\0';
        if (len < 3 || line[1] != ' ') continue;
        char kind = line[0];
        const char *path = line + 2;
        struct stat st;
        if (lstat(path, &st) != 0 || !S_ISREG(st.st_mode)) continue;
        if (kind == 'E' && st.st_size == 0) {
            (void)unlink(path);
        } else if (kind == 'D' && st.st_size == 2) {
            int fd = open(path, O_RDONLY | O_NOFOLLOW | O_CLOEXEC);
            if (fd >= 0) {
                char buf[4] = {0};
                ssize_t n = read(fd, buf, sizeof(buf));
                close(fd);
                if (n == 2 && buf[0] == '.' && buf[1] == '\n') (void)unlink(path);
            }
        }
    }
    fclose(f);
    (void)unlink(manifest);
}

void backmux_sandbox_home_cleanup(const char *home_dir, const char *root_dir) {
    cleanup_git_placeholders(root_dir);
    if (root_dir && root_dir[0]) rm_tree_path(root_dir);
    if (home_dir && home_dir[0]) rm_tree_path(home_dir);
}

#else
typedef int backmux_sandbox_linux_home_unused_t;
#endif /* __linux__ */
