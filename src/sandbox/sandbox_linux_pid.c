#include "backmux/config.h"
#include "backmux/core.h"
#include "sandbox_internal.h"

#ifdef __linux__
#include <sched.h>
#include <sys/mount.h>
#include <sys/prctl.h>
#include <sys/syscall.h>

static volatile sig_atomic_t g_fwd_pid = 0;
static volatile sig_atomic_t g_init_pid = 0;
static volatile sig_atomic_t g_parent_died = 0;
static volatile sig_atomic_t g_pending_mask = 0;

enum {
    PEND_TERM  = 1 << 0,
    PEND_INT   = 1 << 1,
    PEND_HUP   = 1 << 2,
    PEND_QUIT  = 1 << 3,
    PEND_WINCH = 1 << 4
};

static sig_atomic_t pending_bit_for(int sig) {
    switch (sig) {
    case SIGTERM:  return PEND_TERM;
    case SIGINT:   return PEND_INT;
    case SIGHUP:   return PEND_HUP;
    case SIGQUIT:  return PEND_QUIT;
    case SIGWINCH: return PEND_WINCH;
    default:       return 0;
    }
}

static void forward_signal(int sig) {
    pid_t p = (pid_t)g_fwd_pid;
    if (p > 0) {
        (void)kill(p, sig);
    } else {
        sig_atomic_t bit = pending_bit_for(sig);
        if (bit) g_pending_mask |= bit;
    }
}

static void on_parent_death(int sig) {
    (void)sig;
    g_parent_died = 1;
    pid_t p = (pid_t)g_fwd_pid;
    if (p > 0) {
        (void)kill(p, SIGTERM);
    }
    if (g_init_pid > 0) alarm(1);
}

static void on_pdeath_alarm(int sig) {
    (void)sig;
    pid_t p = (pid_t)g_init_pid;
    if (g_parent_died && p > 0) (void)kill(p, SIGKILL);
}

static void install_signal_handlers(pid_t child, bool outer_sup, bool relay) {
    g_fwd_pid = (sig_atomic_t)child;
    struct sigaction sa;
    memset(&sa, 0, sizeof(sa));
    /* A group signal already reaches the workload. Relaying it from both
     * supervisors can interrupt a program while it handles the first signal.
     * An ACP broker or probe signals only the outer supervisor. */
    sa.sa_handler = relay ? forward_signal : SIG_IGN;
    /* Normal forwarded signals keep the caller's own grace period (no alarm).
     * Mask all 5 forwarded signals during forward_signal so a second early
     * signal cannot interrupt g_pending_mask |= bit and erase a bit. */
    static const int sigs[] = {SIGTERM, SIGINT, SIGHUP, SIGQUIT, SIGWINCH};
    sigemptyset(&sa.sa_mask);
    for (size_t i = 0; i < sizeof(sigs) / sizeof(sigs[0]); i++) {
        sigaddset(&sa.sa_mask, sigs[i]);
    }
    sa.sa_flags = SA_RESTART;
    for (size_t i = 0; i < sizeof(sigs) / sizeof(sigs[0]); i++) {
        (void)sigaction(sigs[i], &sa, NULL);
    }
    if (outer_sup && relay) {
        /* Dedicated parent-death signal (SIGUSR2 via PR_SET_PDEATHSIG) arms a
         * 1 s SIGALRM -> SIGKILL escalation so a dead broker/interface cleans
         * up private HOME/root folders without cutting normal SIGTERM grace. */
        sa.sa_handler = on_parent_death;
        (void)sigaction(SIGUSR2, &sa, NULL);
        sa.sa_handler = on_pdeath_alarm;
        (void)sigaction(SIGALRM, &sa, NULL);
    }
}

static _Noreturn void child_report_and_exit(int keep_fd, int err_no, const char *msg) {
    if (keep_fd >= 0) {
        backmux_write_exec_handshake_msg(keep_fd, err_no ? err_no : EPERM, msg);
    } else if (msg && msg[0]) {
        fprintf(stderr, "backmux: error: %s\n", msg);
    }
    _exit(127);
}

