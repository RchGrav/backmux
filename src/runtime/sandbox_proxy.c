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
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/file.h>
#include <sys/stat.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

extern char **environ;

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

static void remove_dir_tree(const char *dir) {
    DIR *d = opendir(dir);
    if (!d) {
        (void)unlink(dir);
        return;
    }
    struct dirent *ent;
    while ((ent = readdir(d)) != NULL) {
        if (!strcmp(ent->d_name, ".") || !strcmp(ent->d_name, "..")) continue;
        char child[BACKMUX_PATH_MAX];
        if (backmux_checked_snprintf(child, sizeof(child), "%s/%s", dir, ent->d_name) != 0) continue;
        struct stat st;
        if (lstat(child, &st) == 0 && S_ISDIR(st.st_mode)) {
            remove_dir_tree(child);
        } else {
            (void)unlink(child);
        }
    }
    closedir(d);
    (void)rmdir(dir);
}

/* Remove stale <store>/sandbox/<id>.* directories whose flock is no longer held
 * and whose mtime is at least 60 seconds old (avoiding concurrent startup races). */
static void gc_stale_sandbox_dirs(const char *store_base) {
    char root[BACKMUX_PATH_MAX];
    if (backmux_checked_snprintf(root, sizeof(root), "%s/sandbox", store_base) != 0) return;
    DIR *d = opendir(root);
    if (!d) return;
    time_t now = time(NULL);
    struct dirent *ent;
    while ((ent = readdir(d)) != NULL) {
        if (ent->d_name[0] == '.') continue;
        char dir_path[BACKMUX_PATH_MAX], lock_path[BACKMUX_PATH_MAX];
        if (backmux_checked_snprintf(dir_path, sizeof(dir_path), "%s/%s", root, ent->d_name) != 0 ||
            backmux_checked_snprintf(lock_path, sizeof(lock_path), "%s/lock", dir_path) != 0) {
            continue;
        }
        struct stat st;
        if (lstat(dir_path, &st) != 0 || !S_ISDIR(st.st_mode)) continue;
        if (now > 0 && (st.st_mtime > now || (now - st.st_mtime) < 60)) continue;
        int lfd = open(lock_path, O_RDWR | O_NOFOLLOW | O_CLOEXEC);
        if (lfd < 0) continue;
        if (flock(lfd, LOCK_EX | LOCK_NB) == 0) {
            remove_dir_tree(dir_path);
        }
        close(lfd);
    }
    closedir(d);
}
#endif

static const char **build_host_ptrs(const struct backmux_net_list *list) {
    if (!list || list->count == 0) return NULL;
    const char **ptrs = calloc(list->count, sizeof(*ptrs));
    if (!ptrs) return NULL;
    for (size_t i = 0; i < list->count; i++) {
        ptrs[i] = list->rules[i].host;
    }
    return ptrs;
}

#ifdef __APPLE__
static bool path_under_dir(const char *path, const char *root) {
    if (!path || !root || !root[0]) return false;
    size_t rlen = strlen(root);
    while (rlen > 1 && root[rlen - 1] == '/') rlen--;
    if (strncmp(path, root, rlen) != 0) return false;
    return path[rlen] == '\0' || path[rlen] == '/';
}

static bool path_in_root(const char *cand, const char *cand_res, const char *root) {
    if (!root || !root[0]) return false;
    if (path_under_dir(cand, root) || (cand_res[0] && path_under_dir(cand_res, root))) return true;
    char root_res[PATH_MAX];
    if (realpath(root, root_res)) {
        if (path_under_dir(cand, root_res) || (cand_res[0] && path_under_dir(cand_res, root_res))) {
            return true;
        }
    }
    return false;
}

static bool self_bin_is_sandbox_writable(const struct backmux_sandbox_cfg *cfg, const char *self_bin) {
    char self_res[PATH_MAX] = "";
    (void)realpath(self_bin, self_res);
    if (cfg->cwd[0]) {
        if (path_in_root(self_bin, self_res, cfg->cwd)) return true;
        char cur[BACKMUX_PATH_MAX];
        if (backmux_checked_snprintf(cur, sizeof(cur), "%s", cfg->cwd) == 0) {
            for (;;) {
                if (strcmp(cur, "/") == 0 || (cfg->home[0] && strcmp(cur, cfg->home) == 0)) break;
                char dotgit[BACKMUX_PATH_MAX];
                struct stat st;
                if (backmux_checked_snprintf(dotgit, sizeof(dotgit), "%s/.git", cur) == 0 &&
                    lstat(dotgit, &st) == 0 && (S_ISDIR(st.st_mode) || S_ISREG(st.st_mode))) {
                    if (path_in_root(self_bin, self_res, cur)) return true;
                    break;
                }
                char *sl = strrchr(cur, '/');
                if (!sl || sl == cur) break;
                *sl = '\0';
            }
        }
    }
    for (int i = 0; i < cfg->rw_count; i++) {
        if (path_in_root(self_bin, self_res, cfg->rw_paths[i])) return true;
    }
    for (int i = 0; i < cfg->rw_root_count; i++) {
        if (path_in_root(self_bin, self_res, cfg->rw_roots[i])) return true;
    }
    for (int i = 0; i < cfg->mount_count; i++) {
        if (!cfg->mounts[i].read_only && path_in_root(self_bin, self_res, cfg->mounts[i].host)) {
            return true;
        }
    }
    return false;
}
#endif

