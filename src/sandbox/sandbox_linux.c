#include "backmux/config.h"
#include "backmux/core.h"
#include "sandbox_internal.h"

#ifdef __linux__
#include <sched.h>
#include <sys/mount.h>

static const char *userns_apparmor_msg(void) {
    return "sandbox requires unprivileged user namespaces (unshare failed: Permission denied). "
           "On Ubuntu 24.04+, kernel.apparmor_restrict_unprivileged_userns=1 blocks unprivileged "
           "user namespaces; install the Backmux AppArmor profile to allow userns for backmux";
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
        backmux_sandbox_set_err(err, err_cap, "%s", userns_apparmor_msg());
        return -1;
    }
#endif

    uid_t orig_uid = geteuid();
    gid_t orig_gid = getegid();

    if (unshare(CLONE_NEWUSER | extra_flags) != 0) {
        int saved = errno;
        if (saved == EPERM || saved == EACCES) {
            backmux_sandbox_set_err(err, err_cap, "%s", userns_apparmor_msg());
        } else {
            backmux_sandbox_set_err(err, err_cap,
                                    "sandbox requires user, mount, and PID namespaces (unshare failed: %s)",
                                    strerror(saved));
        }
        errno = saved;
        return -1;
    }

    char map_buf[64];
    if (write_proc_file("/proc/self/setgroups", "deny", true) != 0) {
        backmux_sandbox_set_err(err, err_cap, "failed to write /proc/self/setgroups: %s", strerror(errno));
        return -1;
    }
    snprintf(map_buf, sizeof(map_buf), "%u %u 1\n", (unsigned)orig_uid, (unsigned)orig_uid);
    if (write_proc_file("/proc/self/uid_map", map_buf, false) != 0) {
        backmux_sandbox_set_err(err, err_cap, "failed to write /proc/self/uid_map: %s", strerror(errno));
        return -1;
    }
    snprintf(map_buf, sizeof(map_buf), "%u %u 1\n", (unsigned)orig_gid, (unsigned)orig_gid);
    if (write_proc_file("/proc/self/gid_map", map_buf, false) != 0) {
        backmux_sandbox_set_err(err, err_cap, "failed to write /proc/self/gid_map: %s", strerror(errno));
        return -1;
    }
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

#else
typedef int backmux_sandbox_linux_unused_t;
#endif /* __linux__ */
