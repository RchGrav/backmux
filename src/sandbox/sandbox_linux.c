#include "backmux/config.h"
#include "backmux/core.h"
#include "sandbox_internal.h"

#ifdef __linux__
#include <sched.h>
#include <sys/mount.h>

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

static int map_user(int extra_flags, char *err, size_t err_cap);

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

    return map_user(extra_flags, err, err_cap);
}

/* Only the dedicated review command enters this namespace. */
int backmux_stage_namespace(char *err, size_t cap) {
    if (backmux_sandbox_is_root()) {
        backmux_sandbox_set_err(err, cap, "Review the stage as its owner.");
        return -1;
    }
    if (map_user(CLONE_NEWNS, err, cap) != 0) return -1;
    if (mount(NULL, "/", NULL, MS_REC | MS_PRIVATE, NULL) == 0) return 0;
    backmux_sandbox_set_err(err, cap, "Cannot make mounts private: %s", strerror(errno));
    return -1;
}

static int map_user(int extra_flags, char *err, size_t err_cap) {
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

int backmux_sandbox_probe_userns(const struct backmux_sandbox_cfg *cfg,
                                 char *err, size_t err_cap) {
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
    if (!cfg) return 0;

    /* Run the EXACT real sandbox start path (up to right before execve) in a
     * child with a handshake pipe so the probe and real start can never drift.
     * Intentionally skips: agent binary exposure (no program is exec'd),
     * Landlock (network is forced to "none"), and the host proxy bridge. */
    struct backmux_sandbox_cfg probe = *cfg;
    probe.enabled = true;
    snprintf(probe.network, sizeof(probe.network), "none");
    probe.proxy_bridge_dir[0] = '\0';
    probe.life_fd = -1;
    probe.port_count = 0;
    probe.proxy_port = 0;

    int hs_p[2];
    if (pipe2(hs_p, O_CLOEXEC) != 0) {
        backmux_sandbox_set_err(err, err_cap, "sandbox probe pipe failed: %s", strerror(errno));
        return -1;
    }
    pid_t pid = fork();
    if (pid < 0) {
        int saved = errno;
        close(hs_p[0]);
        close(hs_p[1]);
        errno = saved;
        backmux_sandbox_set_err(err, err_cap, "sandbox probe fork failed: %s", strerror(saved));
        return -1;
    }
    if (pid == 0) {
        close(hs_p[0]);
        char sb_err[512] = {0};
        (void)backmux_sandbox_exec(&probe, hs_p[1], NULL, NULL, sb_err, sizeof(sb_err));
        backmux_write_exec_handshake_msg(hs_p[1], errno ? errno : EPERM, sb_err);
        _exit(127);
    }
    close(hs_p[1]);
    int child_errno = 0;
    char child_msg[512] = {0};
    int hs_rc = backmux_read_exec_handshake_msg(hs_p[0], &child_errno, child_msg, sizeof(child_msg));
    close(hs_p[0]);
    int st = 0;
    while (waitpid(pid, &st, 0) < 0 && errno == EINTR) continue;
    if (hs_rc == 0 && WIFEXITED(st) && WEXITSTATUS(st) == 0) {
        return 0;
    }
    errno = child_errno ? child_errno : EPERM;
    if (child_msg[0]) {
        backmux_sandbox_set_err(err, err_cap, "%s", child_msg);
    } else {
        backmux_sandbox_set_err(err, err_cap, "sandbox setup probe failed: %s", strerror(errno));
    }
    return -1;
}

#else
int backmux_sandbox_probe_userns(const struct backmux_sandbox_cfg *cfg,
                                 char *err, size_t err_cap) {
    (void)cfg;
    (void)err;
    (void)err_cap;
    return 0;
}
#endif /* __linux__ */
