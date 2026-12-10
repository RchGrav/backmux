/* runtime/sandbox_proxy.c - host-side sandbox proxy lifecycle and live
 * `backmux network connect|disconnect` control. */
#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/core.h"
#include "backmux/platform.h"
#include "backmux/store.h"
#include "backmux/term.h"
#include "backmux/network.h"
#include "backmux/sandbox.h"
#include "backmux/runtime.h"
#include "backmux/runtime_internal.h"
#include "backmux_core.h"

#include <dirent.h>
#include <errno.h>
#include <fcntl.h>
#include <spawn.h>
#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/file.h>
#include <sys/stat.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

extern char **environ;

static void proxy_err(char *err_out, size_t err_cap, const char *fmt, ...) {
    va_list ap;
    va_start(ap, fmt);
    if (err_out && err_cap > 0) {
        (void)vsnprintf(err_out, err_cap, fmt, ap);
    } else {
        fputs("backmux: error: ", stderr);
        (void)vfprintf(stderr, fmt, ap);
        fputc('\n', stderr);
    }
    va_end(ap);
}

#if defined(__linux__) || defined(__APPLE__)

static int move_fd_ge5(int *fd) {
    if (*fd >= 5) return 0;
    int nfd = fcntl(*fd, F_DUPFD_CLOEXEC, 5);
    if (nfd < 0) return -1;
    close(*fd);
    *fd = nfd;
    return 0;
}

static int write_all_fd(int fd, const char *buf, size_t len) {
    size_t off = 0;
    while (off < len) {
        ssize_t n = write(fd, buf + off, len - off);
        if (n < 0) {
            if (errno == EINTR) continue;
            return -1;
        }
        off += (size_t)n;
    }
    return 0;
}

static void write_proxy_config(int fd, const char *sandbox_dir, const struct backmux_sandbox_cfg *cfg,
                               const struct backmux_net_list *list, int allow_loopback, int bind_tcp_proxy) {
    char line[BACKMUX_PATH_MAX + 64];
    int n = snprintf(line, sizeof(line),
                     "sandbox_dir=%s\nnetwork=%s\nallow_loopback=%d\nbind_tcp_proxy=%d\n",
                     sandbox_dir, cfg->network, allow_loopback, bind_tcp_proxy);
    if (n > 0 && (size_t)n < sizeof(line)) (void)write_all_fd(fd, line, (size_t)n);
    for (size_t i = 0; i < list->count; i++) {
        n = snprintf(line, sizeof(line), "host=%s\n", list->rules[i].host);
        if (n > 0 && (size_t)n < sizeof(line)) (void)write_all_fd(fd, line, (size_t)n);
    }
    for (int i = 0; i < cfg->port_count && i < BACKMUX_SANDBOX_MAX_PORTS; i++) {
        n = snprintf(line, sizeof(line), "port=%s,%u,%u\n",
                     cfg->ports[i].host_ip, (unsigned)cfg->ports[i].host_port,
                     (unsigned)cfg->ports[i].sandbox_port);
        if (n > 0 && (size_t)n < sizeof(line)) (void)write_all_fd(fd, line, (size_t)n);
    }
    (void)write_all_fd(fd, "END\n", 4);
}
#endif

#ifdef __APPLE__
static char g_proc_proxy_dir[BACKMUX_PATH_MAX];
static char g_proc_proxy_lock[BACKMUX_PATH_MAX];
static char g_proc_proxy_bin[BACKMUX_PATH_MAX];
static int g_proc_proxy_lock_fd = -1;

static void cleanup_macos_proxy_bin(void) {
    if (g_proc_proxy_dir[0]) {
        backmux_sandbox_remove_dir_tree(g_proc_proxy_dir);
        g_proc_proxy_dir[0] = '\0';
        g_proc_proxy_bin[0] = '\0';
    }
    if (g_proc_proxy_lock[0]) {
        (void)unlink(g_proc_proxy_lock);
        g_proc_proxy_lock[0] = '\0';
    }
    if (g_proc_proxy_lock_fd >= 0) {
        close(g_proc_proxy_lock_fd);
        g_proc_proxy_lock_fd = -1;
    }
}

static bool ends_with_lock(const char *name) {
    size_t len = strlen(name);
    return len > 5 && strcmp(name + len - 5, ".lock") == 0;
}

