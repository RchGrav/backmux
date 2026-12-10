#include "backmux/config.h"
#include "backmux/core.h"
#include "sandbox_internal.h"

#ifdef __linux__
#include <sched.h>
#include <sys/mount.h>

/* `step` is the refused call: unshare itself, or (Ubuntu's AppArmor restriction,
 * which creates the namespace without capabilities) the ID-map write after it. */
static void set_userns_refused(char *err, size_t err_cap, const char *step) {
    char exe[BACKMUX_PATH_MAX];
    ssize_t n = readlink("/proc/self/exe", exe, sizeof(exe) - 1);
    const char *bin = "backmux";
    if (n > 0 && (size_t)n < sizeof(exe)) {
        exe[n] = '\0';
        bin = exe;
    }
    backmux_sandbox_set_err(err, err_cap,
                            "sandbox requires user namespaces (%s: Permission denied). "
                            "With kernel.apparmor_restrict_unprivileged_userns=1, install backmux "
                            "in a folder only root can write (remove any ~/.local/bin/backmux copy) "
                            "and run 'sudo %s sandbox setup'",
                            step, bin);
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
    pid_t pid = fork();
    if (pid < 0) return 0;
    if (pid == 0) {
        uid_t orig_uid = geteuid();
        gid_t orig_gid = getegid();
        if (unshare(CLONE_NEWUSER) != 0) {
            _exit((errno == EPERM || errno == EACCES) ? 2 : 3);
        }
        char map_buf[64];
        if (write_proc_file("/proc/self/setgroups", "deny", true) != 0) {
            _exit((errno == EPERM || errno == EACCES) ? 4 : 3);
        }
        snprintf(map_buf, sizeof(map_buf), "%u %u 1\n", (unsigned)orig_uid, (unsigned)orig_uid);
        if (write_proc_file("/proc/self/uid_map", map_buf, false) != 0) {
            _exit((errno == EPERM || errno == EACCES) ? 5 : 3);
        }
        snprintf(map_buf, sizeof(map_buf), "%u %u 1\n", (unsigned)orig_gid, (unsigned)orig_gid);
        if (write_proc_file("/proc/self/gid_map", map_buf, false) != 0) {
            _exit((errno == EPERM || errno == EACCES) ? 6 : 3);
        }
        _exit(0);
    }
    int st = 0;
    while (waitpid(pid, &st, 0) < 0 && errno == EINTR) continue;
    if (WIFEXITED(st) && WEXITSTATUS(st) == 0) return 0;
    int code = WIFEXITED(st) ? WEXITSTATUS(st) : 3;
    errno = EPERM;
    if (code == 2) set_userns_refused(err, err_cap, "unshare failed");
    else if (code == 4) set_userns_refused(err, err_cap, "writing /proc/self/setgroups failed");
    else if (code == 5) set_userns_refused(err, err_cap, "writing /proc/self/uid_map failed");
    else if (code == 6) set_userns_refused(err, err_cap, "writing /proc/self/gid_map failed");
    else backmux_sandbox_set_err(err, err_cap, "sandbox requires user, mount, and PID namespaces");
    return -1;
}

#else
int backmux_sandbox_probe_userns(char *err, size_t err_cap) {
    (void)err;
    (void)err_cap;
    return 0;
}
#endif /* __linux__ */
