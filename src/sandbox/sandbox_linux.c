#include "backmux/config.h"
#include "backmux/core.h"
#include "sandbox_internal.h"

#ifdef __linux__
#include <sched.h>
#include <sys/mount.h>
#include <sys/syscall.h>

static bool path_is_root_owned_only(const char *path) {
    struct stat st;
    if (lstat(path, &st) != 0 || !S_ISREG(st.st_mode) ||
        st.st_uid != 0 || (st.st_mode & 0022) != 0) {
        return false;
    }
    char cur[BACKMUX_PATH_MAX];
    if (backmux_checked_snprintf(cur, sizeof(cur), "%s", path) != 0) return false;
    for (;;) {
        char *sl = strrchr(cur, '/');
        if (!sl) break;
        if (sl == cur) cur[1] = '\0';
        else *sl = '\0';
        if (lstat(cur, &st) != 0 || !S_ISDIR(st.st_mode) ||
            st.st_uid != 0 || (st.st_mode & 0022) != 0) {
            return false;
        }
        if (strcmp(cur, "/") == 0) break;
    }
    return true;
}

static bool find_root_owned_backmux(char *out, size_t cap) {
    const char *path_env = getenv("PATH");
    if (path_env && path_env[0]) {
        const char *p = path_env;
        while (*p) {
            const char *colon = strchr(p, ':');
            size_t len = colon ? (size_t)(colon - p) : strlen(p);
            if (len > 0 && len < BACKMUX_PATH_MAX - 16) {
                char cand[BACKMUX_PATH_MAX];
                if (backmux_checked_snprintf(cand, sizeof(cand), "%.*s/backmux", (int)len, p) == 0 &&
                    path_is_root_owned_only(cand)) {
                    return backmux_checked_snprintf(out, cap, "%s", cand) == 0;
                }
            }
            if (!colon) break;
            p = colon + 1;
        }
    }
    static const char *const defaults[] = {"/usr/local/bin/backmux", "/usr/bin/backmux"};
    for (size_t i = 0; i < sizeof(defaults) / sizeof(defaults[0]); i++) {
        if (path_is_root_owned_only(defaults[i])) {
            return backmux_checked_snprintf(out, cap, "%s", defaults[i]) == 0;
        }
    }
    return false;
}

/* `step` is the refused call: unshare itself, or (Ubuntu's AppArmor restriction,
 * which creates the namespace without capabilities) the ID-map write after it. */
static void set_userns_refused(char *err, size_t err_cap, const char *step) {
    char root_bin[BACKMUX_PATH_MAX] = "";
    if (find_root_owned_backmux(root_bin, sizeof(root_bin))) {
        backmux_sandbox_set_err(err, err_cap,
                                "sandbox requires user namespaces (%s: Permission denied). "
                                "With kernel.apparmor_restrict_unprivileged_userns=1, remove any "
                                "~/.local/bin/backmux copy and run 'sudo %s sandbox setup'",
                                step, root_bin);
    } else {
        backmux_sandbox_set_err(err, err_cap,
                                "sandbox requires user namespaces (%s: Permission denied). "
                                "With kernel.apparmor_restrict_unprivileged_userns=1, install backmux "
                                "to a root-owned folder (for example 'sudo make install PREFIX=/usr/local'), "
                                "remove any ~/.local/bin/backmux copy, and run "
                                "'sudo /usr/local/bin/backmux sandbox setup'",
                                step);
    }
}

static int set_map_err(char *err, size_t err_cap, const char *path) {
    if (errno == EPERM || errno == EACCES) {
        char step[64];
        snprintf(step, sizeof(step), "writing %s failed", path);
        set_userns_refused(err, err_cap, step);
    } else {
        backmux_sandbox_set_err(err, err_cap, "failed to write %s: %s", path, strerror(errno));
    }
    return -1;
}

static int write_proc_file(const char *path, const char *data, bool ignore_enoent) {
    int fd = open(path, O_WRONLY | O_CLOEXEC);
    if (fd < 0) {
        if (ignore_enoent && errno == ENOENT) return 0;
        return -1;
    }
    size_t len = strlen(data);
    ssize_t n = write(fd, data, len);
    int saved = errno;
    close(fd);
    if (n != (ssize_t)len) {
        errno = (n < 0) ? saved : EIO;
        return -1;
    }
    return 0;
}

