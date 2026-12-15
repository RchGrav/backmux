#pragma once
#ifndef BACKMUX_SANDBOX_INTERNAL_H
#define BACKMUX_SANDBOX_INTERNAL_H

#include "backmux/sandbox.h"

void backmux_sandbox_set_err(char *err, size_t err_cap, const char *fmt, ...);
bool backmux_sandbox_is_root(void);
bool backmux_sandbox_path_is_under(const char *path, const char *prefix);
bool backmux_sandbox_cwd_is_home(const struct backmux_sandbox_cfg *cfg);
bool backmux_sandbox_is_dangerous_host_path(const struct backmux_sandbox_cfg *cfg,
                                            const char *path,
                                            const char **reason_out);
bool backmux_sandbox_is_dangerous_cwd(const struct backmux_sandbox_cfg *cfg,
                                      const char *path,
                                      const char **reason_out);

/* Close every inherited fd > 2 except keep1 and keep2 (when > 2). */
void backmux_sandbox_close_extra_fds_keep2(int keep1, int keep2);
/* Close every inherited fd > 2 except keep_fd (when > 2). */
void backmux_sandbox_close_extra_fds(int keep_fd);

/* Harness host-side no-symlink filesystem helpers (sandbox_harness_fs.c). */
int backmux_sandbox_harness_ensure_dir(const char *base_dir, const char *rel_path,
                                       char *err, size_t err_cap);
int backmux_sandbox_harness_ensure_placeholder(const char *base_dir, const char *name,
                                               int kind, char *err, size_t err_cap);
int backmux_sandbox_harness_ensure_file(const char *home, const char *rel_path,
                                        char *err, size_t err_cap);
int backmux_sandbox_harness_check_file(const char *home, const char *rel_path,
                                       char *err, size_t err_cap);

#ifdef __linux__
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

/* Mount and path helpers (sandbox_linux_paths.c). */
unsigned long backmux_sandbox_preserve_mount_flags(const char *path);
int backmux_sandbox_open_nofollow(const char *path, bool want_dir);
int backmux_sandbox_mkdir_p(const char *path, mode_t mode);
int backmux_sandbox_join_newroot(const char *newroot, const char *abs_path,
                                 char *out, size_t cap);
int backmux_sandbox_bind_mount_fd(int src_fd, bool is_dir, const char *dst,
                                  bool ro, char *err, size_t err_cap);
int backmux_sandbox_bind_mount_path(const char *src, const char *dst,
                                    bool ro, char *err, size_t err_cap);

/* Per-launch private disk-backed HOME + stale-PID GC + host HOME cwd mount (sandbox_linux_home.c). */
int backmux_sandbox_home_create(const struct backmux_sandbox_cfg *cfg,
                                char *home_dir, size_t home_cap,
                                char *root_dir, size_t root_cap,
                                char *err, size_t err_cap);
void backmux_sandbox_home_cleanup(const char *home_dir, const char *root_dir);
int backmux_sandbox_linux_mount_home_cwd(const struct backmux_sandbox_cfg *cfg,
                                         const char *newroot,
                                         char *dst_home, size_t dst_cap,
                                         char *err, size_t err_cap);
int backmux_sandbox_linux_mount_toolchains_ro(const struct backmux_sandbox_cfg *cfg,
                                              const char *newroot,
                                              char *err, size_t err_cap);

/* Git worktree detection, mounting, and private copies (sandbox_linux_git*.c). */
int backmux_sandbox_git_open_nofollow_read(const char *path, bool want_dir,
                                           struct stat *st_out);
int backmux_sandbox_git_read_small_text(const char *path, char *buf, size_t cap);
int backmux_sandbox_git_mount_private_file(const char *stage_dir, int *counter,
                                           const char *host_path, const char *newroot,
                                           char *err, size_t err_cap);
int backmux_sandbox_git_mount_private_dir(const char *host_path, const char *newroot,
                                          char *err, size_t err_cap);
int backmux_stage_namespace(char *err, size_t cap);
int backmux_sandbox_stage_mount(const char *source, const char *dir, const char *dst,
                                char *err, size_t cap);
int backmux_sandbox_linux_mount_cwd_and_git(const struct backmux_sandbox_cfg *cfg,
                                            const char *newroot,
                                            char *mounted_root, size_t mounted_cap,
                                            char *err, size_t err_cap);

/* Launched program binary + symlink chain + #! interpreter (sandbox_linux_exec.c). */
int backmux_sandbox_linux_mount_exec(const struct backmux_sandbox_cfg *cfg,
                                     const char *newroot,
                                     const char *mounted_root,
                                     const char *exec_path,
                                     char *const *argv,
                                     char *err, size_t err_cap);

/* tmpfs_root projection and seed-file copying (sandbox_linux_tmpfs_root.c). */
bool backmux_sandbox_is_under_tmpfs_root(const struct backmux_sandbox_cfg *cfg, const char *p);
int backmux_sandbox_project_dir_tmpfs(const char *host_dir, const char *dst_dir,
                                      char *err, size_t err_cap);
int backmux_sandbox_copy_seed_to_path(const char *src, const char *dst,
                                      char *err, size_t err_cap);
int backmux_sandbox_linux_tmpfs_roots(const struct backmux_sandbox_cfg *cfg,
                                      const char *newroot,
                                      char *err, size_t err_cap);

/* Shared rw_root mounting with RO config overlays, private tmpfs subdirs,
 * ephemeral files, and standalone seed files (sandbox_linux_rw_root.c). */
bool backmux_sandbox_is_under_rw_root(const struct backmux_sandbox_cfg *cfg, const char *p);
int backmux_sandbox_linux_rw_roots(const struct backmux_sandbox_cfg *cfg,
                                   const char *newroot,
                                   char *err, size_t err_cap);

/* Default-deny pivot_root filesystem builder (sandbox_linux_root.c). */
int backmux_sandbox_linux_root(const struct backmux_sandbox_cfg *cfg,
                               const char *private_home,
                               const char *newroot_mp,
                               const char *exec_path,
                               char *const *argv,
                               bool with_pidns,
                               char *err, size_t err_cap);

/* Fork PID 1 init inside the new PID namespace, pivot_root, mount fresh /proc,
 * and exec the workload as PID 2 with Landlock scoping + seccomp-BPF. */
int backmux_sandbox_linux_pid_exec(const struct backmux_sandbox_cfg *cfg,
                                   const char *home_dir, const char *root_dir,
                                   int keep_fd, const char *exec_path,
                                   char *const *argv,
                                   char *err, size_t err_cap);

/* Enforce Landlock ABI >= 6 scoping (abstract Unix sockets + signals) for
 * --network host. Fails closed if unavailable. */
int backmux_sandbox_linux_landlock_scope(char *err, size_t err_cap);

/* Apply fail-closed seccomp-BPF syscall filter. */
int backmux_sandbox_linux_seccomp(char *err, size_t err_cap);
#endif

#endif /* BACKMUX_SANDBOX_INTERNAL_H */
