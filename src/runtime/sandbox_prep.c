/* runtime/sandbox_prep.c - assemble sandbox configuration from launch options,
 * hide Backmux's store/config/vault paths, populate env allow-list, copy/free
 * recipe sandbox metadata, and apply sandbox in direct/supervisor child paths. */
#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/core.h"
#include "backmux/access.h"
#include "backmux/network.h"
#include "backmux/sandbox.h"
#include "backmux/runtime.h"
#include "backmux/runtime_internal.h"
#include <stdarg.h>

static void prep_err(char *err_out, size_t err_cap, const char *fmt, ...) {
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

static int expand_tilde_path(const char *home, char *path, size_t cap) {
    if (path[0] != '~' || (path[1] != '/' && path[1] != '\0')) return 0;
    if (!home || home[0] != '/') return -1;
    char expanded[BACKMUX_PATH_MAX];
    if (path[1] == '\0') {
        if (backmux_checked_snprintf(expanded, sizeof(expanded), "%s", home) != 0) return -1;
    } else {
        if (backmux_checked_snprintf(expanded, sizeof(expanded), "%s/%s", home, path + 2) != 0) return -1;
    }
    if (backmux_checked_snprintf(path, cap, "%s", expanded) != 0) return -1;
    return 0;
}

static void append_unique_hidden(char out[][BACKMUX_PATH_MAX], int *count, int cap, const char *path) {
    if (!out || !count || !path || !path[0] || *count >= cap) return;
    for (int i = 0; i < *count; i++) {
        if (strcmp(out[i], path) == 0) return;
    }
    if (backmux_checked_snprintf(out[*count], BACKMUX_PATH_MAX, "%s", path) == 0) {
        (*count)++;
    }
}

int backmux_sandbox_collect_hidden_paths(const struct backmux_store *store, const char *home,
                                         char out[][BACKMUX_PATH_MAX], int cap) {
    int count = 0;
    if (store && store->base[0]) {
        append_unique_hidden(out, &count, cap, store->base);
        char vault_path[BACKMUX_PATH_MAX];
        if (backmux_checked_snprintf(vault_path, sizeof(vault_path), "%s/vault", store->base) == 0) {
            append_unique_hidden(out, &count, cap, vault_path);
        }
    }
    if (home && home[0] == '/') {
        char cfg_dir[BACKMUX_PATH_MAX];
        if (backmux_checked_snprintf(cfg_dir, sizeof(cfg_dir), "%s/.config/%s", home, BACKMUX_DIR_NAME) == 0) {
            append_unique_hidden(out, &count, cap, cfg_dir);
        }
        char state_dir[BACKMUX_PATH_MAX];
        if (backmux_checked_snprintf(state_dir, sizeof(state_dir), "%s/.local/state/%s", home, BACKMUX_DIR_NAME) == 0) {
            append_unique_hidden(out, &count, cap, state_dir);
        }
    }
    const char *xdg_cfg = getenv("XDG_CONFIG_HOME");
    if (xdg_cfg && xdg_cfg[0] == '/') {
        char dir[BACKMUX_PATH_MAX];
        if (backmux_checked_snprintf(dir, sizeof(dir), "%s/%s", xdg_cfg, BACKMUX_DIR_NAME) == 0) {
            append_unique_hidden(out, &count, cap, dir);
        }
    }
    const char *xdg_state = getenv("XDG_STATE_HOME");
    if (xdg_state && xdg_state[0] == '/') {
        char dir[BACKMUX_PATH_MAX];
        if (backmux_checked_snprintf(dir, sizeof(dir), "%s/%s", xdg_state, BACKMUX_DIR_NAME) == 0) {
            append_unique_hidden(out, &count, cap, dir);
        }
    }
    return count;
}

static void add_hidden_path(struct backmux_sandbox_cfg *cfg, const char *path) {
    if (!cfg) return;
    append_unique_hidden(cfg->hidden_paths, &cfg->hidden_count, BACKMUX_SANDBOX_MAX_HIDDEN, path);
}

static void add_allow_env_from_spec(struct backmux_sandbox_cfg *cfg, const char *spec) {
    if (!cfg || !spec || !spec[0] || cfg->allow_env_count >= BACKMUX_SANDBOX_MAX_ALLOW_ENV) return;
    const char *eq = strchr(spec, '=');
    size_t klen = eq ? (size_t)(eq - spec) : strlen(spec);
    if (klen == 0 || klen >= sizeof(cfg->allow_env[0])) return;
    char key[128];
    memcpy(key, spec, klen);
    key[klen] = '\0';
    for (int i = 0; i < cfg->allow_env_count; i++) {
        if (strcmp(cfg->allow_env[i], key) == 0) return;
    }
    memcpy(cfg->allow_env[cfg->allow_env_count++], key, klen + 1);
}

int backmux_sandbox_prepare(const struct backmux_invocation *inv,
                            const struct backmux_store *store,
                            const struct backmux_start_options *opts,
                            const char *cwd,
                            struct backmux_sandbox_cfg **out,
                            char *err_out,
                            size_t err_cap) {
    *out = NULL;
    if (!opts || !opts->sandbox) return 0;

    if (opts->host && opts->host[0]) {
        prep_err(err_out, err_cap, "--sandbox cannot be combined with --host yet");
        return BACKMUX_EXIT_USAGE;
    }

    struct backmux_sandbox_cfg *cfg = calloc(1, sizeof(*cfg));
    if (!cfg) {
        prep_err(err_out, err_cap, "out of memory preparing sandbox");
        return 1;
    }
    cfg->enabled = true;
    cfg->read_only = opts->sandbox_read_only;
    cfg->life_fd = -1;
    cfg->keep_fd = -1;

    const char *net = (opts->sandbox_network && opts->sandbox_network[0]) ? opts->sandbox_network : "default";
    snprintf(cfg->network, sizeof(cfg->network), "%s", net);

    if (cwd && cwd[0] == '/') {
        snprintf(cfg->cwd, sizeof(cfg->cwd), "%s", cwd);
    } else if (!getcwd(cfg->cwd, sizeof(cfg->cwd))) {
        cfg->cwd[0] = '\0';
    }

    char home_buf[BACKMUX_PATH_MAX] = "";
    if (backmux_resolve_home(inv, home_buf, sizeof(home_buf)) == 0 && home_buf[0] == '/') {
        snprintf(cfg->home, sizeof(cfg->home), "%s", home_buf);
    }

    char err[256] = {0};
    for (int i = 0; i < opts->sandbox_mountc; i++) {
        if (cfg->mount_count >= BACKMUX_SANDBOX_MAX_MOUNTS) {
            prep_err(err_out, err_cap, "too many sandbox volume mounts (max %d)", BACKMUX_SANDBOX_MAX_MOUNTS);
            free(cfg);
            return BACKMUX_EXIT_USAGE;
        }
        struct backmux_sandbox_mount m;
        if (backmux_sandbox_parse_mount(opts->sandbox_mounts[i], &m, err, sizeof(err)) != 0) {
            prep_err(err_out, err_cap, "%s", err);
            free(cfg);
            return BACKMUX_EXIT_USAGE;
        }
        if (expand_tilde_path(cfg->home, m.host, sizeof(m.host)) != 0 ||
            expand_tilde_path(cfg->home, m.target, sizeof(m.target)) != 0) {
            prep_err(err_out, err_cap, "cannot expand '~' in mount '%s'", opts->sandbox_mounts[i]);
            free(cfg);
            return BACKMUX_EXIT_USAGE;
        }
        if (m.host[0] != '/' && cfg->cwd[0]) {
            char abs_host[BACKMUX_PATH_MAX];
            if (backmux_checked_snprintf(abs_host, sizeof(abs_host), "%s/%s", cfg->cwd, m.host) != 0) {
                prep_err(err_out, err_cap, "mount host path too long: %s", m.host);
                free(cfg);
                return BACKMUX_EXIT_USAGE;
            }
            snprintf(m.host, sizeof(m.host), "%s", abs_host);
        }
        cfg->mounts[cfg->mount_count++] = m;
    }

    for (int i = 0; i < opts->sandbox_tmpfsc; i++) {
        if (cfg->tmpfs_count >= BACKMUX_SANDBOX_MAX_TMPFS) {
            prep_err(err_out, err_cap, "too many --tmpfs mounts (max %d)", BACKMUX_SANDBOX_MAX_TMPFS);
            free(cfg);
            return BACKMUX_EXIT_USAGE;
        }
        if (backmux_sandbox_validate_tmpfs(opts->sandbox_tmpfs[i], err, sizeof(err)) != 0) {
            prep_err(err_out, err_cap, "%s", err);
            free(cfg);
            return BACKMUX_EXIT_USAGE;
        }
        snprintf(cfg->tmpfs[cfg->tmpfs_count++], sizeof(cfg->tmpfs[0]), "%s", opts->sandbox_tmpfs[i]);
    }

    for (int i = 0; i < opts->sandbox_portc; i++) {
        if (cfg->port_count >= BACKMUX_SANDBOX_MAX_PORTS) {
            prep_err(err_out, err_cap, "too many published ports (max %d)", BACKMUX_SANDBOX_MAX_PORTS);
            free(cfg);
            return BACKMUX_EXIT_USAGE;
        }
        struct backmux_sandbox_port p;
        if (backmux_sandbox_parse_port(opts->sandbox_ports[i], &p, err, sizeof(err)) != 0) {
            prep_err(err_out, err_cap, "%s", err);
            free(cfg);
            return BACKMUX_EXIT_USAGE;
        }
        for (int j = 0; j < cfg->port_count; j++) {
            if (cfg->ports[j].host_port == p.host_port && strcmp(cfg->ports[j].host_ip, p.host_ip) == 0) {
                prep_err(err_out, err_cap, "duplicate published host port %s:%u",
                         p.host_ip, (unsigned)p.host_port);
                free(cfg);
                return BACKMUX_EXIT_USAGE;
            }
        }
        cfg->ports[cfg->port_count++] = p;
    }

    /* Explicit -e and --secret keys pass through the strict env allow-list. */
    for (int i = 0; i < opts->envc; i++) add_allow_env_from_spec(cfg, opts->env[i]);
    for (int i = 0; i < opts->secretc; i++) add_allow_env_from_spec(cfg, opts->secrets[i]);

    /* Always protect the store, vault, and ~/.config/backmux; stage per-launch sandbox HOME in store. */
    if (store && store->base[0]) {
        (void)backmux_checked_snprintf(cfg->sandbox_dir, sizeof(cfg->sandbox_dir), "%s/sandbox", store->base);
    }
    char hidden[BACKMUX_SANDBOX_MAX_HIDDEN][BACKMUX_PATH_MAX];
    int nhidden = backmux_sandbox_collect_hidden_paths(store, cfg->home, hidden, BACKMUX_SANDBOX_MAX_HIDDEN);
    for (int i = 0; i < nhidden; i++) add_hidden_path(cfg, hidden[i]);

    if (backmux_sandbox_apply_harness_paths(cfg, opts->argc, opts->argv, err, sizeof(err)) != 0) {
        prep_err(err_out, err_cap, "%s", err);
        free(cfg);
        return BACKMUX_EXIT_USAGE;
    }
    backmux_sandbox_expose_runtime_paths(cfg, opts->argc, opts->argv);

    if (opts->sandbox_exclude_count > 0 && opts->sandbox_exclude_sections) {
        for (int i = 0; i < opts->sandbox_exclude_count; i++) {
            if (!opts->sandbox_exclude_sections[i] || !opts->sandbox_exclude_sections[i][0]) continue;
            if (cfg->exclude_section_count >= BACKMUX_SANDBOX_MAX_EXCLUDE) {
                prep_err(err_out, err_cap, "too many excluded network sections (max %d)",
                         BACKMUX_SANDBOX_MAX_EXCLUDE);
                free(cfg);
                return BACKMUX_EXIT_USAGE;
            }
            snprintf(cfg->exclude_sections[cfg->exclude_section_count++],
                     sizeof(cfg->exclude_sections[0]), "%s", opts->sandbox_exclude_sections[i]);
        }
    }

    if (backmux_sandbox_validate_cfg(cfg, err, sizeof(err)) != 0) {
        prep_err(err_out, err_cap, "%s", err);
        free(cfg);
        return BACKMUX_EXIT_USAGE;
    }
    if (strcmp(cfg->network, "none") != 0 && strcmp(cfg->network, "host") != 0) {
        struct backmux_net_list check = {0};
        const char *excl_ptrs[BACKMUX_SANDBOX_MAX_EXCLUDE];
        for (int i = 0; i < cfg->exclude_section_count; i++) excl_ptrs[i] = cfg->exclude_sections[i];
        if (backmux_network_load_filtered(cfg->home, cfg->network,
                                          cfg->exclude_section_count > 0 ? excl_ptrs : NULL,
                                          (size_t)cfg->exclude_section_count, &check, err, sizeof(err)) != 0) {
            prep_err(err_out, err_cap, "%s", err[0] ? err : "failed to load sandbox network");
            free(cfg);
            return BACKMUX_EXIT_USAGE;
        }
        backmux_net_list_free(&check);
    }
    *out = cfg;
    return 0;
}

void backmux_sandbox_exec_or_fail(const struct backmux_sandbox_cfg *cfg,
                                  int handshake_fd,
                                  const char *exec_path,
                                  char *const *argv) {
    if (cfg && cfg->enabled) {
        char err[512] = {0};
        (void)backmux_sandbox_exec(cfg, handshake_fd, exec_path, argv, err, sizeof(err));
        int e = errno ? errno : EPERM;
        if (handshake_fd >= 0) {
            backmux_write_exec_handshake_msg(handshake_fd, e, err);
        } else {
            fprintf(stderr, "backmux: cannot restart '%s': %s\n", exec_path, err[0] ? err : strerror(e));
        }
        _exit(127);
    }
    execv(exec_path, argv);
    int e = errno ? errno : EIO;
    if (handshake_fd >= 0) {
        (void)backmux_write_all(handshake_fd, &e, sizeof(e));
    } else {
        fprintf(stderr, "backmux: cannot restart '%s': %s\n", exec_path, strerror(e));
    }
    _exit(127);
}

int backmux_recipe_copy_sandbox(struct backmux_recipe *dst,
                                const struct backmux_start_options *opts) {
    if (!dst || !opts) return 0;
    dst->sandbox = opts->sandbox;
    dst->sandbox_explicit = opts->sandbox;
    dst->sandbox_read_only = opts->sandbox_read_only;
    if (opts->sandbox_network && opts->sandbox_network[0]) {
        dst->has_sandbox_network = true;
        snprintf(dst->sandbox_network, sizeof(dst->sandbox_network), "%s", opts->sandbox_network);
    }
    if (opts->sandbox_mountc > 0 && opts->sandbox_mounts) {
        if (backmux_copy_argv(&dst->sandbox_mounts, opts->sandbox_mountc, opts->sandbox_mounts) != 0) return -1;
        dst->sandbox_mountc = opts->sandbox_mountc;
    }
    if (opts->sandbox_tmpfsc > 0 && opts->sandbox_tmpfs) {
        if (backmux_copy_argv(&dst->sandbox_tmpfs, opts->sandbox_tmpfsc, opts->sandbox_tmpfs) != 0) return -1;
        dst->sandbox_tmpfsc = opts->sandbox_tmpfsc;
    }
    if (opts->sandbox_portc > 0 && opts->sandbox_ports) {
        if (backmux_copy_argv(&dst->sandbox_ports, opts->sandbox_portc, opts->sandbox_ports) != 0) return -1;
        dst->sandbox_portc = opts->sandbox_portc;
    }
    if (opts->policy && opts->policy[0]) {
        dst->has_policy = true;
        snprintf(dst->policy, sizeof(dst->policy), "%s", opts->policy);
    }
    return 0;
}

void backmux_recipe_free_launch_lists(struct backmux_recipe *r) {
    if (!r) return;
    backmux_free_argv_alloc(r->env, r->envc);
    backmux_free_argv_alloc(r->secrets, r->secretc);
    backmux_free_argv_alloc(r->sandbox_mounts, r->sandbox_mountc);
    backmux_free_argv_alloc(r->sandbox_tmpfs, r->sandbox_tmpfsc);
    backmux_free_argv_alloc(r->sandbox_ports, r->sandbox_portc);
    r->env = r->secrets = r->sandbox_mounts = r->sandbox_tmpfs = r->sandbox_ports = NULL;
    r->envc = r->secretc = r->sandbox_mountc = r->sandbox_tmpfsc = r->sandbox_portc = 0;
}

int backmux_report_start_failure(const char *name, int err_no, const char *detail) {
    if (detail && detail[0]) {
        fprintf(stderr, "backmux: error: %s\n", detail);
        return (err_no == EACCES || err_no == ENOEXEC || err_no == EISDIR || err_no == EPERM) ? 126 : 1;
    }
    if (err_no == ENOENT) {
        fprintf(stderr, "backmux: cannot start '%s': command not found\n", name);
        return 127;
    }
    fprintf(stderr, "backmux: cannot start '%s': %s\n", name, strerror(err_no));
    return (err_no == EACCES || err_no == ENOEXEC || err_no == EISDIR || err_no == EPERM) ? 126 : 1;
}