static void gc_stale_macos_proxy_bins(const char *bin_dir) {
    DIR *d = opendir(bin_dir);
    if (!d) return;
    struct dirent *ent;
    while ((ent = readdir(d)) != NULL) {
        if (strncmp(ent->d_name, "p.", 2) != 0 || ends_with_lock(ent->d_name)) continue;
        char dir_p[BACKMUX_PATH_MAX], lock_p[BACKMUX_PATH_MAX];
        if (backmux_checked_snprintf(dir_p, sizeof(dir_p), "%s/%s", bin_dir, ent->d_name) != 0 ||
            backmux_checked_snprintf(lock_p, sizeof(lock_p), "%s.lock", dir_p) != 0) {
            continue;
        }
        if (g_proc_proxy_dir[0] && strcmp(dir_p, g_proc_proxy_dir) == 0) continue;
        /* Only reap a folder whose sibling lock file already exists and can be
         * exclusively locked (never racing a concurrent process's startup). */
        int lfd = open(lock_p, O_RDWR | O_NOFOLLOW | O_CLOEXEC);
        if (lfd < 0) continue;
        if (flock(lfd, LOCK_EX | LOCK_NB) == 0) {
            backmux_sandbox_remove_dir_tree(dir_p);
            (void)unlink(lock_p);
        }
        close(lfd);
    }
    closedir(d);
}

static bool self_stat_unchanged(int sfd, const struct stat *orig) {
    struct stat cur;
    return fstat(sfd, &cur) == 0 && S_ISREG(cur.st_mode) &&
           cur.st_dev == orig->st_dev && cur.st_ino == orig->st_ino &&
           cur.st_size == orig->st_size &&
           cur.st_ctimespec.tv_sec == orig->st_ctimespec.tv_sec &&
           cur.st_ctimespec.tv_nsec == orig->st_ctimespec.tv_nsec;
}

