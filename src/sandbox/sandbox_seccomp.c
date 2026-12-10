#include "backmux/config.h"
#include "sandbox_internal.h"

#ifdef __linux__
#include <linux/audit.h>
#include <linux/filter.h>
#include <linux/seccomp.h>
#include <sched.h>
#include <stddef.h>
#include <sys/prctl.h>
#include <sys/syscall.h>

#if defined(__x86_64__) && defined(AUDIT_ARCH_X86_64)
#define BM_SECCOMP_ARCH AUDIT_ARCH_X86_64
#elif defined(__aarch64__) && defined(AUDIT_ARCH_AARCH64)
#define BM_SECCOMP_ARCH AUDIT_ARCH_AARCH64
#elif defined(__arm__) && defined(AUDIT_ARCH_ARM)
#define BM_SECCOMP_ARCH AUDIT_ARCH_ARM
#elif defined(__riscv) && (__riscv_xlen == 64) && defined(AUDIT_ARCH_RISCV64)
#define BM_SECCOMP_ARCH AUDIT_ARCH_RISCV64
#elif defined(__mips__) && defined(__MIPSEL__) && defined(AUDIT_ARCH_MIPSEL)
#define BM_SECCOMP_ARCH AUDIT_ARCH_MIPSEL
#endif

/* Fallback numbers for Linux 5.2+ mount API syscalls on unified-numbering arches. */
#if defined(__x86_64__) || defined(__aarch64__) || defined(__arm__) || defined(__riscv)
#ifndef SYS_open_tree
#define SYS_open_tree  428
#endif
#ifndef SYS_move_mount
#define SYS_move_mount 429
#endif
#ifndef SYS_fsopen
#define SYS_fsopen     430
#endif
#ifndef SYS_fsconfig
#define SYS_fsconfig   431
#endif
#ifndef SYS_fsmount
#define SYS_fsmount    432
#endif
#ifndef SYS_fspick
#define SYS_fspick     433
#endif
#endif

#ifdef BM_SECCOMP_ARCH

#define BM_BPF_MAX 128

struct bm_bpf_buf {
    struct sock_filter insns[BM_BPF_MAX];
    unsigned short len;
};

static bool bpf_emit(struct bm_bpf_buf *b, uint16_t code, uint8_t jt, uint8_t jf, uint32_t k) {
    if (b->len >= BM_BPF_MAX) return false;
    b->insns[b->len++] = (struct sock_filter){ .code = code, .jt = jt, .jf = jf, .k = k };
    return true;
}

static bool bpf_deny_syscall(struct bm_bpf_buf *b, uint32_t nr, uint32_t ret_action) {
    /* if (A == nr) return ret_action; */
    return bpf_emit(b, BPF_JMP | BPF_JEQ | BPF_K, 0, 1, nr) &&
           bpf_emit(b, BPF_RET | BPF_K, 0, 0, ret_action);
}

