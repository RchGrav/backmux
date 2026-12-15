/* runtime/remote_acp_sandbox.c - spawn a local ACP harness child inside
 * Backmux's sandbox while keeping the broker on the host side. */
#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/core.h"
#include "backmux/platform.h"
#include "backmux/term.h"
#include "backmux/sandbox.h"
#include "backmux/runtime.h"
#include "backmux/store.h"
#include "backmux/runtime_internal.h"
#include "remote_internal.h"
#include "backmux_core.h"

#include <dirent.h>
#include <errno.h>
#include <fcntl.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <sys/wait.h>
#include <unistd.h>
#ifdef __linux__
#include <sys/prctl.h>
#endif

static void set_err(char *err, size_t cap, const char *msg) {
    if (!err || cap == 0) return;
    snprintf(err, cap, "%s", msg ? msg : "");
}

static int cloexec_pipe(int p[2]) {
    return backmux_cloexec_pipe(p);
}

static bool path_under(const char *path, const char *root) {
    if (!path || !root || !root[0]) return false;
    size_t rlen = strlen(root);
    while (rlen > 1 && root[rlen - 1] == '/') rlen--;
    if (strncmp(path, root, rlen) != 0) return false;
    return path[rlen] == '\0' || path[rlen] == '/';
}

static bool is_system_dir_path(const char *path) {
    static const char *const dirs[] = {
        "/usr", "/bin", "/sbin", "/lib", "/lib64", "/lib32", "/libx32", "/opt", "/snap", "/nix"
    };
    for (size_t i = 0; i < sizeof(dirs) / sizeof(dirs[0]); i++) {
        if (path_under(path, dirs[i])) return true;
    }
    return false;
}

static bool is_running_as_root(void) {
    if (geteuid() == 0) return true;
#ifdef BACKMUX_TESTING
    const char *fake = getenv("BACKMUX_TEST_FAKE_ROOT");
    if (fake && fake[0] && strcmp(fake, "0") != 0) return true;
#endif
    return false;
}

static void maybe_expose_ro_path(struct backmux_sandbox_cfg *sb, const char *path, bool want_dir) {
    if (!sb || !path || path[0] != '/' || sb->mount_count >= BACKMUX_SANDBOX_MAX_MOUNTS) return;
    if (backmux_sandbox_has_writable_symlink_component(sb, path)) return;
    char resolved[PATH_MAX];
    if (!realpath(path, resolved)) return;
    struct stat st;
    if (stat(resolved, &st) != 0) return;
    if (want_dir ? !S_ISDIR(st.st_mode) : !S_ISREG(st.st_mode)) return;
    if (is_system_dir_path(resolved)) return;
    if (sb->cwd[0] && path_under(resolved, sb->cwd)) return;
    for (int i = 0; i < sb->hidden_count; i++) {
        if (sb->hidden_paths[i][0] && path_under(resolved, sb->hidden_paths[i])) return;
    }
    for (int i = 0; i < sb->mount_count; i++) {
        if (strcmp(sb->mounts[i].target, resolved) == 0 ||
            path_under(resolved, sb->mounts[i].target)) {
            return;
        }
    }
    struct backmux_sandbox_mount m;
    memset(&m, 0, sizeof(m));
    if (backmux_checked_snprintf(m.host, sizeof(m.host), "%s", resolved) != 0 ||
        backmux_checked_snprintf(m.target, sizeof(m.target), "%s", resolved) != 0) {
        return;
    }
    m.read_only = true;
    m.internal = true;
    sb->mounts[sb->mount_count++] = m;
}

/* Expose the backmux binary read-only inside the sandbox when it lives outside
 * system directories and cwd, so `mcpServers` (`backmux mcp --bridge
 * /tmp/.backmux-mcp/mcp.sock`) runs while store/vault/config stay hidden. */
