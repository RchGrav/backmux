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
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/file.h>
#include <sys/stat.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>
#ifdef __linux__
#include <sys/syscall.h>
#endif
#if defined(__linux__) || defined(__APPLE__)

static void close_other_fds(int keep1, int keep2) {
#if defined(__linux__) && defined(SYS_close_range)
    int lo = keep1 < keep2 ? keep1 : keep2;
    int hi = keep1 < keep2 ? keep2 : keep1;
    bool ok = true;
    if (lo > 3 && syscall(SYS_close_range, 3U, (unsigned int)(lo - 1), 0U) != 0) ok = false;
    if (ok && hi > lo + 1 && syscall(SYS_close_range, (unsigned int)(lo + 1), (unsigned int)(hi - 1), 0U) != 0) ok = false;
    if (ok && syscall(SYS_close_range, (unsigned int)(hi + 1), ~0U, 0U) != 0) ok = false;
    if (ok) return;
#endif
#ifdef __APPLE__
    DIR *d = opendir("/dev/fd");
#else
    DIR *d = opendir("/proc/self/fd");
#endif
    if (d) {
        int dfd = dirfd(d);
        struct dirent *ent;
        while ((ent = readdir(d)) != NULL) {
            if (ent->d_name[0] == '.') continue;
            char *end = NULL;
            long fd = strtol(ent->d_name, &end, 10);
            if (!end || *end != '\0' || fd <= 2 || fd == dfd || fd == keep1 || fd == keep2) continue;
            close((int)fd);
        }
        closedir(d);
        return;
    }
    long max_fd = sysconf(_SC_OPEN_MAX);
    if (max_fd < 0 || max_fd > 4096) max_fd = 4096;
    for (int fd = 3; fd < (int)max_fd; fd++) {
        if (fd != keep1 && fd != keep2) close(fd);
    }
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

    int ready_pipe[2] = {-1, -1};
    int life_pipe[2] = {-1, -1};
    if (backmux_cloexec_pipe(ready_pipe) != 0 || backmux_cloexec_pipe(life_pipe) != 0) {
        fprintf(stderr, "backmux: error: failed to create sandbox proxy pipes: %s\n", strerror(errno));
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

    backmux_fork_lock();
    pid_t mid = fork();
    if (mid != 0) backmux_fork_unlock();
    if (mid < 0) {
        fprintf(stderr, "backmux: error: failed to fork sandbox proxy: %s\n", strerror(errno));
        close(ready_pipe[0]);
        close(ready_pipe[1]);
        close(life_pipe[0]);
        close(life_pipe[1]);
        backmux_net_list_free(&list);
        return -1;
    }
    if (mid == 0) {
        backmux_fork_reset_child();
        (void)setsid();
        pid_t helper = fork();
        if (helper < 0) _exit(127);
        if (helper > 0) _exit(0);

        close_other_fds(ready_pipe[1], life_pipe[0]);
        backmux_close_stdio_to_devnull();

        const char **host_ptrs = build_host_ptrs(&list);
        bm_sandbox_port_t cports[BACKMUX_SANDBOX_MAX_PORTS];
        for (int i = 0; i < cfg->port_count && i < BACKMUX_SANDBOX_MAX_PORTS; i++) {
            cports[i].host_ip = cfg->ports[i].host_ip;
            cports[i].host_port = cfg->ports[i].host_port;
            cports[i].sandbox_port = cfg->ports[i].sandbox_port;
        }

        bm_sandbox_proxy_cfg_t pcfg = {
            .sandbox_dir = sandbox_dir,
            .network_name = cfg->network,
            .allow_hosts = host_ptrs,
            .allow_host_count = host_ptrs ? list.count : 0,
            .ports = cfg->port_count > 0 ? cports : NULL,
            .port_count = (size_t)cfg->port_count,
            .allow_loopback = allow_loopback,
#ifdef __APPLE__
            .bind_tcp_proxy = 1,
#else
            .bind_tcp_proxy = 0,
#endif
            .ready_fd = ready_pipe[1],
            .life_fd = life_pipe[0],
        };
        char perr[256] = {0};
        (void)bm_sandbox_proxy_run(&pcfg, perr, sizeof(perr));
        free(host_ptrs);
        backmux_net_list_free(&list);
        _exit(0);
    }

    /* Reap middle child immediately so no zombie remains. */
    while (waitpid(mid, NULL, 0) < 0 && errno == EINTR) continue;
    close(ready_pipe[1]);
    close(life_pipe[0]);
    backmux_net_list_free(&list);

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