static int enter_user_ns(const struct backmux_sandbox_cfg *cfg, int extra_flags,
                         char *err, size_t err_cap) {
    if (!cfg || !cfg->enabled) return 0;
    if (backmux_sandbox_validate_cfg(cfg, err, err_cap) != 0) {
        errno = EINVAL;
        return -1;
    }
    if (backmux_sandbox_is_root()) {
        errno = EPERM;
        backmux_sandbox_set_err(err, err_cap, "--sandbox cannot be used as root");
        return -1;
    }

#ifdef BACKMUX_TESTING
    const char *no_userns = getenv("BACKMUX_TEST_NO_USERNS");
    if (no_userns && no_userns[0]) {
        errno = EPERM;
        set_userns_refused(err, err_cap, "unshare failed");
        return -1;
    }
#endif

    uid_t orig_uid = geteuid();
    gid_t orig_gid = getegid();

    if (unshare(CLONE_NEWUSER | extra_flags) != 0) {
        int saved = errno;
        if (saved == EPERM || saved == EACCES) {
            set_userns_refused(err, err_cap, "unshare failed");
        } else {
            backmux_sandbox_set_err(err, err_cap,
                                    "sandbox requires user, mount, and PID namespaces (unshare failed: %s)",
                                    strerror(saved));
        }
        errno = saved;
        return -1;
    }

    char map_buf[64];
    if (write_proc_file("/proc/self/setgroups", "deny", true) != 0) return set_map_err(err, err_cap, "/proc/self/setgroups");
    snprintf(map_buf, sizeof(map_buf), "%u %u 1\n", (unsigned)orig_uid, (unsigned)orig_uid);
    if (write_proc_file("/proc/self/uid_map", map_buf, false) != 0) return set_map_err(err, err_cap, "/proc/self/uid_map");
    snprintf(map_buf, sizeof(map_buf), "%u %u 1\n", (unsigned)orig_gid, (unsigned)orig_gid);
    if (write_proc_file("/proc/self/gid_map", map_buf, false) != 0) return set_map_err(err, err_cap, "/proc/self/gid_map");
    return 0;
}

int backmux_sandbox_apply(const struct backmux_sandbox_cfg *cfg,
                          char *err, size_t err_cap) {
    if (!cfg || !cfg->enabled) return 0;
    char home_dir[BACKMUX_PATH_MAX] = "", root_dir[BACKMUX_PATH_MAX] = "";
    if (backmux_sandbox_home_create(cfg, home_dir, sizeof(home_dir),
                                    root_dir, sizeof(root_dir), err, err_cap) != 0) {
        return -1;
    }
    int flags = CLONE_NEWNS;
    if (strcmp(cfg->network, "host") != 0) flags |= CLONE_NEWNET;
    if (enter_user_ns(cfg, flags, err, err_cap) != 0) {
        backmux_sandbox_home_cleanup(home_dir, root_dir);
        return -1;
    }
    if (mount(NULL, "/", NULL, MS_REC | MS_SLAVE, NULL) != 0) {
        backmux_sandbox_set_err(err, err_cap, "failed to make mounts slave: %s", strerror(errno));
        backmux_sandbox_home_cleanup(home_dir, root_dir);
        return -1;
    }
    if (backmux_sandbox_linux_root(cfg, home_dir, root_dir, NULL, NULL, false, err, err_cap) != 0) {
        return -1;
    }
    if (strcmp(cfg->network, "host") == 0) {
        if (backmux_sandbox_linux_landlock_scope(err, err_cap) != 0) return -1;
    }
    backmux_sandbox_close_extra_fds(cfg->keep_fd);
    backmux_sandbox_filter_env_cfg(cfg);
    return backmux_sandbox_linux_seccomp(err, err_cap);
}

int backmux_sandbox_exec(const struct backmux_sandbox_cfg *cfg, int keep_fd,
                         const char *exec_path, char *const *argv,
                         char *err, size_t err_cap) {
    if (!cfg || !cfg->enabled) {
        if (exec_path && *exec_path) execv(exec_path, argv);
        else execvp(argv[0], argv);
        return -1;
    }
    char home_dir[BACKMUX_PATH_MAX] = "", root_dir[BACKMUX_PATH_MAX] = "";
    if (backmux_sandbox_home_create(cfg, home_dir, sizeof(home_dir),
                                    root_dir, sizeof(root_dir), err, err_cap) != 0) {
        return -1;
    }
    /* Enter user + PID namespaces while keeping the outer supervisor in the host
     * mount namespace so it can clean up home_dir and root_dir after exit. */
    if (enter_user_ns(cfg, CLONE_NEWPID, err, err_cap) != 0) {
        backmux_sandbox_home_cleanup(home_dir, root_dir);
        return -1;
    }
    int rc = backmux_sandbox_linux_pid_exec(cfg, home_dir, root_dir, keep_fd,
                                            exec_path, argv, err, err_cap);
    backmux_sandbox_home_cleanup(home_dir, root_dir);
    return rc;
}

struct probe_result {
    int step;
    int errnum;
};

static int run_probe_pid1_steps(int *errnum_out) {
    if (mount("tmpfs", "/tmp", "tmpfs", MS_NOSUID | MS_NODEV, "mode=0700,size=1m") != 0) {
        *errnum_out = errno;
        return 6;
    }
    if (chdir("/tmp") != 0 || mkdir("old", 0700) != 0 ||
        syscall(SYS_pivot_root, ".", "old") != 0) {
        *errnum_out = errno;
        return 7;
    }
    (void)umount2("old", MNT_DETACH);
    (void)rmdir("old");
    if (mkdir("proc", 0555) != 0 ||
        mount("proc", "proc", "proc", MS_NOSUID | MS_NOEXEC | MS_NODEV, NULL) != 0) {
        *errnum_out = errno;
        return 8;
    }
    char sec_err[128] = "";
    if (backmux_sandbox_linux_seccomp(sec_err, sizeof(sec_err)) != 0) {
        *errnum_out = errno ? errno : EPERM;
        return 9;
    }
    return 0;
}

