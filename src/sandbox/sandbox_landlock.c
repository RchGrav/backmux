#include "backmux/config.h"
#include "sandbox_internal.h"

#ifdef __linux__
#include <sys/prctl.h>
#include <sys/syscall.h>

/* Raw Landlock ABI v6 scoping definitions for --network host so builds do not
 * depend on distro kernel-header versions. */
#ifndef SYS_landlock_create_ruleset
#if defined(__x86_64__) || defined(__aarch64__) || defined(__arm__) || defined(__riscv)
#define SYS_landlock_create_ruleset 444
#define SYS_landlock_restrict_self  446
#endif
#endif

#define BM_LL_CREATE_RULESET_VERSION    (1U << 0)
#define BM_LL_SCOPE_ABSTRACT_UNIX_SOCK  (1ULL << 0)
#define BM_LL_SCOPE_SIGNAL              (1ULL << 1)

struct bm_ll_ruleset_attr_v6 {
    uint64_t handled_access_fs;
    uint64_t handled_access_net;
    uint64_t scoped;
};

int backmux_sandbox_linux_landlock_scope(char *err, size_t err_cap) {
#ifndef SYS_landlock_create_ruleset
    errno = ENOSYS;
    backmux_sandbox_set_err(err, err_cap,
                            "--network host with --sandbox requires Linux Landlock ABI >= 6 to scope abstract Unix sockets and signals (unavailable on this architecture); use --network none");
    return -1;
#else
    long abi = syscall(SYS_landlock_create_ruleset, NULL, (size_t)0, BM_LL_CREATE_RULESET_VERSION);
    if (abi < 6) {
        int saved = abi < 0 ? errno : EOPNOTSUPP;
        errno = saved;
        if (abi < 0) {
            backmux_sandbox_set_err(err, err_cap,
                                    "--network host with --sandbox requires Linux Landlock ABI >= 6 to scope abstract Unix sockets and signals (Landlock unavailable: %s); use --network none",
                                    strerror(saved));
        } else {
            backmux_sandbox_set_err(err, err_cap,
                                    "--network host with --sandbox requires Linux Landlock ABI >= 6 to scope abstract Unix sockets and signals (kernel reports ABI %ld); use --network none",
                                    abi);
        }
        return -1;
    }

    struct bm_ll_ruleset_attr_v6 attr;
    memset(&attr, 0, sizeof(attr));
    attr.scoped = BM_LL_SCOPE_ABSTRACT_UNIX_SOCK | BM_LL_SCOPE_SIGNAL;

    int rfd = (int)syscall(SYS_landlock_create_ruleset, &attr, sizeof(attr), 0U);
    if (rfd < 0) {
        int saved = errno;
        backmux_sandbox_set_err(err, err_cap, "landlock_create_ruleset (ABI v6 scope) failed: %s", strerror(saved));
        errno = saved;
        return -1;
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
        backmux_sandbox_set_err(err, err_cap, "landlock_restrict_self (ABI v6 scope) failed: %s", strerror(saved));
        return -1;
    }
    close(rfd);
    return 0;
#endif
}

#else
typedef int backmux_sandbox_landlock_unused_t;
#endif /* __linux__ */
