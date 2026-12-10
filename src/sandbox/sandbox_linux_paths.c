#include "backmux/config.h"
#include "backmux/core.h"
#include "sandbox_internal.h"

#ifdef __linux__
#include <sys/mount.h>
#include <sys/statvfs.h>
#include <sys/syscall.h>

unsigned long backmux_sandbox_preserve_mount_flags(const char *path) {
    struct statvfs sv;
    unsigned long flags = MS_NOSUID | MS_NODEV;
    if (statvfs(path, &sv) == 0) {
#ifdef ST_NOEXEC
        if (sv.f_flag & ST_NOEXEC) flags |= MS_NOEXEC;
#endif
#ifdef ST_NOATIME
        if (sv.f_flag & ST_NOATIME) flags |= MS_NOATIME;
#endif
#ifdef ST_NODIRATIME
        if (sv.f_flag & ST_NODIRATIME) flags |= MS_NODIRATIME;
#endif
#ifdef ST_RELATIME
        if (sv.f_flag & ST_RELATIME) flags |= MS_RELATIME;
#endif
    }
    return flags;
}

bool backmux_sandbox_path_is_under(const char *path, const char *prefix) {
    if (!path || !prefix || !prefix[0]) return false;
    size_t plen = strlen(prefix);
    if (plen == 1 && prefix[0] == '/') return path[0] == '/';
    while (plen > 1 && prefix[plen - 1] == '/') plen--;
    return strncmp(path, prefix, plen) == 0 && (path[plen] == '\0' || path[plen] == '/');
}

struct bm_open_how {
    uint64_t flags;
    uint64_t mode;
    uint64_t resolve;
};

int backmux_sandbox_open_nofollow(const char *path, bool want_dir) {
    if (!path || path[0] != '/') {
        errno = EINVAL;
        return -1;
    }
#ifdef SYS_openat2
    {
        struct bm_open_how how;
        memset(&how, 0, sizeof(how));
        how.flags = (uint64_t)(O_PATH | O_CLOEXEC | (want_dir ? O_DIRECTORY : 0));
        how.resolve = 0x04ULL; /* RESOLVE_NO_SYMLINKS */
        long fd = syscall(SYS_openat2, AT_FDCWD, path, &how, sizeof(how));
        if (fd >= 0) return (int)fd;
        if (errno != ENOSYS) return -1;
    }
#endif
    int cur = open("/", O_PATH | O_DIRECTORY | O_CLOEXEC);
    if (cur < 0) return -1;
    const char *p = path;
    while (*p) {
        while (*p == '/') p++;
        if (!*p) break;
        const char *end = p;
        while (*end && *end != '/') end++;
        size_t clen = (size_t)(end - p);
        if (clen >= NAME_MAX + 1) {
            close(cur);
            errno = ENAMETOOLONG;
            return -1;
        }
        char comp[NAME_MAX + 1];
        memcpy(comp, p, clen);
        comp[clen] = '\0';
        bool last = (*end == '\0');
        int fl = O_PATH | O_NOFOLLOW | O_CLOEXEC | ((!last || want_dir) ? O_DIRECTORY : 0);
        int next = openat(cur, comp, fl);
        int saved = errno;
        close(cur);
        if (next < 0) {
            errno = saved;
            return -1;
        }
        cur = next;
        p = end;
    }
    return cur;
}

int backmux_sandbox_mkdir_p_tmpfs(const char *path, mode_t mode) {
    char tmp[BACKMUX_PATH_MAX];
    if (backmux_checked_snprintf(tmp, sizeof(tmp), "%s", path) != 0) {
        errno = ENAMETOOLONG;
        return -1;
    }
    for (char *p = tmp + 1; *p; p++) {
        if (*p == '/') {
            *p = '\0';
            if (mkdir(tmp, mode) != 0 && errno != EEXIST) return -1;
            *p = '/';
        }
    }
    if (mkdir(tmp, mode) != 0 && errno != EEXIST) return -1;
    return 0;
}

static void unescape_mountinfo_path(const char *src, char *dst, size_t cap) {
    size_t di = 0;
    for (size_t i = 0; src[i] && di + 1 < cap; i++) {
        if (src[i] == '\\' && src[i + 1] >= '0' && src[i + 1] <= '3' &&
            src[i + 2] >= '0' && src[i + 2] <= '7' &&
            src[i + 3] >= '0' && src[i + 3] <= '7') {
            int val = ((src[i + 1] - '0') << 6) | ((src[i + 2] - '0') << 3) | (src[i + 3] - '0');
            dst[di++] = (char)val;
            i += 3;
        } else {
            dst[di++] = src[i];
        }
    }
    dst[di] = '\0';
}

static bool is_virtual_fstype(const char *fs) {
    static const char *const virt[] = {
        "proc", "sysfs", "devtmpfs", "devpts", "tmpfs", "cgroup", "cgroup2",
        "mqueue", "hugetlbfs", "pstore", "securityfs", "debugfs", "tracefs",
        "configfs", "fusectl", "binfmt_misc", "autofs", "9p", "drvfs", "nsfs"
    };
    for (size_t i = 0; i < sizeof(virt) / sizeof(virt[0]); i++) {
        if (strcmp(fs, virt[i]) == 0) return true;
    }
    return false;
}

void backmux_sandbox_scan_mountinfo(char (*wsl_mps)[BACKMUX_PATH_MAX], int *wsl_count,
                                    char (*host_mps)[BACKMUX_PATH_MAX], int *host_count) {
    *wsl_count = 0;
    *host_count = 0;
    FILE *f = fopen("/proc/self/mountinfo", "r");
    if (!f) return;
    char line[BACKMUX_PATH_MAX * 2];
    while (fgets(line, sizeof(line), f)) {
        char *sep = strstr(line, " - ");
        if (!sep) continue;
        char *fstype = sep + 3;
        char *fs_end = fstype;
        while (*fs_end && *fs_end != ' ' && *fs_end != '\n') fs_end++;
        *fs_end = '\0';
        char *p = line;
        for (int field = 0; field < 4 && p; field++) {
            p = strchr(p, ' ');
            if (p) p++;
        }
        if (!p) continue;
        char *mp_end = strchr(p, ' ');
        if (!mp_end) continue;
        *mp_end = '\0';
        char mp[BACKMUX_PATH_MAX];
        unescape_mountinfo_path(p, mp, sizeof(mp));
        if (mp[0] != '/') continue;
        if (strcmp(fstype, "9p") == 0 || strcmp(fstype, "drvfs") == 0) {
            if (*wsl_count < BACKMUX_SANDBOX_MAX_SCAN_MOUNTS) {
                snprintf(wsl_mps[(*wsl_count)++], BACKMUX_PATH_MAX, "%s", mp);
            }
        } else if (!is_virtual_fstype(fstype) && strcmp(mp, "/") != 0) {
            if (*host_count < BACKMUX_SANDBOX_MAX_SCAN_MOUNTS) {
                snprintf(host_mps[(*host_count)++], BACKMUX_PATH_MAX, "%s", mp);
            }
        }
    }
    fclose(f);
}

#else
typedef int backmux_sandbox_linux_paths_unused_t;
#endif /* __linux__ */
