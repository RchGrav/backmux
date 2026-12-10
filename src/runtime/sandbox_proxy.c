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

static void gc_short_sock_pointer(const char *ptr_path) {
    struct stat st;
    if (lstat(ptr_path, &st) != 0 || !S_ISREG(st.st_mode) ||
        st.st_uid != geteuid() || st.st_size <= 0 || st.st_size >= 256) return;
    int fd = open(ptr_path, O_RDONLY | O_NOFOLLOW | O_CLOEXEC);
    if (fd < 0) return;
    char buf[256];
    ssize_t n = read(fd, buf, sizeof(buf) - 1);
    close(fd);
    if (n <= 0) return;
    buf[n] = '\0';
    char *nl = strpbrk(buf, "\r\n");
    if (nl) *nl = '\0';
    char *sl = strrchr(buf, '/');
    if (!sl || sl == buf) return;
    *sl = '\0';
    char *base = strrchr(buf, '/');
    if (!base || strncmp(base + 1, "bmpx.", 5) != 0) return;
    struct stat dst;
    if (lstat(buf, &dst) == 0 && S_ISDIR(dst.st_mode) && dst.st_uid == geteuid()) remove_dir_tree(buf);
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
            char sock_p[BACKMUX_PATH_MAX];
            if (backmux_checked_snprintf(sock_p, sizeof(sock_p), "%s/bridge/proxy.sock", dir_path) == 0) {
                gc_short_sock_pointer(sock_p);
            }
            if (backmux_checked_snprintf(sock_p, sizeof(sock_p), "%s/ctl.sock", dir_path) == 0) {
                gc_short_sock_pointer(sock_p);
            }
            remove_dir_tree(dir_path);
        }
        close(lfd);
    }
    closedir(d);
}
#endif

#ifdef __APPLE__
static int copy_self_fd_to_private_bin(int sfd, const struct stat *orig,
                                       const char *store_base,
                                       char *out_path, size_t out_cap) {
    struct stat cur;
    if (fstat(sfd, &cur) != 0 || !S_ISREG(cur.st_mode) ||
        cur.st_dev != orig->st_dev || cur.st_ino != orig->st_ino ||
        cur.st_size != orig->st_size ||
        cur.st_ctimespec.tv_sec != orig->st_ctimespec.tv_sec ||
        cur.st_ctimespec.tv_nsec != orig->st_ctimespec.tv_nsec) {
        fprintf(stderr, "backmux: error: the backmux binary changed since this process started\n");
        return -1;
    }

    char sb_root[BACKMUX_PATH_MAX], bin_dir[BACKMUX_PATH_MAX];
    if (backmux_checked_snprintf(sb_root, sizeof(sb_root), "%s/sandbox", store_base) != 0 ||
        backmux_checked_snprintf(bin_dir, sizeof(bin_dir), "%s/sandbox/proxy-bin", store_base) != 0) {
        fprintf(stderr, "backmux: error: sandbox proxy binary cache path too long\n");
        return -1;
    }
    if ((mkdir(sb_root, 0700) != 0 && errno != EEXIST) ||
        (mkdir(bin_dir, 0700) != 0 && errno != EEXIST)) {
        fprintf(stderr, "backmux: error: cannot create sandbox proxy binary cache '%s': %s\n",
                bin_dir, strerror(errno));
        return -1;
    }
    struct stat dst_st;
    if (lstat(bin_dir, &dst_st) != 0 || !S_ISDIR(dst_st.st_mode) || dst_st.st_uid != geteuid()) {
        fprintf(stderr, "backmux: error: sandbox proxy binary cache '%s' is not an owned directory\n",
                bin_dir);
        return -1;
    }
    (void)chmod(bin_dir, 0700);

    if (backmux_checked_snprintf(out_path, out_cap, "%s/backmux.%llu.%llu.%lld.%lld.%ld",
                                 bin_dir,
                                 (unsigned long long)orig->st_dev,
                                 (unsigned long long)orig->st_ino,
                                 (long long)orig->st_size,
                                 (long long)orig->st_ctimespec.tv_sec,
                                 (long)orig->st_ctimespec.tv_nsec) != 0) {
        fprintf(stderr, "backmux: error: sandbox proxy binary path too long\n");
        return -1;
    }

    struct stat cached;
    if (lstat(out_path, &cached) == 0 && S_ISREG(cached.st_mode) &&
        cached.st_uid == geteuid() && (cached.st_mode & 0777) == 0700 &&
        cached.st_size == orig->st_size) {
        return 0;
    }

    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    char tmp[BACKMUX_PATH_MAX];
    if (backmux_checked_snprintf(tmp, sizeof(tmp), "%s/.tmp.%ld.%lld",
                                 bin_dir, (long)getpid(),
                                 (long long)ts.tv_sec * 1000000000LL + (long long)ts.tv_nsec) != 0) {
        fprintf(stderr, "backmux: error: sandbox proxy temp binary path too long\n");
        return -1;
    }
    int dfd = open(tmp, O_WRONLY | O_CREAT | O_EXCL | O_NOFOLLOW | O_CLOEXEC, 0700);
    if (dfd < 0) {
        fprintf(stderr, "backmux: error: failed to stage sandbox proxy binary: %s\n", strerror(errno));
        return -1;
    }
    char buf[32768];
    off_t off = 0;
    while (off < orig->st_size) {
        ssize_t n = pread(sfd, buf, sizeof(buf), off);
        if (n < 0) {
            if (errno == EINTR) continue;
            close(dfd);
            (void)unlink(tmp);
            fprintf(stderr, "backmux: error: failed reading backmux binary: %s\n", strerror(errno));
            return -1;
        }
        if (n == 0) break;
        if (write_all_fd(dfd, buf, (size_t)n) != 0) {
            close(dfd);
            (void)unlink(tmp);
            fprintf(stderr, "backmux: error: failed writing staged proxy binary: %s\n", strerror(errno));
            return -1;
        }
        off += n;
    }
    if (off != orig->st_size || fchmod(dfd, 0700) != 0 || close(dfd) != 0) {
        (void)unlink(tmp);
        fprintf(stderr, "backmux: error: failed finalizing staged proxy binary\n");
        return -1;
    }
    if (fstat(sfd, &cur) != 0 ||
        cur.st_dev != orig->st_dev || cur.st_ino != orig->st_ino ||
        cur.st_size != orig->st_size ||
        cur.st_ctimespec.tv_sec != orig->st_ctimespec.tv_sec ||
        cur.st_ctimespec.tv_nsec != orig->st_ctimespec.tv_nsec) {
        (void)unlink(tmp);
        fprintf(stderr, "backmux: error: the backmux binary changed since this process started\n");
        return -1;
    }
    if (rename(tmp, out_path) != 0) {
        (void)unlink(tmp);
        fprintf(stderr, "backmux: error: failed installing staged proxy binary: %s\n", strerror(errno));
        return -1;
    }
    return 0;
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
    struct stat self_orig;
    int self_fd = backmux_get_self_exe_fd(&self_orig);
    if (self_fd < 0) {
        fprintf(stderr, "backmux: error: could not open startup backmux executable for sandbox proxy\n");
        backmux_net_list_free(&list);
        return -1;
    }
    if (copy_self_fd_to_private_bin(self_fd, &self_orig, store->base, self_bin, sizeof(self_bin)) != 0) {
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
