#include "backmux/config.h"
#include "sandbox_internal.h"

#ifdef __linux__
#include <sys/prctl.h>
#include <sys/syscall.h>

/* Raw Landlock ABI v1-v4 definitions so cross-compiles do not depend on
 * distro kernel-header versions. */
#ifndef SYS_landlock_create_ruleset
#if defined(__x86_64__) || defined(__aarch64__) || defined(__arm__) || defined(__riscv)
#define SYS_landlock_create_ruleset 444
#define SYS_landlock_add_rule       445
#define SYS_landlock_restrict_self  446
#endif
#endif

#ifdef SYS_landlock_create_ruleset

#define BM_LL_CREATE_RULESET_VERSION (1U << 0)
#define BM_LL_RULE_PATH_BENEATH      1

#define BM_LL_FS_EXECUTE    (1ULL << 0)
#define BM_LL_FS_WRITE_FILE (1ULL << 1)
#define BM_LL_FS_READ_FILE  (1ULL << 2)
#define BM_LL_FS_READ_DIR   (1ULL << 3)
#define BM_LL_FS_REMOVE_DIR (1ULL << 4)
#define BM_LL_FS_REMOVE_FILE (1ULL << 5)
#define BM_LL_FS_MAKE_CHAR  (1ULL << 6)
#define BM_LL_FS_MAKE_DIR   (1ULL << 7)
#define BM_LL_FS_MAKE_REG   (1ULL << 8)
#define BM_LL_FS_MAKE_SOCK  (1ULL << 9)
#define BM_LL_FS_MAKE_FIFO  (1ULL << 10)
#define BM_LL_FS_MAKE_BLOCK (1ULL << 11)
#define BM_LL_FS_MAKE_SYM   (1ULL << 12)
#define BM_LL_FS_REFER      (1ULL << 13)
#define BM_LL_FS_TRUNCATE   (1ULL << 14)

#define BM_LL_FS_V1_ALL \
    (BM_LL_FS_EXECUTE | BM_LL_FS_WRITE_FILE | BM_LL_FS_READ_FILE | BM_LL_FS_READ_DIR | \
     BM_LL_FS_REMOVE_DIR | BM_LL_FS_REMOVE_FILE | BM_LL_FS_MAKE_CHAR | BM_LL_FS_MAKE_DIR | \
     BM_LL_FS_MAKE_REG | BM_LL_FS_MAKE_SOCK | BM_LL_FS_MAKE_FIFO | BM_LL_FS_MAKE_BLOCK | \
     BM_LL_FS_MAKE_SYM)

#define BM_LL_FS_FILE_ONLY \
    (BM_LL_FS_EXECUTE | BM_LL_FS_WRITE_FILE | BM_LL_FS_READ_FILE | BM_LL_FS_TRUNCATE)

struct bm_ll_ruleset_attr {
    uint64_t handled_access_fs;
};

struct bm_ll_path_beneath_attr {
    uint64_t allowed_access;
    int32_t parent_fd;
};

static int ll_add_path(int ruleset_fd, const char *path, uint64_t access, uint64_t handled) {
    if (!path || !path[0]) return 0;
    int fd = open(path, O_PATH | O_CLOEXEC);
    if (fd < 0) return 0; /* absent optional path */
    struct stat st;
    if (fstat(fd, &st) != 0) {
        close(fd);
        return 0;
    }
    uint64_t allowed = access & handled;
    if (!S_ISDIR(st.st_mode)) allowed &= BM_LL_FS_FILE_ONLY;
    if (allowed == 0) {
        close(fd);
        return 0;
    }
    struct bm_ll_path_beneath_attr attr;
    memset(&attr, 0, sizeof(attr));
    attr.allowed_access = allowed;
    attr.parent_fd = fd;
    long rc = syscall(SYS_landlock_add_rule, ruleset_fd, BM_LL_RULE_PATH_BENEATH, &attr, 0U);
    int saved = errno;
    close(fd);
    if (rc != 0) {
        errno = saved;
        return -1;
    }
    return 0;
}

int backmux_sandbox_linux_landlock(const struct backmux_sandbox_cfg *cfg,
                                   char *err, size_t err_cap) {
    if (!cfg || !cfg->read_only) return 0;

    long abi = syscall(SYS_landlock_create_ruleset, NULL, (size_t)0, BM_LL_CREATE_RULESET_VERSION);
    if (abi < 0) {
        if (errno == ENOSYS || errno == EOPNOTSUPP) return 0; /* kernel lacks Landlock */
        backmux_sandbox_set_err(err, err_cap, "landlock version check failed: %s", strerror(errno));
        return -1;
    }

    uint64_t handled = BM_LL_FS_V1_ALL;
    if (abi >= 2) handled |= BM_LL_FS_REFER;
    if (abi >= 3) handled |= BM_LL_FS_TRUNCATE;

    struct bm_ll_ruleset_attr ruleset = { .handled_access_fs = handled };
    int rfd = (int)syscall(SYS_landlock_create_ruleset, &ruleset, sizeof(ruleset), 0U);
    if (rfd < 0) {
        if (errno == ENOSYS || errno == EOPNOTSUPP) return 0;
        backmux_sandbox_set_err(err, err_cap, "landlock_create_ruleset failed: %s", strerror(errno));
        return -1;
    }

    uint64_t ro_mask = BM_LL_FS_EXECUTE | BM_LL_FS_READ_FILE | BM_LL_FS_READ_DIR;
    if (ll_add_path(rfd, "/", ro_mask, handled) != 0) {
        int saved = errno;
        close(rfd);
        errno = saved;
        backmux_sandbox_set_err(err, err_cap, "landlock rule for '/' failed: %s", strerror(saved));
        return -1;
    }

    /* Writable locations: cwd, /tmp, writable -v targets, --tmpfs paths, and stdio devices. */
    static const char *const dev_rw[] = {"/dev/null", "/dev/zero", "/dev/tty", "/dev/pts", "/dev/ptmx"};
    (void)ll_add_path(rfd, cfg->cwd, handled, handled);
    (void)ll_add_path(rfd, "/tmp", handled, handled);
    for (int i = 0; i < cfg->mount_count; i++) {
        if (!cfg->mounts[i].read_only) (void)ll_add_path(rfd, cfg->mounts[i].target, handled, handled);
    }
    for (int i = 0; i < cfg->tmpfs_count; i++) {
        (void)ll_add_path(rfd, cfg->tmpfs[i], handled, handled);
    }
    for (size_t i = 0; i < sizeof(dev_rw) / sizeof(dev_rw[0]); i++) {
        (void)ll_add_path(rfd, dev_rw[i], handled, handled);
    }

    if (prctl(PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0) {
        int saved = errno;
        close(rfd);
        errno = saved;
        backmux_sandbox_set_err(err, err_cap, "prctl(PR_SET_NO_NEW_PRIVS) failed: %s", strerror(saved));
        return -1;
    }
    if (syscall(SYS_landlock_restrict_self, rfd, 0U) != 0) {
        int saved = errno;
        close(rfd);
        errno = saved;
        backmux_sandbox_set_err(err, err_cap, "landlock_restrict_self failed: %s", strerror(saved));
        return -1;
    }
    close(rfd);
    return 0;
}

#else

int backmux_sandbox_linux_landlock(const struct backmux_sandbox_cfg *cfg,
                                   char *err, size_t err_cap) {
    (void)cfg;
    (void)err;
    (void)err_cap;
    return 0;
}

#endif /* SYS_landlock_create_ruleset */

#else
typedef int backmux_sandbox_landlock_unused_t;
#endif /* __linux__ */