int backmux_sandbox_proxy_start(const struct backmux_store *store,
                                const char *id,
                                struct backmux_sandbox_cfg *cfg) {
#if defined(__linux__) || defined(__APPLE__)
    if (!cfg || !cfg->enabled) return 0;
    if (strcmp(cfg->network, "host") == 0) return 0;
    if (!store || !store->base[0] || !id || !id[0]) {
        fprintf(stderr, "backmux: error: missing store or id for sandbox proxy\n");
        return -1;
    }

    struct backmux_net_list list = {0};
    char err[256] = {0};
    const char *excl_ptrs[BACKMUX_SANDBOX_MAX_EXCLUDE];
    for (int i = 0; i < cfg->exclude_section_count; i++) excl_ptrs[i] = cfg->exclude_sections[i];
    if (backmux_network_load_filtered(cfg->home, cfg->network,
                                      cfg->exclude_section_count > 0 ? excl_ptrs : NULL,
                                      (size_t)cfg->exclude_section_count, &list, err, sizeof(err)) != 0) {
        fprintf(stderr, "backmux: error: %s\n", err[0] ? err : "failed to load sandbox network");
        return -1;
    }

    gc_stale_sandbox_dirs(store->base);

    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    char sandbox_dir[BACKMUX_PATH_MAX];
    if (backmux_checked_snprintf(cfg->sandbox_dir_name, sizeof(cfg->sandbox_dir_name), "%s.%ld.%lld",
                                 id, (long)getpid(),
                                 (long long)ts.tv_sec * 1000000000LL + (long long)ts.tv_nsec) != 0 ||
        backmux_checked_snprintf(sandbox_dir, sizeof(sandbox_dir), "%s/sandbox/%s",
                                 store->base, cfg->sandbox_dir_name) != 0 ||
        backmux_checked_snprintf(cfg->proxy_bridge_dir, sizeof(cfg->proxy_bridge_dir), "%s/bridge", sandbox_dir) != 0) {
        fprintf(stderr, "backmux: error: sandbox proxy path too long\n");
        backmux_net_list_free(&list);
        return -1;
    }

#ifdef __linux__
    char self_bin[BACKMUX_PATH_MAX] = "/proc/self/exe";
#else
    char self_bin[BACKMUX_PATH_MAX];
    if (backmux_resolve_self_executable_path(NULL, self_bin, sizeof(self_bin)) != 0) {
        fprintf(stderr, "backmux: error: could not resolve backmux executable for sandbox proxy\n");
        backmux_net_list_free(&list);
        return -1;
    }
    if (self_bin_is_sandbox_writable(cfg, self_bin)) {
        fprintf(stderr,
                "backmux: error: refusing to start sandbox proxy from '%s' inside an agent-writable folder\n",
                self_bin);
        backmux_net_list_free(&list);
        return -1;
    }
#endif

    int cfg_pipe[2] = {-1, -1};
    int ready_pipe[2] = {-1, -1};
    int life_pipe[2] = {-1, -1};
    if (backmux_cloexec_pipe(cfg_pipe) != 0 ||
        backmux_cloexec_pipe(ready_pipe) != 0 ||
        backmux_cloexec_pipe(life_pipe) != 0 ||
        move_fd_ge5(&cfg_pipe[0]) != 0 ||
        move_fd_ge5(&ready_pipe[1]) != 0 ||
        move_fd_ge5(&life_pipe[0]) != 0) {
        fprintf(stderr, "backmux: error: failed to create sandbox proxy pipes: %s\n", strerror(errno));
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
        fprintf(stderr, "backmux: error: failed to init posix_spawn file actions\n");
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
        fprintf(stderr, "backmux: error: failed to spawn sandbox proxy: %s\n", strerror(sp_rc));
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
                fprintf(stderr, "backmux: error: sandbox proxy returned invalid TCP port\n");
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
        fprintf(stderr, "backmux: error: %s\n", msg + 1);
    } else {
        fprintf(stderr, "backmux: error: sandbox proxy failed to start\n");
    }
    return -1;
#else
    (void)store;
    (void)id;
    (void)cfg;
    return 0;
#endif
}