int backmux_sandbox_probe_userns(char *err, size_t err_cap) {
    if (backmux_sandbox_is_root()) {
        errno = EPERM;
        backmux_sandbox_set_err(err, err_cap, "running as root; sandboxing refuses root");
        return -1;
    }
#ifdef BACKMUX_TESTING
    const char *no_userns = getenv("BACKMUX_TEST_NO_USERNS");
    if (no_userns && no_userns[0]) {
        errno = EPERM;
        set_userns_refused(err, err_cap, "unshare failed");
        return -1;
    }
#endif
    int pfd[2];
    if (pipe2(pfd, O_CLOEXEC) != 0) return 0;
    pid_t pid = fork();
    if (pid < 0) {
        close(pfd[0]);
        close(pfd[1]);
        return 0;
    }
    if (pid == 0) {
        close(pfd[0]);
        struct probe_result res = {0, 0};
        uid_t orig_uid = geteuid();
        gid_t orig_gid = getegid();
        if (unshare(CLONE_NEWUSER | CLONE_NEWPID | CLONE_NEWNS | CLONE_NEWNET) != 0) {
            res.step = 1;
            res.errnum = errno;
        } else {
            char map_buf[64];
            if (write_proc_file("/proc/self/setgroups", "deny", true) != 0) {
                res.step = 2;
                res.errnum = errno;
            } else {
                snprintf(map_buf, sizeof(map_buf), "%u %u 1\n", (unsigned)orig_uid, (unsigned)orig_uid);
                if (write_proc_file("/proc/self/uid_map", map_buf, false) != 0) {
                    res.step = 3;
                    res.errnum = errno;
                } else {
                    snprintf(map_buf, sizeof(map_buf), "%u %u 1\n", (unsigned)orig_gid, (unsigned)orig_gid);
                    if (write_proc_file("/proc/self/gid_map", map_buf, false) != 0) {
                        res.step = 4;
                        res.errnum = errno;
                    } else if (mount(NULL, "/", NULL, MS_REC | MS_PRIVATE, NULL) != 0) {
                        res.step = 5;
                        res.errnum = errno;
                    } else {
                        int cp[2];
                        if (pipe2(cp, O_CLOEXEC) != 0) {
                            res.step = 10;
                            res.errnum = errno;
                        } else {
                            pid_t init_pid = fork();
                            if (init_pid < 0) {
                                res.step = 10;
                                res.errnum = errno;
                                close(cp[0]);
                                close(cp[1]);
                            } else if (init_pid == 0) {
                                close(cp[0]);
                                struct probe_result cres = {0, 0};
                                cres.step = run_probe_pid1_steps(&cres.errnum);
                                ssize_t cw = write(cp[1], &cres, sizeof(cres));
                                (void)cw;
                                close(cp[1]);
                                _exit(cres.step == 0 ? 0 : 1);
                            } else {
                                close(cp[1]);
                                ssize_t cn = read(cp[0], &res, sizeof(res));
                                close(cp[0]);
                                int cst = 0;
                                while (waitpid(init_pid, &cst, 0) < 0 && errno == EINTR) continue;
                                if (cn != (ssize_t)sizeof(res)) {
                                    res.step = 10;
                                    res.errnum = EIO;
                                }
                            }
                        }
                    }
                }
            }
        }
        ssize_t w = write(pfd[1], &res, sizeof(res));
        (void)w;
        close(pfd[1]);
        _exit(res.step == 0 ? 0 : 1);
    }
    close(pfd[1]);
    struct probe_result res = {0, 0};
    ssize_t n = read(pfd[0], &res, sizeof(res));
    close(pfd[0]);
    int st = 0;
    while (waitpid(pid, &st, 0) < 0 && errno == EINTR) continue;
    if (WIFEXITED(st) && WEXITSTATUS(st) == 0 && n == (ssize_t)sizeof(res) && res.step == 0) {
        return 0;
    }
    int e = (n == (ssize_t)sizeof(res) && res.errnum > 0) ? res.errnum : EPERM;
    errno = e;
    static const char *const step_names[] = {
        "", "unshare failed", "writing /proc/self/setgroups failed",
        "writing /proc/self/uid_map failed", "writing /proc/self/gid_map failed",
        "private mount failed", "tmpfs mount failed", "pivot_root failed",
        "/proc mount failed", "seccomp filter failed", "PID namespace fork failed"
    };
    const char *label = (res.step >= 1 && res.step <= 10) ? step_names[res.step] : "sandbox probe failed";
    if ((e == EPERM || e == EACCES) && res.step >= 1 && res.step <= 4) {
        set_userns_refused(err, err_cap, label);
    } else {
        backmux_sandbox_set_err(err, err_cap, "sandbox setup probe (%s): %s", label, strerror(e));
    }
    return -1;
}

#else
int backmux_sandbox_probe_userns(char *err, size_t err_cap) {
    (void)err;
    (void)err_cap;
    return 0;
}
#endif /* __linux__ */