int backmux_sandbox_linux_seccomp(char *err, size_t err_cap) {
    struct bm_bpf_buf b;
    memset(&b, 0, sizeof(b));

    const uint32_t deny_eperm = SECCOMP_RET_ERRNO | ((uint32_t)EPERM & SECCOMP_RET_DATA);
    const uint32_t deny_enosys = SECCOMP_RET_ERRNO | ((uint32_t)ENOSYS & SECCOMP_RET_DATA);

    /* 1. Verify architecture. */
    if (!bpf_emit(&b, BPF_LD | BPF_W | BPF_ABS, 0, 0, (uint32_t)offsetof(struct seccomp_data, arch)) ||
        !bpf_emit(&b, BPF_JMP | BPF_JEQ | BPF_K, 1, 0, (uint32_t)BM_SECCOMP_ARCH) ||
        !bpf_emit(&b, BPF_RET | BPF_K, 0, 0, SECCOMP_RET_KILL_PROCESS)) {
        backmux_sandbox_set_err(err, err_cap, "seccomp filter overflow");
        return -1;
    }

    /* 2. Load syscall number. */
    if (!bpf_emit(&b, BPF_LD | BPF_W | BPF_ABS, 0, 0, (uint32_t)offsetof(struct seccomp_data, nr))) {
        backmux_sandbox_set_err(err, err_cap, "seccomp filter overflow");
        return -1;
    }

    /* 2b. On x86_64, kill any x32 ABI syscall (nr >= __X32_SYSCALL_BIT = 0x40000000). */
#ifdef __x86_64__
    if (!bpf_emit(&b, BPF_JMP | BPF_JGE | BPF_K, 0, 1, 0x40000000U) ||
        !bpf_emit(&b, BPF_RET | BPF_K, 0, 0, SECCOMP_RET_KILL_PROCESS)) {
        backmux_sandbox_set_err(err, err_cap, "seccomp filter overflow");
        return -1;
    }
#endif

    /* 3. Unconditionally blocked syscalls. */
    static const uint32_t blocked[] = {
#ifdef SYS_ptrace
        SYS_ptrace,
#endif
#ifdef SYS_mount
        SYS_mount,
#endif
#ifdef SYS_umount2
        SYS_umount2,
#endif
#ifdef SYS_open_tree
        SYS_open_tree,
#endif
#ifdef SYS_move_mount
        SYS_move_mount,
#endif
#ifdef SYS_fsopen
        SYS_fsopen,
#endif
#ifdef SYS_fsconfig
        SYS_fsconfig,
#endif
#ifdef SYS_fsmount
        SYS_fsmount,
#endif
#ifdef SYS_fspick
        SYS_fspick,
#endif
#ifdef SYS_mount_setattr
        SYS_mount_setattr,
#endif
#ifdef SYS_kexec_load
        SYS_kexec_load,
#endif
#ifdef SYS_init_module
        SYS_init_module,
#endif
#ifdef SYS_finit_module
        SYS_finit_module,
#endif
#ifdef SYS_bpf
        SYS_bpf,
#endif
#ifdef SYS_keyctl
        SYS_keyctl,
#endif
#ifdef SYS_setns
        SYS_setns,
#endif
#ifdef SYS_unshare
        SYS_unshare,
#endif
#ifdef SYS_io_uring_setup
        SYS_io_uring_setup,
#endif
#ifdef SYS_userfaultfd
        SYS_userfaultfd,
#endif
#ifdef SYS_perf_event_open
        SYS_perf_event_open,
#endif
    };
    for (size_t i = 0; i < sizeof(blocked) / sizeof(blocked[0]); i++) {
        if (!bpf_deny_syscall(&b, blocked[i], deny_eperm)) {
            backmux_sandbox_set_err(err, err_cap, "seccomp filter overflow");
            return -1;
        }
    }

    /* 4. Return ENOSYS for clone3 so libc falls back to clone() where CLONE_NEWUSER is filtered. */
#ifdef SYS_clone3
    if (!bpf_deny_syscall(&b, SYS_clone3, deny_enosys)) {
        backmux_sandbox_set_err(err, err_cap, "seccomp filter overflow");
        return -1;
    }
#else
    (void)deny_enosys;
#endif

    /* 5. Block clone() with CLONE_NEWUSER in arg0. */
#if defined(SYS_clone) && defined(CLONE_NEWUSER)
    if (!bpf_emit(&b, BPF_JMP | BPF_JEQ | BPF_K, 0, 3, (uint32_t)SYS_clone) ||
        !bpf_emit(&b, BPF_LD | BPF_W | BPF_ABS, 0, 0, (uint32_t)offsetof(struct seccomp_data, args[0])) ||
        !bpf_emit(&b, BPF_JMP | BPF_JSET | BPF_K, 0, 1, (uint32_t)CLONE_NEWUSER) ||
        !bpf_emit(&b, BPF_RET | BPF_K, 0, 0, deny_eperm) ||
        !bpf_emit(&b, BPF_LD | BPF_W | BPF_ABS, 0, 0, (uint32_t)offsetof(struct seccomp_data, nr))) {
        backmux_sandbox_set_err(err, err_cap, "seccomp filter overflow");
        return -1;
    }
#endif

    /* 6. Block ioctl(fd, TIOCSTI | TIOCLINUX, ...) to prevent terminal injection. */
#if defined(SYS_ioctl) && (defined(TIOCSTI) || defined(TIOCLINUX))
    {
        uint8_t skip = 1;
#ifdef TIOCSTI
        skip += 2;
#endif
#ifdef TIOCLINUX
        skip += 2;
#endif
        if (!bpf_emit(&b, BPF_JMP | BPF_JEQ | BPF_K, 0, skip, (uint32_t)SYS_ioctl) ||
            !bpf_emit(&b, BPF_LD | BPF_W | BPF_ABS, 0, 0, (uint32_t)offsetof(struct seccomp_data, args[1]))) {
            backmux_sandbox_set_err(err, err_cap, "seccomp filter overflow");
            return -1;
        }
#ifdef TIOCSTI
        if (!bpf_emit(&b, BPF_JMP | BPF_JEQ | BPF_K, 0, 1, (uint32_t)TIOCSTI) ||
            !bpf_emit(&b, BPF_RET | BPF_K, 0, 0, deny_eperm)) {
            backmux_sandbox_set_err(err, err_cap, "seccomp filter overflow");
            return -1;
        }
#endif
#ifdef TIOCLINUX
        if (!bpf_emit(&b, BPF_JMP | BPF_JEQ | BPF_K, 0, 1, (uint32_t)TIOCLINUX) ||
            !bpf_emit(&b, BPF_RET | BPF_K, 0, 0, deny_eperm)) {
            backmux_sandbox_set_err(err, err_cap, "seccomp filter overflow");
            return -1;
        }
#endif
    }
#endif

    /* 7. Default allow. */
    if (!bpf_emit(&b, BPF_RET | BPF_K, 0, 0, SECCOMP_RET_ALLOW)) {
        backmux_sandbox_set_err(err, err_cap, "seccomp filter overflow");
        return -1;
    }

    if (prctl(PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0) {
        backmux_sandbox_set_err(err, err_cap, "prctl(PR_SET_NO_NEW_PRIVS) failed: %s", strerror(errno));
        return -1;
    }
    struct sock_fprog prog = { .len = b.len, .filter = b.insns };
    if (prctl(PR_SET_SECCOMP, SECCOMP_MODE_FILTER, &prog) != 0) {
        backmux_sandbox_set_err(err, err_cap, "seccomp filter install failed: %s", strerror(errno));
        return -1;
    }
    return 0;
}

#else

int backmux_sandbox_linux_seccomp(char *err, size_t err_cap) {
    errno = ENOTSUP;
    backmux_sandbox_set_err(err, err_cap, "seccomp-BPF sandbox is not supported on this architecture");
    return -1;
}

#endif /* BM_SECCOMP_ARCH */

#else
typedef int backmux_sandbox_seccomp_unused_t;
#endif /* __linux__ */
