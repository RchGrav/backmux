/* runtime/remote_acp_serve.c - durable headless ACP broker server (`acp _serve`,
 * `acp --serve` server record launch, and stdio broker fallback). */
#include "backmux/config.h"
#include "backmux/app.h"
#include "backmux/console.h"
#include "backmux/types.h"
#include "backmux/core.h"
#include "backmux/store.h"
#include "backmux/platform.h"
#include "backmux/remote.h"
#include "backmux/runtime.h"
#include "backmux/runtime_internal.h"
#include "backmux/sandbox.h"
#include "remote_internal.h"
#include "backmux_core.h"

#include <sys/stat.h>
#ifdef __linux__
#include <sys/sendfile.h>

/* A harness starts the MCP server itself. /proc/self/exe there would be
 * the harness. Give it a private, named copy only for an unlinked broker. */
static int broker_helper(char *dir, char *bin, size_t size) {
    if (!mkdtemp(dir)) return -1;
    if (backmux_checked_snprintf(bin, size, "%s/backmux", dir) != 0) goto fail_dir;
    struct stat st;
    int src = backmux_get_self_exe_fd(&st);
    if (src < 0) {
        errno = backmux_get_self_exe_errno();
        goto fail_dir;
    }
    int dst = open(bin, O_CREAT | O_EXCL | O_WRONLY | O_CLOEXEC, 0500);
    if (dst < 0) goto fail_dir;
    off_t off = 0;
    while (off < st.st_size) {
        ssize_t n = sendfile(dst, src, &off, (size_t)(st.st_size - off));
        if (n < 0 && errno == EINTR) continue;
        if (n <= 0) {
            int err = n == 0 ? EIO : errno;
            close(dst);
            errno = err;
            goto fail_file;
        }
    }
    if (close(dst) == 0) return 0;
fail_file:
    (void)unlink(bin);
fail_dir:
    (void)rmdir(dir);
    return -1;
}
#endif

#define NO_SOCKETS_NOTE "backmux: sockets are unavailable; this agent runs without sharing or replay\n"

static bool add_dir_path_under(const char *path, const char *root) {
    if (!path || !root || !root[0]) return false;
    size_t rlen = strlen(root);
    while (rlen > 1 && root[rlen - 1] == '/') rlen--;
    if (strncmp(path, root, rlen) != 0) return false;
    return path[rlen] == '\0' || path[rlen] == '/';
}

static bool resolve_nearest_ancestor(const char *path, char *out, size_t cap) {
    char cur[BACKMUX_PATH_MAX];
    if (!path || path[0] != '/' || backmux_checked_snprintf(cur, sizeof(cur), "%s", path) != 0) return false;
    char tail[BACKMUX_PATH_MAX] = "";
    for (;;) {
        char res[PATH_MAX];
        if (realpath(cur, res) != NULL) {
            if (!tail[0]) return backmux_checked_snprintf(out, cap, "%s", res) == 0;
            return backmux_checked_snprintf(out, cap, "%s/%s", res, tail) == 0;
        }
        char *sl = strrchr(cur, '/');
        if (!sl || sl == cur) return false;
        char next_tail[BACKMUX_PATH_MAX];
        if (tail[0]) {
            if (backmux_checked_snprintf(next_tail, sizeof(next_tail), "%s/%s", sl + 1, tail) != 0) return false;
        } else {
            if (backmux_checked_snprintf(next_tail, sizeof(next_tail), "%s", sl + 1) != 0) return false;
        }
        snprintf(tail, sizeof(tail), "%s", next_tail);
        *sl = '\0';
    }
}