static int copy_self_fd_to_private_bin(int sfd, const struct stat *orig,
                                       const char *store_base,
                                       char *out_path, size_t out_cap,
                                       char *err_out, size_t err_cap) {
    if (!self_stat_unchanged(sfd, orig)) {
        proxy_err(err_out, err_cap,
                  "the backmux binary changed since this process started; "
                  "restart it to launch sandboxed agents");
        return -1;
    }
    if (g_proc_proxy_bin[0] && g_proc_proxy_lock_fd >= 0 && access(g_proc_proxy_bin, X_OK) == 0) {
        return backmux_checked_snprintf(out_path, out_cap, "%s", g_proc_proxy_bin) == 0 ? 0 : -1;
    }

    char sb_root[BACKMUX_PATH_MAX], bin_dir[BACKMUX_PATH_MAX];
    if (backmux_checked_snprintf(sb_root, sizeof(sb_root), "%s/sandbox", store_base) != 0 ||
        backmux_checked_snprintf(bin_dir, sizeof(bin_dir), "%s/sandbox/proxy-bin", store_base) != 0) {
        proxy_err(err_out, err_cap, "sandbox proxy binary path too long");
        return -1;
    }
    if ((mkdir(sb_root, 0700) != 0 && errno != EEXIST) ||
        (mkdir(bin_dir, 0700) != 0 && errno != EEXIST)) {
        proxy_err(err_out, err_cap, "cannot create sandbox proxy binary dir '%s': %s",
                  bin_dir, strerror(errno));
        return -1;
    }
    struct stat dst_st;
    if (lstat(bin_dir, &dst_st) != 0 || !S_ISDIR(dst_st.st_mode) || dst_st.st_uid != geteuid()) {
        proxy_err(err_out, err_cap, "sandbox proxy binary dir '%s' is not an owned directory", bin_dir);
        return -1;
    }
    (void)chmod(bin_dir, 0700);
    gc_stale_macos_proxy_bins(bin_dir);

    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    char pdir[BACKMUX_PATH_MAX], lock_p[BACKMUX_PATH_MAX], bin_p[BACKMUX_PATH_MAX];
    if (backmux_checked_snprintf(pdir, sizeof(pdir), "%s/p.%ld.%016llx",
                                 bin_dir, (long)getpid(),
                                 (unsigned long long)ts.tv_sec * 1000000000ULL + (unsigned long long)ts.tv_nsec) != 0 ||
        backmux_checked_snprintf(lock_p, sizeof(lock_p), "%s.lock", pdir) != 0 ||
        backmux_checked_snprintf(bin_p, sizeof(bin_p), "%s/backmux", pdir) != 0) {
        proxy_err(err_out, err_cap, "sandbox proxy binary path too long");
        return -1;
    }
    /* Create and lock the sibling lock file BEFORE creating pdir so stale GC
     * can never race between directory creation and lock acquisition. */
    int lfd = open(lock_p, O_RDWR | O_CREAT | O_EXCL | O_NOFOLLOW | O_CLOEXEC, 0600);
    if (lfd < 0 || flock(lfd, LOCK_EX | LOCK_NB) != 0) {
        if (lfd >= 0) { close(lfd); (void)unlink(lock_p); }
        proxy_err(err_out, err_cap, "cannot lock private proxy dir '%s': %s", pdir, strerror(errno));
        return -1;
    }
    if (mkdir(pdir, 0700) != 0) {
        close(lfd);
        (void)unlink(lock_p);
        proxy_err(err_out, err_cap, "cannot create private proxy dir '%s': %s", pdir, strerror(errno));
        return -1;
    }
    int dfd = open(bin_p, O_WRONLY | O_CREAT | O_EXCL | O_NOFOLLOW | O_CLOEXEC, 0700);
    if (dfd < 0) {
        close(lfd);
        backmux_sandbox_remove_dir_tree(pdir);
        (void)unlink(lock_p);
        proxy_err(err_out, err_cap, "failed to stage sandbox proxy binary: %s", strerror(errno));
        return -1;
    }
    char buf[32768];
    off_t off = 0;
    while (off < orig->st_size) {
        ssize_t n = pread(sfd, buf, sizeof(buf), off);
        if (n < 0) {
            if (errno == EINTR) continue;
            close(dfd); close(lfd); backmux_sandbox_remove_dir_tree(pdir); (void)unlink(lock_p);
            proxy_err(err_out, err_cap, "failed reading backmux binary: %s", strerror(errno));
            return -1;
        }
        if (n == 0) break;
        if (write_all_fd(dfd, buf, (size_t)n) != 0) {
            close(dfd); close(lfd); backmux_sandbox_remove_dir_tree(pdir); (void)unlink(lock_p);
            proxy_err(err_out, err_cap, "failed writing staged proxy binary: %s", strerror(errno));
            return -1;
        }
        off += n;
    }
    if (off != orig->st_size || fchmod(dfd, 0700) != 0 || close(dfd) != 0 ||
        !self_stat_unchanged(sfd, orig)) {
        close(lfd);
        backmux_sandbox_remove_dir_tree(pdir);
        (void)unlink(lock_p);
        proxy_err(err_out, err_cap,
                  "the backmux binary changed since this process started; "
                  "restart it to launch sandboxed agents");
        return -1;
    }
    snprintf(g_proc_proxy_dir, sizeof(g_proc_proxy_dir), "%s", pdir);
    snprintf(g_proc_proxy_lock, sizeof(g_proc_proxy_lock), "%s", lock_p);
    snprintf(g_proc_proxy_bin, sizeof(g_proc_proxy_bin), "%s", bin_p);
    g_proc_proxy_lock_fd = lfd;
    atexit(cleanup_macos_proxy_bin);
    return backmux_checked_snprintf(out_path, out_cap, "%s", g_proc_proxy_bin) == 0 ? 0 : -1;
}
#endif

int backmux_sandbox_get_private_self_bin(const char *store_base, char *out_path, size_t out_cap,
                                         char *err_out, size_t err_cap) {
#ifdef __linux__
    (void)store_base; (void)err_out; (void)err_cap;
    return backmux_checked_snprintf(out_path, out_cap, "/proc/self/exe") == 0 ? 0 : -1;
#elif defined(__APPLE__)
    struct stat self_orig;
    int self_fd = backmux_get_self_exe_fd(&self_orig);
    if (self_fd < 0) {
        proxy_err(err_out, err_cap,
                  "could not open startup backmux executable for sandbox proxy: %s",
                  strerror(backmux_get_self_exe_errno()));
        return -1;
    }
    return copy_self_fd_to_private_bin(self_fd, &self_orig, store_base, out_path, out_cap, err_out, err_cap);
#else
    (void)store_base; (void)err_out; (void)err_cap;
    return backmux_resolve_self_executable_path(NULL, out_path, out_cap);
#endif
}