int backmux_sandbox_network_live_switch(const struct backmux_invocation *inv,
                                        const struct backmux_store *user_store,
                                        const struct backmux_store *system_store,
                                        const char *home,
                                        const char *net_name,
                                        const char *target_token) {
    if (!net_name || !net_name[0] || !target_token || !target_token[0]) {
        return BACKMUX_EXIT_USAGE;
    }
    if (strcmp(net_name, "host") == 0) {
        fprintf(stderr, "backmux: error: cannot switch a running sandboxed process to 'host' network\n");
        return 1;
    }

    struct backmux_net_list list = {0};
    char err[256] = {0};
    if (backmux_network_load(home, net_name, &list, err, sizeof(err)) != 0) {
        fprintf(stderr, "backmux: error: %s\n", err[0] ? err : "failed to load network");
        return 1;
    }

    struct backmux_resolved_target resolved;
    bool hit = false;
    int rc = backmux_resolve_single(inv, user_store, system_store, "inspect", "network", target_token, &resolved, &hit);
    if (!hit) {
        backmux_net_list_free(&list);
        return rc;
    }

    struct backmux_run_record r = {0};
    char rec_path[BACKMUX_PATH_MAX] = {0};
    bool ok = false;
    rc = backmux_load_target_record(&resolved, false, &r, rec_path, sizeof(rec_path), &ok);
    if (!ok) {
        backmux_net_list_free(&list);
        return rc;
    }

    char boot[128] = {0};
    enum run_state st = backmux_eval_state(&r, backmux_boot_id_or_null(boot));
    if (st != STATE_RUNNING) {
        fprintf(stderr, "backmux: error: process '%s' is not running\n", target_token);
        backmux_free_run_record(&r);
        backmux_net_list_free(&list);
        return 1;
    }
    if (!r.recipe.sandbox) {
        fprintf(stderr, "backmux: error: process '%s' is not running in a sandbox\n", target_token);
        backmux_free_run_record(&r);
        backmux_net_list_free(&list);
        return 1;
    }
    if (r.recipe.has_sandbox_network && strcmp(r.recipe.sandbox_network, "host") == 0) {
        fprintf(stderr, "backmux: error: process '%s' uses --network host and cannot be switched live\n", target_token);
        backmux_free_run_record(&r);
        backmux_net_list_free(&list);
        return 1;
    }

    if (!r.has_sandbox_dir || !r.sandbox_dir[0] ||
        strchr(r.sandbox_dir, '/') != NULL || strstr(r.sandbox_dir, "..") != NULL) {
        fprintf(stderr, "backmux: error: process '%s' has no active sandbox proxy directory\n", target_token);
        backmux_free_run_record(&r);
        backmux_net_list_free(&list);
        return 1;
    }
    char ctl_sock[BACKMUX_PATH_MAX];
    if (backmux_checked_snprintf(ctl_sock, sizeof(ctl_sock), "%s/sandbox/%s/ctl.sock",
                                 resolved.store.base, r.sandbox_dir) != 0) {
        fprintf(stderr, "backmux: error: sandbox proxy control socket path too long\n");
        backmux_free_run_record(&r);
        backmux_net_list_free(&list);
        return 1;
    }

    const char **host_ptrs = build_host_ptrs(&list);
    if (list.count > 0 && !host_ptrs) {
        fprintf(stderr, "backmux: error: out of memory\n");
        backmux_free_run_record(&r);
        backmux_net_list_free(&list);
        return 1;
    }

    int reload_rc = bm_sandbox_proxy_reload(ctl_sock, net_name, host_ptrs, list.count, err, sizeof(err));
    free(host_ptrs);
    backmux_net_list_free(&list);

    if (reload_rc != BM_OK) {
        fprintf(stderr, "backmux: error: %s\n", err[0] ? err : "failed to update sandbox proxy network");
        backmux_free_run_record(&r);
        return 1;
    }

    r.recipe.has_sandbox_network = true;
    snprintf(r.recipe.sandbox_network, sizeof(r.recipe.sandbox_network), "%s", net_name);
    char out_path[BACKMUX_PATH_MAX];
    if (backmux_write_record_atomic(resolved.store.record_dir, &r, r.recipe.argc, r.recipe.argv,
                                    out_path, sizeof(out_path)) != 0) {
        fprintf(stderr, "backmux: warning: proxy updated, but failed to update record: %s\n", strerror(errno));
    }
    backmux_free_run_record(&r);
    return 0;
}