int backmux_validate_add_dir(const struct backmux_store *store,
                             const char *dir,
                             char *resolved_out,
                             size_t out_cap,
                             char *err,
                             size_t err_cap) {
    if (!dir || !dir[0]) {
        if (err && err_cap) snprintf(err, err_cap, "--add-dir requires a non-empty directory path");
        return -1;
    }
    struct stat st;
    if (stat(dir, &st) != 0) {
        if (err && err_cap) snprintf(err, err_cap, "--add-dir path '%s': %s", dir, strerror(errno));
        return -1;
    }
    if (!S_ISDIR(st.st_mode)) {
        if (err && err_cap) snprintf(err, err_cap, "--add-dir path '%s' is not a directory", dir);
        return -1;
    }
    char res[PATH_MAX];
    if (!realpath(dir, res)) {
        if (err && err_cap) snprintf(err, err_cap, "--add-dir path '%s': %s", dir, strerror(errno));
        return -1;
    }
    if (strcmp(res, "/") == 0) {
        if (err && err_cap) snprintf(err, err_cap, "--add-dir refuses root directory '/'");
        return -1;
    }
    char home_buf[BACKMUX_PATH_MAX] = "";
    if (backmux_resolve_env_or_passwd_home(home_buf, sizeof(home_buf)) == 0 && home_buf[0] == '/') {
        char home_res[PATH_MAX];
        const char *h = realpath(home_buf, home_res) ? home_res : home_buf;
        if (add_dir_path_under(h, res) || add_dir_path_under(home_buf, res)) {
            if (err && err_cap) snprintf(err, err_cap, "--add-dir refuses the home directory or any ancestor of it");
            return -1;
        }
    }
    char hidden[BACKMUX_SANDBOX_MAX_HIDDEN][BACKMUX_PATH_MAX];
    int nhidden = backmux_sandbox_collect_hidden_paths(store, home_buf, hidden, BACKMUX_SANDBOX_MAX_HIDDEN);
    for (int i = 0; i < nhidden; i++) {
        char hres[BACKMUX_PATH_MAX];
        const char *hp = resolve_nearest_ancestor(hidden[i], hres, sizeof(hres)) ? hres : hidden[i];
        if (add_dir_path_under(res, hp) || add_dir_path_under(res, hidden[i]) ||
            add_dir_path_under(hp, res) || add_dir_path_under(hidden[i], res)) {
            if (err && err_cap) snprintf(err, err_cap, "--add-dir refuses protected Backmux path '%s' or its ancestors", hidden[i]);
            return -1;
        }
    }
    if (resolved_out && out_cap > 0 && backmux_checked_snprintf(resolved_out, out_cap, "%s", res) != 0) {
        if (err && err_cap) snprintf(err, err_cap, "--add-dir path is too long");
        return -1;
    }
    return 0;
}

int remote_acp_run_broker(const struct backmux_store *store, const char *host, const char *cwd,
                          const char *agent, const char *session_id, const char *role, bool use_vault, int argc, char **argv) {
    if (backmux_console_fallback_selected()) fputs(NO_SOCKETS_NOTE, stderr);
    char self[BACKMUX_PATH_MAX] = "";
    const char *bin = NULL;
    if (!host && backmux_resolve_self_executable_path("backmux", self, sizeof(self)) == 0 && self[0] == '/')
        bin = self;
    char vault_path[BACKMUX_PATH_MAX] = "";
    if (store && store->base[0]) {
        char vp[BACKMUX_PATH_MAX];
        if (backmux_checked_snprintf(vp, sizeof(vp), "%s/vault", store->base) == 0 &&
            (use_vault || backmux_path_exists(vp)))
            snprintf(vault_path, sizeof(vault_path), "%s", vp);
    }
    bm_acp_broker_cfg_t cfg = {
        .backmux_bin = bin,
        .backmux_session_id = session_id ? session_id : getenv("BACKMUX_ID"),
        .host = host,
        .cwd = cwd,
        .harness = agent,
        .role = role,
        .vault_path = vault_path[0] ? vault_path : NULL,
        .command = argc > 0 ? (const char *const *)argv : NULL,
        .command_argc = argc > 0 ? (size_t)argc : 0,
    };
    char err[512] = {0};
    int exit_code = 0;
    int rc = bm_acp_run_broker(&cfg, &exit_code, err, sizeof(err));
    if (rc != BM_OK) {
        fprintf(stderr, "backmux: %s\n", err[0] ? err : "ACP broker failed");
        return exit_code ? exit_code : 1;
    }
    return exit_code;
}