static void maybe_expose_backmux_bin(struct backmux_sandbox_cfg *sb, const char *bin) {
#ifdef __APPLE__
    if (sb && bin && bin[0] == '/') {
        for (int i = 0; i < sb->hidden_count; i++) {
            if (sb->hidden_paths[i][0] && path_under(bin, sb->hidden_paths[i])) {
                (void)backmux_checked_snprintf(sb->private_self_bin, sizeof(sb->private_self_bin), "%s", bin);
                return;
            }
        }
    }
#endif
    maybe_expose_ro_path(sb, bin, false);
}

/* Expose a registry-installed ACP agent's cache directory (~/.cache/backmux/agents/<id>)
 * or a standalone ACP binary outside system dirs read-only so sandboxed agents can exec. */
static void maybe_expose_acp_target(struct backmux_sandbox_cfg *sb, const char *exec_path) {
    if (!sb || !exec_path || exec_path[0] != '/') return;
    char home[BACKMUX_PATH_MAX] = "";
    if (backmux_resolve_env_or_passwd_home(home, sizeof(home)) == 0 && home[0] == '/') {
        char root[BACKMUX_PATH_MAX], root_res[PATH_MAX], exec_res[PATH_MAX];
        for (int i = 0; i < 2; ++i)
        if (backmux_checked_snprintf(root, sizeof(root), "%s/.cache/backmux/%s", home, i ? "eval" : "agents") == 0 &&
            realpath(root, root_res) && realpath(exec_path, exec_res) && path_under(exec_res, root_res)) {
            const char *rel = exec_res + strlen(root_res);
            while (*rel == '/') rel++;
            const char *slash = strchr(rel, '/');
            size_t seg_len = slash ? (size_t)(slash - rel) : strlen(rel);
            if (seg_len > 0 && seg_len < 128) {
                char agent_dir[BACKMUX_PATH_MAX];
                if (backmux_checked_snprintf(agent_dir, sizeof(agent_dir), "%s/%.*s", root, (int)seg_len, rel) == 0) {
                    maybe_expose_ro_path(sb, agent_dir, true);
                    return;
                }
            }
        }
    }
    maybe_expose_ro_path(sb, exec_path, false);
}

static void apply_child_env_pairs(const char *const *env_pairs, size_t env_count) {
    for (size_t i = 0; i < env_count; i++) {
        const char *pair = env_pairs[i];
        if (!pair) continue;
        const char *eq = strchr(pair, '=');
        if (!eq || eq == pair) continue;
        size_t klen = (size_t)(eq - pair);
        char key[256];
        if (klen >= sizeof(key)) continue;
        memcpy(key, pair, klen);
        key[klen] = '\0';
        (void)setenv(key, eq + 1, 1);
    }
}

static void close_pair(int p[2]) {
    if (p[0] >= 0) close(p[0]);
    if (p[1] >= 0) close(p[1]);
    p[0] = p[1] = -1;
}

static void maybe_expose_mcp_bridge(struct backmux_sandbox_cfg *sb, const char *bridge_dir) {
    if (!sb || !bridge_dir || bridge_dir[0] != '/' || sb->mount_count >= BACKMUX_SANDBOX_MAX_MOUNTS) return;
    char resolved[PATH_MAX];
    if (!realpath(bridge_dir, resolved)) return;
    struct stat st;
    if (stat(resolved, &st) != 0 || !S_ISDIR(st.st_mode)) return;
    struct backmux_sandbox_mount m;
    memset(&m, 0, sizeof(m));
    if (backmux_checked_snprintf(m.host, sizeof(m.host), "%s", resolved) != 0 ||
        backmux_checked_snprintf(m.target, sizeof(m.target), "%s", "/tmp/.backmux-mcp") != 0) {
        return;
    }
    m.read_only = true;
    m.internal = true;
    sb->mounts[sb->mount_count++] = m;
}

