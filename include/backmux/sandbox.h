#pragma once
#ifndef BACKMUX_SANDBOX_H
#define BACKMUX_SANDBOX_H

/* sandbox: Backmux's own process sandbox (Linux namespaces + seccomp-BPF +
 * Landlock ABI v6 scoping; macOS Seatbelt via sandbox-exec). Depends only on core. */

#include "backmux/config.h"

#define BACKMUX_SANDBOX_MAX_MOUNTS    32
#define BACKMUX_SANDBOX_MAX_TMPFS     16
#define BACKMUX_SANDBOX_MAX_HIDDEN    16
#define BACKMUX_SANDBOX_MAX_RW          32
#define BACKMUX_SANDBOX_MAX_TMPFS_ROOTS 4
#define BACKMUX_SANDBOX_MAX_RW_ROOTS    4
#define BACKMUX_SANDBOX_MAX_RW_ENTRIES  48
#define BACKMUX_SANDBOX_MAX_TMPFS_ENTS  16
#define BACKMUX_SANDBOX_MAX_EPH_FILES   16
#define BACKMUX_SANDBOX_MAX_EPHEMERAL   24
#define BACKMUX_SANDBOX_MAX_SEEDS       8
#define BACKMUX_SANDBOX_MAX_ALLOW_ENV   64
#define BACKMUX_SANDBOX_MAX_PORTS       16
#define BACKMUX_SANDBOX_MAX_EXCLUDE     32

struct backmux_sandbox_port {
    char host_ip[64];
    uint16_t host_port;
    uint16_t sandbox_port;
};

struct backmux_sandbox_seed {
    char src[BACKMUX_PATH_MAX];
    char dst[BACKMUX_PATH_MAX];
};
#define BACKMUX_SANDBOX_MAX_SET_ENV   8

struct backmux_sandbox_set_env {
    char key[64];
    char val[BACKMUX_PATH_MAX];
};

struct backmux_sandbox_mount {
    char host[BACKMUX_PATH_MAX];
    char target[BACKMUX_PATH_MAX];
    bool read_only;
    /* True for Backmux-internal mounts (runtime dirs, MCP bridge) vs user -v mounts. */
    bool internal;
};

struct backmux_sandbox_cfg {
    bool enabled;
    bool read_only;
    bool signal_supervisor; /* ACP sends to one PID. Managed processes receive group signals. */
    struct backmux_sandbox_mount mounts[BACKMUX_SANDBOX_MAX_MOUNTS];
    int mount_count;
    char tmpfs[BACKMUX_SANDBOX_MAX_TMPFS][BACKMUX_PATH_MAX];
    int tmpfs_count;
    char network[64]; /* "", "none", "host", "default", or network name */
    char cwd[BACKMUX_PATH_MAX];
    char stage_dir[BACKMUX_PATH_MAX], stage_view[BACKMUX_PATH_MAX];
    char home[BACKMUX_PATH_MAX];
    char sandbox_dir[BACKMUX_PATH_MAX]; /* <store>/sandbox for per-launch private HOME & root */
    char hidden_paths[BACKMUX_SANDBOX_MAX_HIDDEN][BACKMUX_PATH_MAX];
    int hidden_count;
    char rw_paths[BACKMUX_SANDBOX_MAX_RW][BACKMUX_PATH_MAX];
    int rw_count;
    char tmpfs_roots[BACKMUX_SANDBOX_MAX_TMPFS_ROOTS][BACKMUX_PATH_MAX];
    int tmpfs_root_count;
    char rw_roots[BACKMUX_SANDBOX_MAX_RW_ROOTS][BACKMUX_PATH_MAX];
    int rw_root_count;
    char rw_entries[BACKMUX_SANDBOX_MAX_RW_ENTRIES][BACKMUX_PATH_MAX];
    int rw_entry_count;
    char rw_tmpfs_entries[BACKMUX_SANDBOX_MAX_TMPFS_ENTS][BACKMUX_PATH_MAX];
    int rw_tmpfs_entry_count;
    char ephemeral_files[BACKMUX_SANDBOX_MAX_EPH_FILES][BACKMUX_PATH_MAX];
    int ephemeral_file_count;
    char ephemeral_paths[BACKMUX_SANDBOX_MAX_EPHEMERAL][BACKMUX_PATH_MAX];
    int ephemeral_count;
    struct backmux_sandbox_seed seed_files[BACKMUX_SANDBOX_MAX_SEEDS];
    int seed_count;
    char allow_env[BACKMUX_SANDBOX_MAX_ALLOW_ENV][128];
    int allow_env_count;
    struct backmux_sandbox_set_env set_env[BACKMUX_SANDBOX_MAX_SET_ENV];
    int set_env_count;
    /* Extra colon-separated PATH entries prepended without clobbering -e PATH=. */
    char extra_path[BACKMUX_PATH_MAX];
    struct backmux_sandbox_port ports[BACKMUX_SANDBOX_MAX_PORTS];
    int port_count;
    char exclude_sections[BACKMUX_SANDBOX_MAX_EXCLUDE][64];
    int exclude_section_count;
    char proxy_bridge_dir[BACKMUX_PATH_MAX]; /* host <store>/sandbox/<sandbox_dir_name>/bridge */
    char sandbox_dir_name[128]; /* per-launch basename stored in run record */
    uint16_t proxy_port; /* loopback TCP proxy port on macOS; 0 = Unix bridge only */
    int life_fd; /* write end of host proxy lifetime pipe; -1 = none */
    int keep_fd; /* optional fd > 2 preserved across fd close; -1 = none */
    char private_self_bin[BACKMUX_PATH_MAX]; /* macOS per-process private backmux copy */
};