int remote_acp_serve(const struct backmux_store *store, int argc, char **argv) {
    const char *id = NULL, *host = NULL, *cwd = NULL, *agent = NULL, *policy = NULL, *role = NULL;
    const char *system_prompt = NULL;
    const char *add_dirs[BACKMUX_SANDBOX_MAX_MOUNTS];
    int add_dir_count = 0;
    const char *refs[ACP_MAX_SECRET_REFS];
    int ref_count = 0;
    bool use_vault = false;
    bool stage = false;
    int sandbox_mode = -1;
    int at = 0;
    for (; at < argc && argv[at][0] == '-'; at++) {
        if (!strcmp(argv[at], "--")) {
            at++;
            break;
        }
        if (!strcmp(argv[at], "--system-prompt")) {
            if (system_prompt || at + 1 >= argc || !*argv[at + 1]) {
                fputs("Provide one nonempty --system-prompt value.\n", stderr);
                return BACKMUX_EXIT_USAGE;
            }
            system_prompt = argv[++at];
            continue;
        }
        if (!strcmp(argv[at], "--secret")) {
            if (++at == argc || !strchr(argv[at], '=') || ref_count == ACP_MAX_SECRET_REFS) {
                fputs("Use up to 64 --secret ENV=NAME mappings.\n", stderr);
                return BACKMUX_EXIT_USAGE;
            }
            refs[ref_count++] = argv[at];
            continue;
        }
        if (!strcmp(argv[at], "--vault")) {
            use_vault = true;
            continue;
        }
        if (!strcmp(argv[at], "--stage")) { stage = true; continue; }
        if (!strcmp(argv[at], "--sandbox")) {
            sandbox_mode = 1;
            continue;
        }
        if (!strcmp(argv[at], "--no-sandbox")) {
            sandbox_mode = 0;
            continue;
        }
        if (!strncmp(argv[at], "--policy=", 9)) {
            policy = argv[at] + 9;
            if (!policy[0]) {
                fprintf(stderr, "backmux: error: --policy requires a non-empty policy name\n");
                return BACKMUX_EXIT_USAGE;
            }
            continue;
        }
        if (!strncmp(argv[at], "--role=", 7)) {
            role = argv[at] + 7;
            if (strcmp(role, "operator") != 0) {
                fprintf(stderr, "backmux: error: unknown role '%s' (supported: operator)\n", role);
                return BACKMUX_EXIT_USAGE;
            }
            continue;
        }
        if (!strcmp(argv[at], "--role") && at + 1 >= argc) {
            fprintf(stderr, "backmux: error: --role requires a value (supported: operator)\n");
            return BACKMUX_EXIT_USAGE;
        }
        if (!strcmp(argv[at], "--add-dir") && at + 1 < argc) {
            if (add_dir_count >= BACKMUX_SANDBOX_MAX_MOUNTS) {
                fprintf(stderr, "backmux: error: too many --add-dir entries\n");
                return BACKMUX_EXIT_USAGE;
            }
            add_dirs[add_dir_count++] = argv[++at];
            continue;
        }
        if (!strncmp(argv[at], "--add-dir=", 10)) {
            if (add_dir_count >= BACKMUX_SANDBOX_MAX_MOUNTS) {
                fprintf(stderr, "backmux: error: too many --add-dir entries\n");
                return BACKMUX_EXIT_USAGE;
            }
            add_dirs[add_dir_count++] = argv[at] + 10;
            continue;
        }
        if ((!strcmp(argv[at], "--id") || !strcmp(argv[at], "--host") ||
             !strcmp(argv[at], "--cwd") || !strcmp(argv[at], "--agent") ||
             !strcmp(argv[at], "--policy") || !strcmp(argv[at], "--role")) &&
            at + 1 < argc) {
            const char *flag = argv[at++];
            if (!strcmp(flag, "--id")) id = argv[at];
            else if (!strcmp(flag, "--host")) host = argv[at];
            else if (!strcmp(flag, "--cwd")) cwd = argv[at];
            else if (!strcmp(flag, "--role")) {
                role = argv[at];
                if (strcmp(role, "operator") != 0) {
                    fprintf(stderr, "backmux: error: unknown role '%s' (supported: operator)\n", role);
                    return BACKMUX_EXIT_USAGE;
                }
            } else if (!strcmp(flag, "--policy")) {
                policy = argv[at];
                if (!policy[0]) {
                    fprintf(stderr, "backmux: error: --policy requires a non-empty policy name\n");
                    return BACKMUX_EXIT_USAGE;
                }
            }
            else agent = argv[at];
        } else {
            fprintf(stderr, "backmux: error: unknown flag '%s' for acp _serve\n", argv[at]);
            return BACKMUX_EXIT_USAGE;
        }
    }
    if (stage && (host || !cwd || *cwd != '/' || sandbox_mode != 1 || add_dir_count))
        return BACKMUX_EXIT_USAGE;
    if (!id || !*id) id = getenv("BACKMUX_ID");
    if (!id || !*id || !store || !store->base[0]) {
        fprintf(stderr, "backmux: error: acp _serve requires --id (or BACKMUX_ID) and a valid store\n");
        return BACKMUX_EXIT_USAGE;
    }
    if (!agent && at >= argc) {
        fprintf(stderr, "backmux: error: acp _serve requires --agent <harness> or a command\n");
        return BACKMUX_EXIT_USAGE;
    }
    if (backmux_console_fallback_selected()) {
        if (system_prompt || ref_count || policy || sandbox_mode == 1) {
            fputs("backmux: error: --system-prompt, --secret, --policy and --sandbox are not supported for ACP brokers when Unix sockets are unavailable\n",
                  stderr);
            return 1;
        }
        /* no socket: the agent runs on this process's standard streams */
        return remote_acp_run_broker(store, host, cwd, agent, id, role, use_vault, argc - at, argv + at);
    }
    (void)signal(SIGPIPE, SIG_IGN); /* a client that goes away is a failed write, not the broker's end */
    char self[BACKMUX_PATH_MAX] = "backmux";
#ifdef __linux__
    char helper[] = "/tmp/backmux-acp.XXXXXX";
    bool private_bin = !host && !backmux_self_exe_unchanged();
    if (private_bin) {
        if (broker_helper(helper, self, sizeof(self)) != 0) {
            fprintf(stderr, "backmux: cannot prepare the agent helper: %s\n", strerror(errno));
            return 1;
        }
    } else {
        (void)backmux_resolve_self_executable_path("backmux", self, sizeof(self));
    }
#elif defined(__APPLE__)
    if (!host && sandbox_mode != 0 && store->base[0]) {
        if (backmux_sandbox_get_private_self_bin(store->base, self, sizeof(self), NULL, 0) != 0) {
            return 1;
        }
    } else {
        (void)backmux_resolve_self_executable_path("backmux", self, sizeof(self));
    }
#else
    (void)backmux_resolve_self_executable_path("backmux", self, sizeof(self));
#endif
    char vault_path[BACKMUX_PATH_MAX] = "";
    char vp[BACKMUX_PATH_MAX];
    if (backmux_checked_snprintf(vp, sizeof(vp), "%s/vault", store->base) == 0 &&
        (use_vault || backmux_path_exists(vp)))
        snprintf(vault_path, sizeof(vault_path), "%s", vp);

    struct backmux_acp_sandbox_ctx sb_ctx = {
        .store = store,
        .backmux_bin = self,
        .new_pgrp = false,
        .add_dirs = add_dir_count > 0 ? add_dirs : NULL,
        .add_dir_count = add_dir_count,
    };
    bm_acp_serve_cfg_t cfg = {
        .id = id,
        .store_dir = store->base,
        .backmux_bin = host ? NULL : self,
        .host = host,
        .cwd = cwd,
        .harness = agent,
        .role = role,
        .vault_path = vault_path[0] ? vault_path : NULL,
        .policy = policy,
        .sandbox_mode = sandbox_mode,
        .sandbox_spawn = remote_acp_sandbox_spawn,
        .sandbox_ctx = &sb_ctx,
        .system_prompt = system_prompt,
        .refs = refs,
        .ref_count = (size_t)ref_count,
        .command = (argc - at) > 0 ? (const char *const *)(argv + at) : NULL,
        .command_argc = (argc - at) > 0 ? (size_t)(argc - at) : 0,
    };
    char err[512] = {0};
    int exit_code = 0;
    char dir[BACKMUX_PATH_MAX] = "", source[PATH_MAX];
#ifdef __APPLE__
    char clone[BACKMUX_PATH_MAX];
#endif
    struct bm_stage_lease *lease = NULL;
    int rc = -1;
    if (stage && !backmux_validate_add_dir(store, cwd, source, sizeof(source), NULL, 0)) {
        lease = bm_stage_open(store->base, id, source, dir, sizeof(dir));
        sb_ctx.stage_source = source;
        sb_ctx.stage_dir = dir;
#ifdef __APPLE__
        if (backmux_checked_snprintf(clone, sizeof(clone), "%s/view", dir) != 0) {
            bm_stage_close(lease);
            lease = NULL;
        }
        cfg.cwd = clone;
#else
        cfg.cwd = source;
#endif
    }
    if (!stage || lease) rc = bm_acp_serve(&cfg, &exit_code, err, sizeof(err));
    bm_stage_close(lease);
#ifdef __linux__
    if (private_bin) {
        (void)unlink(self);
        (void)rmdir(helper);
    }
#endif
    if (rc != BM_OK) {
        fprintf(stderr, "backmux: %s\n", err[0] ? err : "ACP broker server failed");
        return exit_code > 0 ? exit_code : 1;
    }
    if (exit_code < 0) {
        fprintf(stderr, "backmux: warning: ACP agent exit status unknown\n");
        (void)backmux_mark_run_finished(store, id, BACKMUX_STATUS_LOST, getpid());
        return 255;
    }
    return exit_code;
}