static bool is_kernel_sandbox_unavailable(int child_errno, const char *msg) {
    if (msg && msg[0]) {
        if (strstr(msg, "unprivileged user namespaces") ||
            strstr(msg, "unshare failed") ||
            strstr(msg, "sandbox requires user") ||
            strstr(msg, "sandbox is not supported") ||
            strstr(msg, "running as root") ||
            strstr(msg, "sandboxing refuses root") ||
            strstr(msg, "cannot be used as root")) {
            return true;
        }
        return false;
    }
    return child_errno == EPERM || child_errno == ENOSYS || child_errno == EACCES;
}

static bool validate_user_mounts(const struct backmux_sandbox_cfg *sb, char *err, size_t err_cap) {
    for (int i = 0; i < sb->mount_count; i++) {
        struct stat st;
        if (stat(sb->mounts[i].host, &st) != 0) {
            if (err && err_cap) {
                snprintf(err, err_cap, "sandbox volume host path '%s': %s",
                         sb->mounts[i].host, strerror(errno));
            }
            return false;
        }
    }
    return true;
}

int remote_acp_sandbox_spawn(void *vctx,
                             const char *id,
                             const char *cwd,
                             const char *policy_name,
                             const char *mcp_bridge_dir,
                             const char *const *argv,
                             size_t argc,
                             const char *const *env_pairs,
                             size_t env_count,
                             bm_acp_sandbox_child_t *out,
                             char *err,
                             size_t err_cap) {
    struct backmux_acp_sandbox_ctx *ctx = (struct backmux_acp_sandbox_ctx *)vctx;
    if (!ctx || !ctx->store || !id || !*id || !argv || argc == 0 || !argv[0] || !out) {
        set_err(err, err_cap, "invalid arguments for ACP sandbox launch");
        return -1;
    }
    memset(out, 0, sizeof(*out));
    out->stdin_fd = out->stdout_fd = out->stderr_fd = out->life_fd = -1;

    char exec_path[BACKMUX_PATH_MAX];
    if (backmux_find_binary_path(argv[0], exec_path, sizeof(exec_path)) != 0) {
        if (err && err_cap) {
            snprintf(err, err_cap, "failed to find ACP target '%s': %s", argv[0], strerror(errno));
        }
        return -1;
    }

    if (is_running_as_root()) {
        set_err(err, err_cap, "running as root; sandboxing refuses root");
        return 1;
    }

    char **argv_copy = calloc(argc + 1, sizeof(*argv_copy));
    char **env_copy = env_count > 0 ? calloc(env_count + 1, sizeof(*env_copy)) : NULL;
    if (!argv_copy || (env_count > 0 && !env_copy)) {
        free(argv_copy);
        free(env_copy);
        set_err(err, err_cap, "out of memory preparing ACP sandbox");
        return -1;
    }
    for (size_t i = 0; i < argc; i++) argv_copy[i] = (char *)argv[i];
    for (size_t i = 0; i < env_count; i++) env_copy[i] = (char *)env_pairs[i];

    struct backmux_start_options opts;
    memset(&opts, 0, sizeof(opts));
    opts.sandbox = true;
    opts.policy = (policy_name && policy_name[0]) ? policy_name : NULL;
    opts.argc = (int)argc;
    opts.argv = argv_copy;
    opts.env = env_copy;
    opts.envc = (int)env_count;
    char *add_specs[BACKMUX_SANDBOX_MAX_MOUNTS];
    int add_specc = 0;
#ifndef __APPLE__
    for (int i = 0; i < ctx->add_dir_count && add_specc < BACKMUX_SANDBOX_MAX_MOUNTS; i++) {
        char res[PATH_MAX];
        if (!ctx->add_dirs || !ctx->add_dirs[i] ||
            backmux_validate_add_dir(ctx->store, ctx->add_dirs[i], res, sizeof(res), err, err_cap) != 0) {
            for (int j = 0; j < add_specc; j++) free(add_specs[j]);
            free(argv_copy);
            free(env_copy);
            return -1;
        }
        size_t len = strlen(res);
        char *spec = malloc(len * 2 + 2);
        if (!spec) {
            for (int j = 0; j < add_specc; j++) free(add_specs[j]);
            free(argv_copy);
            free(env_copy);
            set_err(err, err_cap, "out of memory preparing --add-dir mount");
            return -1;
        }
        snprintf(spec, len * 2 + 2, "%s:%s", res, res);
        add_specs[add_specc++] = spec;
    }
    if (add_specc > 0) {
        opts.sandbox_mounts = add_specs;
        opts.sandbox_mountc = add_specc;
    }
#endif

    struct backmux_sandbox_cfg *sb = NULL;
    char prep_err[512] = {0};
    int prep_rc = backmux_policy_prepare_sandbox(NULL, ctx->store, &opts, ctx->stage_source ? ctx->stage_source : cwd, NULL, &sb,
                                                 prep_err, sizeof(prep_err));
    for (int j = 0; j < add_specc; j++) free(add_specs[j]);
    free(env_copy);
    if (prep_rc != 0 || !sb) {
        free(argv_copy);
        set_err(err, err_cap, prep_err[0] ? prep_err : "sandbox configuration failed");
        return -1;
    }
#ifdef __APPLE__
    for (int i = 0; i < ctx->add_dir_count; i++) {
        char res[PATH_MAX];
        if (!ctx->add_dirs || !ctx->add_dirs[i] ||
            backmux_validate_add_dir(ctx->store, ctx->add_dirs[i], res, sizeof(res), err, err_cap) != 0) {
            free(argv_copy);
            free(sb);
            return -1;
        }
        if (sb->rw_count >= BACKMUX_SANDBOX_MAX_RW) {
            free(argv_copy);
            free(sb);
            set_err(err, err_cap, "too many --add-dir entries for macOS sandbox");
            return -1;
        }
        if (backmux_checked_snprintf(sb->rw_paths[sb->rw_count], sizeof(sb->rw_paths[0]), "%s", res) == 0) {
            sb->rw_count++;
        }
        if (strcmp(ctx->add_dirs[i], res) != 0 && sb->rw_count < BACKMUX_SANDBOX_MAX_RW &&
            backmux_checked_snprintf(sb->rw_paths[sb->rw_count], sizeof(sb->rw_paths[0]), "%s", ctx->add_dirs[i]) == 0) {
            sb->rw_count++;
        }
    }
#endif
    if (!validate_user_mounts(sb, err, err_cap)) {
        free(argv_copy);
        free(sb);
        return -1;
    }

    if (ctx->stage_dir) {
        bool extra = sb->tmpfs_count > 0;
        for (int i = 0; i < sb->mount_count; i++) extra |= !sb->mounts[i].internal;
        if (extra || !sb->enabled || !strcmp(sb->cwd, sb->home) ||
            backmux_checked_snprintf(sb->stage_dir, sizeof(sb->stage_dir), "%s", ctx->stage_dir) != 0 ||
            backmux_checked_snprintf(sb->stage_view, sizeof(sb->stage_view), "%s", cwd) != 0) {
            set_err(err, err_cap, "Cannot stage this sandbox directory.");
            free(argv_copy);
            free(sb);
            return -1;
        }
    }
    maybe_expose_backmux_bin(sb, ctx->backmux_bin);
    /* The model relay runs inside this sandbox and starts the adapter in argv[4]. */
    if (argc >= 5 && !strcmp(argv[1], "_bmux_relay") && ctx->backmux_bin &&
        !strcmp(argv[0], ctx->backmux_bin)) {
        char adapter[BACKMUX_PATH_MAX];
        if (backmux_find_binary_path(argv[4], adapter, sizeof(adapter)) == 0)
            maybe_expose_acp_target(sb, adapter);
        char node[BACKMUX_PATH_MAX], resolved[PATH_MAX];
        if (strstr(argv[4], "/.npm/_npx/") && backmux_find_binary_path("node", node, sizeof(node)) == 0 &&
            realpath(node, resolved))
            maybe_expose_ro_path(sb, resolved, false);
    } else {
        maybe_expose_acp_target(sb, exec_path);
    }
    maybe_expose_mcp_bridge(sb, mcp_bridge_dir);

    char proxy_err[512] = {0};
    if (backmux_sandbox_proxy_start(ctx->store, id, sb, proxy_err, sizeof(proxy_err)) != 0) {
        free(argv_copy);
        free(sb);
        set_err(err, err_cap, proxy_err[0] ? proxy_err : "sandbox network proxy failed to start");
        return -1;
    }

    int in_p[2] = {-1, -1}, out_p[2] = {-1, -1}, err_p[2] = {-1, -1}, hs_p[2] = {-1, -1};
    if (cloexec_pipe(in_p) != 0 || cloexec_pipe(out_p) != 0 ||
        cloexec_pipe(err_p) != 0 || cloexec_pipe(hs_p) != 0) {
        int saved = errno;
        close_pair(in_p);
        close_pair(out_p);
        close_pair(err_p);
        close_pair(hs_p);
        if (sb->life_fd >= 0) { close(sb->life_fd); sb->life_fd = -1; }
        free(argv_copy);
        free(sb);
        if (err && err_cap) snprintf(err, err_cap, "pipe failed: %s", strerror(saved));
        return -1;
    }

    pid_t parent_pid = getpid();
    backmux_fork_lock();
    pid_t pid = fork();
    if (pid != 0) backmux_fork_unlock();
    if (pid < 0) {
        int saved = errno;
        close_pair(in_p);
        close_pair(out_p);
        close_pair(err_p);
        close_pair(hs_p);
        if (sb->life_fd >= 0) { close(sb->life_fd); sb->life_fd = -1; }
        free(argv_copy);
        free(sb);
        if (err && err_cap) snprintf(err, err_cap, "fork failed: %s", strerror(saved));
        return -1;
    }

    if (pid == 0) {
        backmux_fork_reset_child();
        signal(SIGPIPE, SIG_DFL);
#ifdef __linux__
        /* Block SIGUSR2 and SIGTERM before PR_SET_PDEATHSIG until
         * sandbox_linux_pid_exec installs handlers and forks PID 1, so parent
         * death in that window never kills the supervisor before cleanup. */
        sigset_t block_set;
        sigemptyset(&block_set);
        sigaddset(&block_set, SIGUSR2);
        sigaddset(&block_set, SIGTERM);
        (void)sigprocmask(SIG_BLOCK, &block_set, NULL);
        sb->signal_supervisor = true;
        (void)prctl(PR_SET_PDEATHSIG, SIGUSR2);
        if (getppid() != parent_pid) _exit(1);
#else
        (void)parent_pid;
#ifdef __APPLE__
        if (ctx->new_pgrp) (void)setpgid(0, 0);
#endif
#endif
        close(in_p[1]);
        close(out_p[0]);
        close(err_p[0]);
        close(hs_p[0]);
        if (dup2(in_p[0], STDIN_FILENO) < 0 || dup2(out_p[1], STDOUT_FILENO) < 0 ||
            dup2(err_p[1], STDERR_FILENO) < 0) {
            backmux_write_exec_handshake_msg(hs_p[1], errno ? errno : EIO, "dup2 failed");
            _exit(127);
        }
        if (in_p[0] > STDERR_FILENO) close(in_p[0]);
        if (out_p[1] > STDERR_FILENO) close(out_p[1]);
        if (err_p[1] > STDERR_FILENO) close(err_p[1]);
        if (sb->life_fd >= 0) { close(sb->life_fd); sb->life_fd = -1; }
        if (cwd && cwd[0] && chdir(cwd) != 0) {
            backmux_write_exec_handshake_msg(hs_p[1], errno ? errno : EIO, "chdir failed");
            _exit(127);
        }
        apply_child_env_pairs(env_pairs, env_count);
        char sb_err[512] = {0};
        (void)backmux_sandbox_exec(sb, hs_p[1], exec_path, argv_copy, sb_err, sizeof(sb_err));
        int e = errno ? errno : EPERM;
        backmux_write_exec_handshake_msg(hs_p[1], e, sb_err);
        _exit(127);
    }

    free(argv_copy);

    close(in_p[0]);
    close(out_p[1]);
    close(err_p[1]);
    close(hs_p[1]);

    int child_errno = 0;
    char child_msg[512] = {0};
    int hs_rc = backmux_read_exec_handshake_msg(hs_p[0], &child_errno, child_msg, sizeof(child_msg));
    close(hs_p[0]);

    if (hs_rc != 0) {
        int st = 0;
        while (waitpid(pid, &st, 0) < 0 && errno == EINTR) continue;
        close(in_p[1]);
        close(out_p[0]);
        close(err_p[0]);
        if (sb->life_fd >= 0) { close(sb->life_fd); sb->life_fd = -1; }
        free(sb);
        if (child_msg[0]) {
            set_err(err, err_cap, child_msg);
        } else {
            set_err(err, err_cap, child_errno ? strerror(child_errno) : "sandbox failed to start");
        }
        return is_kernel_sandbox_unavailable(child_errno, child_msg) ? 1 : -1;
    }

    out->pid = (int)pid;
    out->stdin_fd = in_p[1];
    out->stdout_fd = out_p[0];
    out->stderr_fd = err_p[0];
    out->life_fd = sb->life_fd;
    free(sb);
    return 0;
}