/* Compiled harness writable-paths table (gen/harness_paths.c). */
extern const char *const backmux_harness_paths_lines[];

/* Compiled read-only host toolchain table (gen/toolchain_paths.c). */
extern const char *const backmux_toolchain_paths_lines[];

/* Match launched program against data/sandbox/harness-paths.txt, safely create
 * absent 0700 harness directories under HOME (never following symlinks), and
 * populate cfg->rw_paths and cfg->set_env. */
int backmux_sandbox_apply_harness_paths(struct backmux_sandbox_cfg *cfg,
                                        int argc, char *const *argv,
                                        char *err, size_t err_cap);

/* Parse HOST:PATH[:ro|:rw] into *out. Returns 0 on success, -1 with err set. */
int backmux_sandbox_parse_mount(const char *spec, struct backmux_sandbox_mount *out,
                                char *err, size_t err_cap);

/* Validate a --tmpfs PATH target. Returns 0 on success, -1 with err set. */
int backmux_sandbox_validate_tmpfs(const char *path, char *err, size_t err_cap);

/* Validate a --network value ("none", "host", "default", or network name). */
int backmux_sandbox_validate_network(const char *net, char *err, size_t err_cap);

/* Parse [HOSTIP:]HOSTPORT:PORT into *out (default host_ip = "127.0.0.1"). */
int backmux_sandbox_parse_port(const char *spec, struct backmux_sandbox_port *out,
                               char *err, size_t err_cap);

/* Validate a complete sandbox configuration before fork. */
int backmux_sandbox_validate_cfg(const struct backmux_sandbox_cfg *cfg,
                                 char *err, size_t err_cap);

/* Filter process environment to the strict sandbox allow-list plus cfg->allow_env. */
void backmux_sandbox_filter_env_cfg(const struct backmux_sandbox_cfg *cfg);
void backmux_sandbox_filter_env(void);

/* Apply the sandbox to the current (child) process in place (without PID ns fork).
 * Fails closed: returns -1 with errno and err set on any refusal or error. */
int backmux_sandbox_apply(const struct backmux_sandbox_cfg *cfg,
                          char *err, size_t err_cap);

/* Apply the full sandbox (including PID namespace init on Linux, preserving keep_fd > 2
 * if >= 0) and exec the program. Only returns on error (-1 with errno and err set). */
int backmux_sandbox_exec(const struct backmux_sandbox_cfg *cfg, int keep_fd,
                         const char *exec_path, char *const *argv,
                         char *err, size_t err_cap);

/* Probe whether the full Linux sandbox setup (user/mount/PID/net namespaces,
 * pivot_root, /proc, seccomp) succeeds using the real sandbox start path;
 * returns 0 on success or -1 with err populated (always 0 on non-Linux). */
int backmux_sandbox_probe_userns(const struct backmux_sandbox_cfg *cfg,
                                 char *err, size_t err_cap);

#endif /* BACKMUX_SANDBOX_H */
