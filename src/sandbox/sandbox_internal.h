#pragma once
#ifndef BACKMUX_SANDBOX_INTERNAL_H
#define BACKMUX_SANDBOX_INTERNAL_H

#include "backmux/sandbox.h"

void backmux_sandbox_set_err(char *err, size_t err_cap, const char *fmt, ...);
bool backmux_sandbox_is_root(void);

/* Close every inherited fd > 2 except keep_fd (when >= 0). */
void backmux_sandbox_close_extra_fds(int keep_fd);

#ifdef __linux__
#define BACKMUX_SANDBOX_MAX_SCAN_MOUNTS 64
#define BACKMUX_SANDBOX_NET_BRIDGE_DIR  "/tmp/.backmux-net"
#define BACKMUX_SANDBOX_NET_PROXY_SOCK  "/tmp/.backmux-net/proxy.sock"

struct backmux_sandbox_net_bridge {
    bool active;
    int proxy_listen_fd;
    uint16_t proxy_port;
    int port_listen_fds[BACKMUX_SANDBOX_MAX_PORTS];
    uint16_t port_targets[BACKMUX_SANDBOX_MAX_PORTS];
    int port_count;
    int sig_pipe[2];
};

int backmux_sandbox_net_setup(struct backmux_sandbox_net_bridge *b,
                              const struct backmux_sandbox_cfg *cfg,
                              char *err, size_t err_cap);
void backmux_sandbox_net_apply_env(uint16_t proxy_port);
void backmux_sandbox_net_loop(struct backmux_sandbox_net_bridge *b,
                              pid_t work_pid,
                              int *work_status,
                              bool *have_work_status);
void backmux_sandbox_net_close(struct backmux_sandbox_net_bridge *b);

/* Mount-path and mountinfo helpers (sandbox_linux_paths.c). */
unsigned long backmux_sandbox_preserve_mount_flags(const char *path);
bool backmux_sandbox_path_is_under(const char *path, const char *prefix);
int backmux_sandbox_open_nofollow(const char *path, bool want_dir);
int backmux_sandbox_mkdir_p_tmpfs(const char *path, mode_t mode);
void backmux_sandbox_scan_mountinfo(char (*wsl_mps)[BACKMUX_PATH_MAX], int *wsl_count,
                                    char (*host_mps)[BACKMUX_PATH_MAX], int *host_count);

/* tmpfs_root projection and seed-file copying (sandbox_linux_tmpfs_root.c). */
bool backmux_sandbox_is_under_tmpfs_root(const struct backmux_sandbox_cfg *cfg, const char *p);
int backmux_sandbox_linux_tmpfs_roots(const struct backmux_sandbox_cfg *cfg,
                                      char *err, size_t err_cap);

/* Set up Linux mount namespace isolation (WSL, D-Bus, /dev/shm, /tmp, HOME ro,
 * --read-only, --tmpfs, -v, rw_paths, hidden_paths). */
int backmux_sandbox_linux_mounts(const struct backmux_sandbox_cfg *cfg,
                                 char *err, size_t err_cap);

/* Fork PID 1 init inside the new PID namespace, mount fresh /proc, and exec
 * the workload as PID 2 with Landlock scoping + seccomp-BPF. */
int backmux_sandbox_linux_pid_exec(const struct backmux_sandbox_cfg *cfg, int keep_fd,
                                   const char *exec_path, char *const *argv,
                                   char *err, size_t err_cap);

/* Enforce Landlock ABI >= 6 scoping (abstract Unix sockets + signals) for
 * --network host. Fails closed if unavailable. */
int backmux_sandbox_linux_landlock_scope(char *err, size_t err_cap);

/* Apply fail-closed seccomp-BPF syscall filter. */
int backmux_sandbox_linux_seccomp(char *err, size_t err_cap);
#endif

#endif /* BACKMUX_SANDBOX_INTERNAL_H */