int backmux_sandbox_proxy_start(const struct backmux_store *store,
                                const char *id,
                                struct backmux_sandbox_cfg *cfg,
                                char *err_out,
                                size_t err_cap) {
#if defined(__linux__) || defined(__APPLE__)
    if (!cfg || !cfg->enabled) return 0;
    if (strcmp(cfg->network, "host") == 0) return 0;
    if (!store || !store->base[0] || !id || !id[0]) {
        proxy_err(err_out, err_cap, "missing store or id for sandbox proxy");
        return -1;
    }

    struct backmux_net_list list = {0};
    char err[256] = {0};
    const char *excl_ptrs[BACKMUX_SANDBOX_MAX_EXCLUDE];
    for (int i = 0; i < cfg->exclude_section_count; i++) excl_ptrs[i] = cfg->exclude_sections[i];
    if (backmux_network_load_filtered(cfg->home, cfg->network,
                                      cfg->exclude_section_count > 0 ? excl_ptrs : NULL,
                                      (size_t)cfg->exclude_section_count, &list, err, sizeof(err)) != 0) {
        proxy_err(err_out, err_cap, "%s", err[0] ? err : "failed to load sandbox network");
        return -1;
    }

    backmux_sandbox_gc_stale_dirs(store->base);

    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    char sandbox_dir[BACKMUX_PATH_MAX];
    if (backmux_checked_snprintf(cfg->sandbox_dir_name, sizeof(cfg->sandbox_dir_name), "%s.%ld.%lld",
                                 id, (long)getpid(),
                                 (long long)ts.tv_sec * 1000000000LL + (long long)ts.tv_nsec) != 0 ||
        backmux_checked_snprintf(sandbox_dir, sizeof(sandbox_dir), "%s/sandbox/%s",
                                 store->base, cfg->sandbox_dir_name) != 0 ||
        backmux_checked_snprintf(cfg->proxy_bridge_dir, sizeof(cfg->proxy_bridge_dir), "%s/bridge", sandbox_dir) != 0) {
        proxy_err(err_out, err_cap, "sandbox proxy path too long");
        backmux_net_list_free(&list);
        return -1;
    }

    char self_bin[BACKMUX_PATH_MAX];
    if (backmux_sandbox_get_private_self_bin(store->base, self_bin, sizeof(self_bin), err_out, err_cap) != 0) {
        backmux_net_list_free(&list);
        return -1;
    }

    int cfg_pipe[2] = {-1, -1};
    int ready_pipe[2] = {-1, -1};
    int life_pipe[2] = {-1, -1};
    if (backmux_cloexec_pipe(cfg_pipe) != 0 ||
        backmux_cloexec_pipe(ready_pipe) != 0 ||
        backmux_cloexec_pipe(life_pipe) != 0 ||
        move_fd_ge5(&cfg_pipe[0]) != 0 ||
        move_fd_ge5(&ready_pipe[1]) != 0 ||
        move_fd_ge5(&life_pipe[0]) != 0) {
        proxy_err(err_out, err_cap, "failed to create sandbox proxy pipes: %s", strerror(errno));
        if (cfg_pipe[0] >= 0) close(cfg_pipe[0]);
        if (cfg_pipe[1] >= 0) close(cfg_pipe[1]);
        if (ready_pipe[0] >= 0) close(ready_pipe[0]);
        if (ready_pipe[1] >= 0) close(ready_pipe[1]);
        if (life_pipe[0] >= 0) close(life_pipe[0]);
        if (life_pipe[1] >= 0) close(life_pipe[1]);
        backmux_net_list_free(&list);
        return -1;
    }

    int allow_loopback = 0;
#ifdef BACKMUX_TESTING
    const char *allow_lo_env = getenv("BACKMUX_TEST_PROXY_ALLOW_LOOPBACK");
    if (allow_lo_env && strcmp(allow_lo_env, "1") == 0) allow_loopback = 1;
#endif
#ifdef __APPLE__
    int bind_tcp_proxy = 1;
#else
    int bind_tcp_proxy = 0;
#endif

    posix_spawn_file_actions_t fa;
    if (posix_spawn_file_actions_init(&fa) != 0) {
        proxy_err(err_out, err_cap, "failed to init posix_spawn file actions");
        close(cfg_pipe[0]); close(cfg_pipe[1]);
        close(ready_pipe[0]); close(ready_pipe[1]);
        close(life_pipe[0]); close(life_pipe[1]);
        backmux_net_list_free(&list);
        return -1;
    }
    (void)posix_spawn_file_actions_adddup2(&fa, cfg_pipe[0], STDIN_FILENO);
    (void)posix_spawn_file_actions_addopen(&fa, STDOUT_FILENO, "/dev/null", O_WRONLY, 0);
    (void)posix_spawn_file_actions_addopen(&fa, STDERR_FILENO, "/dev/null", O_WRONLY, 0);
    (void)posix_spawn_file_actions_adddup2(&fa, ready_pipe[1], 3);
    (void)posix_spawn_file_actions_adddup2(&fa, life_pipe[0], 4);

    posix_spawnattr_t attr;
    posix_spawnattr_t *attr_ptr = NULL;
#if defined(__APPLE__) && defined(POSIX_SPAWN_CLOEXEC_DEFAULT)
    if (posix_spawnattr_init(&attr) == 0) {
        (void)posix_spawnattr_setflags(&attr, POSIX_SPAWN_CLOEXEC_DEFAULT);
        attr_ptr = &attr;
    }
#else
    (void)attr;
#endif

    char *spawn_argv[3] = {self_bin, "_sandbox-proxy", NULL};
    pid_t pid = -1;
    backmux_fork_lock();
    int sp_rc = posix_spawn(&pid, self_bin, &fa, attr_ptr, spawn_argv, environ);
    backmux_fork_unlock();
    posix_spawn_file_actions_destroy(&fa);
    if (attr_ptr) posix_spawnattr_destroy(attr_ptr);

    close(cfg_pipe[0]);
    close(ready_pipe[1]);
    close(life_pipe[0]);
    if (sp_rc != 0) {
        proxy_err(err_out, err_cap, "failed to spawn sandbox proxy: %s", strerror(sp_rc));
        close(cfg_pipe[1]);
        close(ready_pipe[0]);
        close(life_pipe[1]);
        backmux_net_list_free(&list);
        return -1;
    }

    write_proxy_config(cfg_pipe[1], sandbox_dir, cfg, &list, allow_loopback, bind_tcp_proxy);
    close(cfg_pipe[1]);
    backmux_net_list_free(&list);

    /* Reap _sandbox-proxy wrapper immediately (it forks the daemon and exits). */
    while (waitpid(pid, NULL, 0) < 0 && errno == EINTR) continue;

    char msg[512] = {0};
    size_t got = 0;
    while (got + 1 < sizeof(msg)) {
        ssize_t n = read(ready_pipe[0], msg + got, sizeof(msg) - 1 - got);
        if (n > 0) got += (size_t)n;
        else if (n < 0 && errno == EINTR) continue;
        else break;
    }
    close(ready_pipe[0]);

    if (got >= 1 && msg[0] == 'R') {
        if (got > 1) {
            char *end = NULL;
            unsigned long port = strtoul(msg + 1, &end, 10);
            if (!end || *end != '\0' || port == 0 || port > 65535UL) {
                close(life_pipe[1]);
                cfg->proxy_bridge_dir[0] = '\0';
                proxy_err(err_out, err_cap, "sandbox proxy returned invalid TCP port");
                return -1;
            }
            cfg->proxy_port = (uint16_t)port;
        }
        cfg->life_fd = life_pipe[1];
        return 0;
    }

    close(life_pipe[1]);
    cfg->proxy_bridge_dir[0] = '\0';
    if (got > 1 && msg[0] == 'E') {
        proxy_err(err_out, err_cap, "%s", msg + 1);
    } else {
        proxy_err(err_out, err_cap, "sandbox proxy failed to start");
    }
    return -1;
#else
    (void)store; (void)id; (void)cfg; (void)err_out; (void)err_cap;
    return 0;
#endif
}