/* Only the durable broker needs an executable command. The CLI and worker
 * pass its saved recipe to the native server launcher directly. */
int backmux_prepare_broker(const struct backmux_invocation *inv, const struct backmux_store *store,
                           const struct bm_broker_request *q, backmux_broker_start start, void *context) {
    const char *host = q->host, *cwd = q->cwd, *policy = q->policy;
    int sandbox_mode = q->sandbox_mode, add_dir_count = q->dir_count;
    if (add_dir_count > BACKMUX_SANDBOX_MAX_MOUNTS || q->ref_count > ACP_MAX_SECRET_REFS ||
        (!q->agent && !q->argc)) return BACKMUX_EXIT_USAGE;
    char stage_root[PATH_MAX];
    if (q->stage) {
        if (host || !cwd || *cwd != '/' || sandbox_mode == 0 || add_dir_count) {
            fputs("Staging requires a local sandbox and one absolute --cwd directory.\n", stderr);
            return BACKMUX_EXIT_USAGE;
        }
        if (!store || backmux_validate_add_dir(store, cwd, stage_root, sizeof(stage_root), NULL, 0)) {
            fputs("Choose an existing project outside the protected Backmux directories.\n", stderr);
            return BACKMUX_EXIT_USAGE;
        }
        if (!bm_stage_validate(store->base, stage_root)) return BACKMUX_EXIT_USAGE;
        cwd = stage_root;
        sandbox_mode = 1;
    }
    if (host && sandbox_mode == 1) {
        fprintf(stderr, "backmux: error: --sandbox cannot be combined with --host yet\n");
        return BACKMUX_EXIT_USAGE;
    }
    if (!host && !policy && sandbox_mode != 0) policy = "default";
    if (host && cwd && cwd[0] != '/') {
        fprintf(stderr, "backmux: error: --cwd needs an absolute path, as ACP does\n");
        return BACKMUX_EXIT_USAGE;
    }
    if (backmux_console_fallback_selected()) {
        fputs("backmux: error: sockets are unavailable, so no ACP broker can start\n", stderr);
        return 1;
    }
    char resolved_dirs[BACKMUX_SANDBOX_MAX_MOUNTS][PATH_MAX];
    for (int i = 0; i < add_dir_count; i++) {
        char derr[256] = {0};
        if (backmux_validate_add_dir(store, q->dirs[i], resolved_dirs[i], sizeof(resolved_dirs[i]), derr, sizeof(derr)) != 0) {
            fprintf(stderr, "backmux: error: %s\n", derr[0] ? derr : "invalid --add-dir path");
            return BACKMUX_EXIT_USAGE;
        }
    }
    bool want_sandbox = false;
    char home_buf[BACKMUX_PATH_MAX] = "";
    const char *home = backmux_resolve_env_or_passwd_home(home_buf, sizeof(home_buf)) == 0 ? home_buf : "";
    bm_policy_t *pol = NULL;
    if (policy) {
        if (!policy[0]) {
            fprintf(stderr, "backmux: error: --policy requires a non-empty policy name\n");
            return BACKMUX_EXIT_USAGE;
        }
        char perr[256] = {0};
        if (bm_policy_load(home, policy, &pol, perr, sizeof(perr)) != BM_OK) {
            fprintf(stderr, "backmux: error: %s\n", perr[0] ? perr : "failed to load policy");
            return BACKMUX_EXIT_USAGE;
        }
        if (host && host[0] && pol->sandbox == 1 && sandbox_mode != 0) {
            bm_policy_free(pol);
            fprintf(stderr, "backmux: error: policy '%s' requires --sandbox, which cannot be combined with --host yet\n",
                    policy);
            return BACKMUX_EXIT_USAGE;
        }
    }
    want_sandbox = bm_policy_wants_local_sandbox(host && host[0] ? 1 : 0, sandbox_mode, pol) != 0;
    if (pol) bm_policy_free(pol);
    if (store && want_sandbox) {
        bool is_root = (geteuid() == 0);
#ifdef BACKMUX_TESTING
        const char *fake_root = getenv("BACKMUX_TEST_FAKE_ROOT");
        if (fake_root && fake_root[0] && strcmp(fake_root, "0") != 0) is_root = true;
#endif
        if (is_root) {
            fprintf(stderr, "backmux: error: running as root; sandboxing refuses root\n");
            return 1;
        }
        char *mount_specs[BACKMUX_SANDBOX_MAX_MOUNTS];
        int mount_spec_count = 0;
#ifndef __APPLE__
        for (int i = 0; i < add_dir_count; i++) {
            size_t len = strlen(resolved_dirs[i]);
            char *spec = malloc(len * 2 + 2);
            if (!spec) {
                for (int j = 0; j < mount_spec_count; j++) free(mount_specs[j]);
                return 1;
            }
            snprintf(spec, len * 2 + 2, "%s:%s", resolved_dirs[i], resolved_dirs[i]);
            mount_specs[mount_spec_count++] = spec;
        }
#endif
        struct backmux_start_options vopts;
        memset(&vopts, 0, sizeof(vopts));
        vopts.sandbox = true;
        vopts.policy = policy;
        vopts.sandbox_mounts = mount_spec_count > 0 ? mount_specs : NULL;
        vopts.sandbox_mountc = mount_spec_count;
        vopts.argc = q->argc;
        vopts.argv = q->argv;
        char cwd_buf[BACKMUX_PATH_MAX] = "";
        const char *eff_cwd = cwd;
        if (!eff_cwd || !eff_cwd[0]) eff_cwd = getcwd(cwd_buf, sizeof(cwd_buf));
        struct backmux_sandbox_cfg *sb = NULL;
        int vrc = backmux_policy_prepare_sandbox(NULL, store, &vopts, eff_cwd, NULL, &sb, NULL, 0);
        for (int j = 0; j < mount_spec_count; j++) free(mount_specs[j]);
        if (vrc != 0 || !sb) {
            free(sb);
            return vrc ? vrc : 1;
        }
        for (int i = 0; i < sb->mount_count; i++) {
            struct stat st;
            if (q->stage && !sb->mounts[i].internal) {
                fputs("The staging policy cannot include additional volumes.\n", stderr);
                free(sb);
                return BACKMUX_EXIT_USAGE;
            }
            if (stat(sb->mounts[i].host, &st) != 0) {
                fprintf(stderr, "backmux: error: sandbox volume host path '%s': %s\n",
                        sb->mounts[i].host, strerror(errno));
                free(sb);
                return BACKMUX_EXIT_USAGE;
            }
        }
        char uerr[512] = {0};
        if (backmux_sandbox_probe_userns(sb, uerr, sizeof(uerr)) != 0) {
            fprintf(stderr, "backmux: error: %s\n", uerr[0] ? uerr : "sandbox setup unavailable");
            free(sb);
            return 1;
        }
        free(sb);
    }
#ifndef __linux__
    if (!backmux_self_exe_unchanged()) {
        fputs("backmux: error: the backmux binary changed since this process started; restart it\n", stderr);
        return 1;
    }
#endif
    char self[BACKMUX_PATH_MAX];
    const char **args = calloc((size_t)q->argc + (size_t)(add_dir_count + q->ref_count) * 2 + 30, sizeof(*args));
    if (!args || backmux_resolve_self_executable_path("backmux", self, sizeof(self)) != 0) {
        fputs("backmux: error: cannot find the backmux executable\n", stderr);
        free(args);
        return 1;
    }
    int n = 0;
    args[n++] = self, args[n++] = "acp", args[n++] = "_serve";
    if (q->agent) args[n++] = "--agent", args[n++] = q->agent;
    if (host) args[n++] = "--host", args[n++] = host;
    if (cwd) args[n++] = "--cwd", args[n++] = cwd;
    if (policy) args[n++] = "--policy", args[n++] = policy;
    if (q->system_prompt) args[n++] = "--system-prompt", args[n++] = q->system_prompt;
    if (q->role) args[n++] = "--role", args[n++] = q->role;
    if (sandbox_mode == 1) args[n++] = "--sandbox";
    else if (sandbox_mode == 0) args[n++] = "--no-sandbox";
    if (q->stage) args[n++] = "--stage";
    if (q->vault) args[n++] = "--vault";
    for (int i = 0; i < q->ref_count; i++) args[n++] = "--secret", args[n++] = q->refs[i];
    for (int i = 0; i < add_dir_count; i++) args[n++] = "--add-dir", args[n++] = resolved_dirs[i];
    if (q->argc > 0) args[n++] = "--";
    for (int i = 0; i < q->argc; i++) args[n++] = q->argv[i];
    args[n] = NULL;
    int rc = start(inv, q, n, (char **)args, context);
    free(args);
    return rc;
}