static void detach_stdio(void) {
    int nullfd = open("/dev/null", O_RDWR | O_CLOEXEC);
    if (nullfd >= 0) {
        (void)dup2(nullfd, STDIN_FILENO);
        (void)dup2(nullfd, STDOUT_FILENO);
        (void)dup2(nullfd, STDERR_FILENO);
        if (nullfd > STDERR_FILENO) close(nullfd);
    } else {
        close(STDIN_FILENO);
        close(STDOUT_FILENO);
        close(STDERR_FILENO);
    }
}

int backmux_sandbox_linux_pid_exec(const struct backmux_sandbox_cfg *cfg,
                                   const char *home_dir, const char *root_dir,
                                   int keep_fd, const char *exec_path,
                                   char *const *argv,
                                   char *err, size_t err_cap) {
    /* Two-way sync pipe (a_p/g_p) closes the fork/PDEATHSIG race across PID
     * namespaces (where PID 1's getppid() is always 0). r_p stays open until
     * PID 1 has installed its signal forwarders so early SIGTERM/INT/HUP/QUIT
     * is held by the outer supervisor instead of dropped by the kernel. */
    int a_p[2] = {-1, -1}, g_p[2] = {-1, -1}, r_p[2] = {-1, -1};
    if (pipe2(a_p, O_CLOEXEC) != 0 || pipe2(g_p, O_CLOEXEC) != 0 || pipe2(r_p, O_CLOEXEC) != 0) {
        int saved = errno;
        if (a_p[0] >= 0) close(a_p[0]);
        if (a_p[1] >= 0) close(a_p[1]);
        if (g_p[0] >= 0) close(g_p[0]);
        if (g_p[1] >= 0) close(g_p[1]);
        if (r_p[0] >= 0) close(r_p[0]);
        if (r_p[1] >= 0) close(r_p[1]);
        backmux_sandbox_set_err(err, err_cap, "failed to create sandbox sync pipes: %s", strerror(saved));
        return -1;
    }

    /* Keep SIGUSR2/SIGTERM blocked across handler installation and fork so a
     * parent-death SIGUSR2 or early SIGTERM cannot kill the supervisor before
     * cleanup or be lost while g_fwd_pid == 0. */
    sigset_t guard_set;
    sigemptyset(&guard_set);
    sigaddset(&guard_set, SIGUSR2);
    sigaddset(&guard_set, SIGTERM);
    (void)sigprocmask(SIG_BLOCK, &guard_set, NULL);
    g_init_pid = 0;
    g_parent_died = 0;
    g_pending_mask = 0;
    install_signal_handlers(0, true, cfg->signal_supervisor);
    pid_t init_pid = fork();
    if (init_pid < 0) {
        int saved = errno;
        (void)sigprocmask(SIG_UNBLOCK, &guard_set, NULL);
        close(a_p[0]);
        close(a_p[1]);
        close(g_p[0]);
        close(g_p[1]);
        close(r_p[0]);
        close(r_p[1]);
        backmux_sandbox_set_err(err, err_cap, "failed to fork sandbox PID 1 init: %s", strerror(saved));
        return -1;
    }
    if (init_pid > 0) {
        g_init_pid = (sig_atomic_t)init_pid;
        close(a_p[1]);
        close(g_p[0]);
        close(r_p[1]);
        char sync_b = 0;
        while (read(a_p[0], &sync_b, 1) < 0 && errno == EINTR) continue;
        close(a_p[0]);
        /* Ignore SIGPIPE on the sync ack so early init exit never skips cleanup. */
        void (*old_pipe)(int) = signal(SIGPIPE, SIG_IGN);
        char go = 'g';
        while (write(g_p[1], &go, 1) < 0 && errno == EINTR) continue;
        signal(SIGPIPE, old_pipe);
        close(g_p[1]);
        /* Outer supervisor (host mount ns, outside new PID ns): keep cfg->life_fd
         * and r_p[0] open, close every other fd > 2, and detach stdio so
         * handshake/output EOF follow the workload. Hold forwarded signals until
         * PID 1 reports via r_p[0] that its signal forwarders are installed. */
        backmux_sandbox_close_extra_fds_keep2(cfg->life_fd, r_p[0]);
        detach_stdio();
        (void)sigprocmask(SIG_UNBLOCK, &guard_set, NULL);
        char rdy = 0;
        while (read(r_p[0], &rdy, 1) < 0 && errno == EINTR) continue;
        close(r_p[0]);
        sigset_t fwd_set;
        sigemptyset(&fwd_set);
        sigaddset(&fwd_set, SIGTERM);
        sigaddset(&fwd_set, SIGINT);
        sigaddset(&fwd_set, SIGHUP);
        sigaddset(&fwd_set, SIGQUIT);
        sigaddset(&fwd_set, SIGWINCH);
        (void)sigprocmask(SIG_BLOCK, &fwd_set, NULL);
        g_fwd_pid = (sig_atomic_t)init_pid;
        sig_atomic_t pend = g_pending_mask;
        g_pending_mask = 0;
        (void)sigprocmask(SIG_UNBLOCK, &fwd_set, NULL);
        if (g_parent_died) {
            (void)kill(init_pid, SIGTERM);
            alarm(1);
        }
        static const struct { sig_atomic_t bit; int sig; } pend_map[] = {
            {PEND_WINCH, SIGWINCH},
            {PEND_TERM,  SIGTERM},
            {PEND_INT,   SIGINT},
            {PEND_HUP,   SIGHUP},
            {PEND_QUIT,  SIGQUIT},
        };
        for (size_t i = 0; i < sizeof(pend_map) / sizeof(pend_map[0]); i++) {
            if (pend & pend_map[i].bit) {
                if (g_parent_died && pend_map[i].sig == SIGTERM) continue;
                (void)kill(init_pid, pend_map[i].sig);
            }
        }
        int st = 0;
        while (waitpid(init_pid, &st, 0) < 0) {
            if (errno == EINTR) continue;
            backmux_sandbox_home_cleanup(home_dir, root_dir);
            _exit(127);
        }
        alarm(0);
        backmux_sandbox_home_cleanup(home_dir, root_dir);
        if (WIFEXITED(st)) _exit(WEXITSTATUS(st));
        if (WIFSIGNALED(st)) {
            int sig = WTERMSIG(st);
            signal(sig, SIG_DFL);
            raise(sig);
            _exit(128 + sig);
        }
        _exit(1);
    }

    /* Inside the new PID namespace as PID 1: die with SIGKILL if the outer
     * supervisor ever exits, so the kernel ends every process in this PID ns. */
    close(a_p[0]);
    close(g_p[1]);
    close(r_p[0]);
    alarm(0);
    g_fwd_pid = 0;
    g_init_pid = 0;
    g_parent_died = 0;
    g_pending_mask = 0;
    signal(SIGTERM, SIG_DFL);
    signal(SIGINT, SIG_DFL);
    signal(SIGHUP, SIG_DFL);
    signal(SIGQUIT, SIG_DFL);
    signal(SIGWINCH, SIG_DFL);
    signal(SIGUSR2, SIG_DFL);
    signal(SIGALRM, SIG_DFL);
    (void)prctl(PR_SET_PDEATHSIG, SIGKILL);
    (void)sigprocmask(SIG_UNBLOCK, &guard_set, NULL);
    char armed = 'a';
    while (write(a_p[1], &armed, 1) < 0 && errno == EINTR) continue;
    close(a_p[1]);
    char go = 0;
    ssize_t gn;
    do {
        gn = read(g_p[0], &go, 1);
    } while (gn < 0 && errno == EINTR);
    close(g_p[0]);
    if (gn != 1) _exit(1);

    /* Inside the new PID namespace as PID 1: enter mount (+ optional net) ns,
     * build default-deny pivot_root filesystem with a fresh private /proc. */
    char p_err[512] = {0};
    int ns_flags = CLONE_NEWNS;
    if (strcmp(cfg->network, "host") != 0) ns_flags |= CLONE_NEWNET;
    if (unshare(ns_flags) != 0) {
        snprintf(p_err, sizeof(p_err), "failed to enter sandbox mount/net namespace: %s", strerror(errno));
        child_report_and_exit(keep_fd, errno, p_err);
    }
    if (mount(NULL, "/", NULL, MS_REC | MS_SLAVE, NULL) != 0) {
        snprintf(p_err, sizeof(p_err), "failed to make mounts slave: %s", strerror(errno));
        child_report_and_exit(keep_fd, errno, p_err);
    }
    if (backmux_sandbox_linux_root(cfg, home_dir, root_dir, exec_path, argv, true,
                                   p_err, sizeof(p_err)) != 0) {
        child_report_and_exit(keep_fd, errno ? errno : EPERM, p_err);
    }

    /* Close all inherited fds > 2 (including life_fd) except keep_fd and r_p[1]
     * before setting up the in-sandbox network bridge. */
    backmux_sandbox_close_extra_fds_keep2(keep_fd, r_p[1]);

    struct backmux_sandbox_net_bridge net_bridge;
    char n_err[256] = {0};
    if (backmux_sandbox_net_setup(&net_bridge, cfg, n_err, sizeof(n_err)) != 0) {
        child_report_and_exit(keep_fd, errno ? errno : EIO, n_err);
    }

    pid_t work_pid = fork();
    if (work_pid < 0) {
        snprintf(p_err, sizeof(p_err), "failed to fork sandbox workload: %s", strerror(errno));
        backmux_sandbox_net_close(&net_bridge);
        child_report_and_exit(keep_fd, errno, p_err);
    }

    if (work_pid == 0) {
        /* PID 2: apply Landlock scoping (if --network host), close extra fds,
         * apply strict allow-list env (+ PATH filter + proxy env), seccomp-BPF, exec. */
        char w_err[512] = {0};
        if (strcmp(cfg->network, "host") == 0) {
            if (backmux_sandbox_linux_landlock_scope(w_err, sizeof(w_err)) != 0) {
                child_report_and_exit(keep_fd, errno ? errno : EPERM, w_err);
            }
        }
        backmux_sandbox_close_extra_fds(keep_fd);
        backmux_sandbox_filter_env_cfg(cfg);
        if (net_bridge.active) {
            backmux_sandbox_net_apply_env(net_bridge.proxy_port);
        }
        if (backmux_sandbox_linux_seccomp(w_err, sizeof(w_err)) != 0) {
            child_report_and_exit(keep_fd, errno ? errno : EPERM, w_err);
        }
        /* Probe mode (`exec_path == NULL && argv == NULL`): full sandbox setup
         * succeeded; close handshake fd (EOF = OK) and exit cleanly. */
        if (!exec_path && !argv) {
            if (keep_fd > 2) close(keep_fd);
            _exit(0);
        }
        if (exec_path && *exec_path) {
            execv(exec_path, argv);
        } else {
            execvp(argv[0], argv);
        }
        child_report_and_exit(keep_fd, errno, NULL);
    }

    /* PID 1 init: close keep_fd, detach stdio, reap zombies, forward signals,
     * and run the non-blocking proxy/port bridge loop if active. */
    if (keep_fd > 2) close(keep_fd);
    detach_stdio();
    backmux_sandbox_filter_env_cfg(NULL);
    install_signal_handlers(work_pid, false, cfg->signal_supervisor);
    /* Notify outer supervisor that PID 1 signal forwarders are live. */
    void (*old_pipe)(int) = signal(SIGPIPE, SIG_IGN);
    char rdy = 'r';
    while (write(r_p[1], &rdy, 1) < 0 && errno == EINTR) continue;
    signal(SIGPIPE, old_pipe);
    close(r_p[1]);

    int work_status = 0;
    bool have_work_status = false;
    if (net_bridge.active) {
        backmux_sandbox_net_loop(&net_bridge, work_pid, &work_status, &have_work_status);
    } else {
        for (;;) {
            int st = 0;
            pid_t reaped = waitpid(-1, &st, 0);
            if (reaped < 0) {
                if (errno == EINTR) continue;
                break;
            }
            if (reaped == work_pid) {
                work_status = st;
                have_work_status = true;
                break;
            }
        }
    }
    if (!have_work_status) _exit(127);
    if (WIFEXITED(work_status)) _exit(WEXITSTATUS(work_status));
    if (WIFSIGNALED(work_status)) _exit(128 + WTERMSIG(work_status));
    _exit(1);
}

#else
typedef int backmux_sandbox_linux_pid_unused_t;
#endif /* __linux__ */
