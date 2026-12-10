#include "backmux/config.h"
#include "backmux/core.h"
#include "sandbox_internal.h"

#ifdef __linux__
#include <sched.h>
#include <sys/mount.h>

static volatile sig_atomic_t g_fwd_pid = 0;

static void forward_signal(int sig) {
    pid_t p = (pid_t)g_fwd_pid;
    if (p > 0) (void)kill(p, sig);
}

static void install_signal_forwarders(pid_t child) {
    g_fwd_pid = (sig_atomic_t)child;
    struct sigaction sa;
    memset(&sa, 0, sizeof(sa));
    sa.sa_handler = forward_signal;
    sigemptyset(&sa.sa_mask);
    sa.sa_flags = SA_RESTART;
    static const int sigs[] = {SIGTERM, SIGINT, SIGHUP, SIGQUIT, SIGWINCH};
    for (size_t i = 0; i < sizeof(sigs) / sizeof(sigs[0]); i++) {
        (void)sigaction(sigs[i], &sa, NULL);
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
    pid_t init_pid = fork();
    if (init_pid < 0) {
        backmux_sandbox_set_err(err, err_cap, "failed to fork sandbox PID 1 init: %s", strerror(errno));
        return -1;
    }
    if (init_pid > 0) {
        /* Outer supervisor (host mount ns, outside new PID ns): keep cfg->life_fd
         * open so the host proxy stays alive for the sandbox's lifetime; close every
         * other inherited fd > 2 and detach stdio so handshake/output EOF follow the
         * workload, wait for init_pid, and clean up private HOME + root dirs on exit. */
        backmux_sandbox_close_extra_fds(cfg->life_fd);
        detach_stdio();
        install_signal_forwarders(init_pid);
        int st = 0;
        while (waitpid(init_pid, &st, 0) < 0) {
            if (errno == EINTR) continue;
            backmux_sandbox_home_cleanup(home_dir, root_dir);
            _exit(127);
        }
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

    /* Close all inherited fds > 2 (including life_fd) except keep_fd before
     * setting up the in-sandbox network bridge so only bridge fds remain open. */
    backmux_sandbox_close_extra_fds(keep_fd);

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
    install_signal_forwarders(work_pid);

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