int backmux_acp_sandbox_spawn(void *vctx,
                              const char *id,
                              const char *cwd,
                              const char *policy_name,
                              const char *mcp_bridge_dir,
                              const char *const *argv,
                              size_t argc,
                              const char *const *env_pairs,
                              size_t env_count,
                              bm_acp_sandbox_child_t *out,
                              char *err,
                              size_t err_cap) {
    /* History probes can outlive a UI or MCP call. Build their context here
     * so a worker never borrows the original caller's stack. */
    struct backmux_store store = {0};
    struct backmux_acp_sandbox_ctx probe = {.store = &store, .new_pgrp = true};
    char home_buf[BACKMUX_PATH_MAX], self[BACKMUX_PATH_MAX];
    if (!vctx) {
        const char *home = backmux_home_dir(home_buf, sizeof(home_buf));
        if (!home || backmux_init_user_store_from_home(home, &store) != 0 ||
            backmux_resolve_self_executable_path("backmux", self, sizeof(self)) != 0)
            return -1;
        probe.backmux_bin = self;
        vctx = &probe;
    }
    return remote_acp_sandbox_spawn(vctx, id, cwd, policy_name, mcp_bridge_dir,
                                    argv, argc, env_pairs, env_count, out, err, err_cap);
}

/* Remove the store-backed MCP bridge directory `<store>/console/<id>.mcp`
 * (and `mcp.sock` inside it) plus `<id>.acp.sock` and `<id>.acp.lock` for
 * broker `id`. Safe against symlinks and other users' files. */
void backmux_cleanup_mcp_bridge_dir(const struct backmux_store *store, const char *id) {
    if (!store || !store->console_dir[0] || !id || !id[0]) return;
    char dir_path[BACKMUX_PATH_MAX], sock_path[BACKMUX_PATH_MAX];
    if (backmux_checked_snprintf(sock_path, sizeof(sock_path), "%s/%s.acp.sock", store->console_dir, id) == 0)
        (void)unlink(sock_path);
    if (backmux_checked_snprintf(sock_path, sizeof(sock_path), "%s/%s.acp.lock", store->console_dir, id) == 0)
        (void)unlink(sock_path);
    if (backmux_checked_snprintf(dir_path, sizeof(dir_path), "%s/%s.mcp", store->console_dir, id) != 0) return;
    struct stat st;
    if (lstat(dir_path, &st) != 0 || !S_ISDIR(st.st_mode) || st.st_uid != geteuid()) return;
    if (backmux_checked_snprintf(sock_path, sizeof(sock_path), "%s/mcp.sock", dir_path) == 0)
        (void)unlink(sock_path);
    (void)rmdir(dir_path);
}
