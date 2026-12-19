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
#include "remote_internal.h"
#include "backmux_ffi.h"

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
#define MAX_PROTECTED_PATHS 8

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

static void append_protected_path(char out[][BACKMUX_PATH_MAX], int *count, int cap, const char *path) {
    if (!out || !count || !path || !path[0] || *count >= cap) return;
    for (int i = 0; i < *count; i++) {
        if (strcmp(out[i], path) == 0) return;
    }
    if (backmux_checked_snprintf(out[*count], BACKMUX_PATH_MAX, "%s", path) == 0) {
        (*count)++;
    }
}

static int collect_protected_paths(const struct backmux_store *store, const char *home,
                                   char out[][BACKMUX_PATH_MAX], int cap) {
    int count = 0;
    if (store && store->base[0]) {
        append_protected_path(out, &count, cap, store->base);
        char vault_path[BACKMUX_PATH_MAX];
        if (backmux_checked_snprintf(vault_path, sizeof(vault_path), "%s/vault", store->base) == 0) {
            append_protected_path(out, &count, cap, vault_path);
        }
    }
    if (home && home[0] == '/') {
        char cfg_dir[BACKMUX_PATH_MAX];
        if (backmux_checked_snprintf(cfg_dir, sizeof(cfg_dir), "%s/.config/%s", home, BACKMUX_DIR_NAME) == 0) {
            append_protected_path(out, &count, cap, cfg_dir);
        }
        char state_dir[BACKMUX_PATH_MAX];
        if (backmux_checked_snprintf(state_dir, sizeof(state_dir), "%s/.local/state/%s", home, BACKMUX_DIR_NAME) == 0) {
            append_protected_path(out, &count, cap, state_dir);
        }
    }
    const char *xdg_cfg = getenv("XDG_CONFIG_HOME");
    if (xdg_cfg && xdg_cfg[0] == '/') {
        char dir[BACKMUX_PATH_MAX];
        if (backmux_checked_snprintf(dir, sizeof(dir), "%s/%s", xdg_cfg, BACKMUX_DIR_NAME) == 0) {
            append_protected_path(out, &count, cap, dir);
        }
    }
    const char *xdg_state = getenv("XDG_STATE_HOME");
    if (xdg_state && xdg_state[0] == '/') {
        char dir[BACKMUX_PATH_MAX];
        if (backmux_checked_snprintf(dir, sizeof(dir), "%s/%s", xdg_state, BACKMUX_DIR_NAME) == 0) {
            append_protected_path(out, &count, cap, dir);
        }
    }
    return count;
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
    char protected_paths[MAX_PROTECTED_PATHS][BACKMUX_PATH_MAX];
    int nprotected = collect_protected_paths(store, home_buf, protected_paths, MAX_PROTECTED_PATHS);
    for (int i = 0; i < nprotected; i++) {
        char hres[BACKMUX_PATH_MAX];
        const char *hp = resolve_nearest_ancestor(protected_paths[i], hres, sizeof(hres)) ? hres : protected_paths[i];
        if (add_dir_path_under(res, hp) || add_dir_path_under(res, protected_paths[i]) ||
            add_dir_path_under(hp, res) || add_dir_path_under(protected_paths[i], res)) {
            if (err && err_cap) snprintf(err, err_cap, "--add-dir refuses protected Backmux path '%s' or its ancestors", protected_paths[i]);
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

/* A native provider selection is validated against the installed adapter in
 * provider_setup.rs. Other mappings require an agent caller, including when
 * replaying a saved broker. Ignore flags in the harness command itself. */
bool backmux_broker_maps_credentials(int argc, char *const *argv) {
    if (!backmux_argv_is_acp_broker(argc, argv)) return false;
    bool maps = false;
    for (int i = 3; i < argc; i++) {
        if (!strcmp(argv[i], "--"))
            return maps && !(i + 3 == argc && !strcmp(argv[i + 1], "@backmux-key"));
        if (!strcmp(argv[i], "--vault") || !strncmp(argv[i], "--add-dir=", 10) ||
            !strncmp(argv[i], "--policy=", 9) || !strncmp(argv[i], "--role=", 7)) continue;
        if (!strcmp(argv[i], "--secret")) maps = true;
        i++; /* remaining broker flags each take a value */
    }
    return maps;
}

/* exec precedes publication. Watch before checking the recipe so a fast
 * broker cannot miss its own launch. A bare invocation of _serve has no
 * matching launch and must never resolve caller-supplied mappings. */
static bool broker_launch_matches(const struct backmux_store *store, const char *id, int argc, char **argv) {
    if (!backmux_valid_id(id)) return false;
    int64_t until = backmux_monotonic_ms() + 3000;
    struct backmux_record_watch watch;
    backmux_record_watch_init(&watch, store->record_dir);
    backmux_record_watch_arm(&watch, 0);
    bool match = false;
    for (;;) {
        struct backmux_run_record r;
        char path[BACKMUX_PATH_MAX];
        if (!backmux_load_record_by_id(store->record_dir, id, &r, path, sizeof(path))) {
            bool ours = r.pid == getpid();
            match = ours && backmux_broker_maps_credentials(r.recipe.argc, r.recipe.argv);
            /* The CLI consumes the separator before dispatching acp. */
            int arg = 0;
            bool separated = false;
            for (int i = 3; match && i < r.recipe.argc; i++) {
                if (!separated && !strcmp(r.recipe.argv[i], "--")) {
                    separated = true;
                    continue;
                }
                match = arg < argc && !strcmp(argv[arg++], r.recipe.argv[i]);
            }
            match = match && arg == argc;
            backmux_free_run_record(&r);
            if (ours) break;
        }
        int64_t left = until - backmux_monotonic_ms();
        if (left <= 0 || !watch.w.watching_path || !backmux_record_watch_wait(&watch, left)) break;
    }
    backmux_record_watch_close(&watch);
    return match;
}

int remote_acp_serve(const struct backmux_store *store, int argc, char **argv) {
    const char *id = NULL, *host = NULL, *cwd = NULL, *agent = NULL, *policy = NULL, *role = NULL;
    const char *system_prompt = NULL;
    int add_dir_count = 0;
    const char *refs[ACP_MAX_SECRET_REFS];
    int ref_count = 0;
    bool use_vault = false;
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
            if (strcmp(role, "operator") != 0 && strcmp(role, "symphony") != 0) {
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
            if (add_dir_count >= ACP_MAX_ADD_DIRS) {
                fprintf(stderr, "backmux: error: too many --add-dir entries\n");
                return BACKMUX_EXIT_USAGE;
            }
            add_dir_count++;
            at++;
            continue;
        }
        if (!strncmp(argv[at], "--add-dir=", 10)) {
            if (add_dir_count >= ACP_MAX_ADD_DIRS) {
                fprintf(stderr, "backmux: error: too many --add-dir entries\n");
                return BACKMUX_EXIT_USAGE;
            }
            add_dir_count++;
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
                if (strcmp(role, "operator") != 0 && strcmp(role, "symphony") != 0) {
                    fprintf(stderr, "backmux: error: unknown role '%s' (supported: operator)\n", role);
                    return BACKMUX_EXIT_USAGE;
                }
            } else if (!strcmp(flag, "--policy")) {
                policy = argv[at];
                if (!policy[0]) {
                    fprintf(stderr, "backmux: error: --policy requires a non-empty policy name\n");
                    return BACKMUX_EXIT_USAGE;
                }
            } else agent = argv[at];
        } else {
            fprintf(stderr, "backmux: error: unknown flag '%s' for acp _serve\n", argv[at]);
            return BACKMUX_EXIT_USAGE;
        }
    }
    if (!id || !*id) id = getenv("BACKMUX_ID");
    if (!id || !*id || !store || !store->base[0]) {
        fprintf(stderr, "backmux: error: acp _serve requires --id (or BACKMUX_ID) and a valid store\n");
        return BACKMUX_EXIT_USAGE;
    }
    if (ref_count && !(at + 2 == argc && !strcmp(argv[at], "@backmux-key")) &&
        !broker_launch_matches(store, id, argc, argv)) {
        fputs("backmux: No matching Backmux agent launch for these credentials.\n", stderr);
        return 1;
    }
    if (!agent && at >= argc) {
        fprintf(stderr, "backmux: error: acp _serve requires --agent <harness> or a command\n");
        return BACKMUX_EXIT_USAGE;
    }
    if (backmux_console_fallback_selected()) {
        if (system_prompt || ref_count || policy) {
            fputs("backmux: error: --system-prompt, --secret and --policy are not supported for ACP brokers when Unix sockets are unavailable\n",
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
#else
    (void)backmux_resolve_self_executable_path("backmux", self, sizeof(self));
#endif
    char vault_path[BACKMUX_PATH_MAX] = "";
    char vp[BACKMUX_PATH_MAX];
    if (backmux_checked_snprintf(vp, sizeof(vp), "%s/vault", store->base) == 0 &&
        (use_vault || backmux_path_exists(vp)))
        snprintf(vault_path, sizeof(vault_path), "%s", vp);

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
        .system_prompt = system_prompt,
        .refs = refs,
        .ref_count = (size_t)ref_count,
        .command = (argc - at) > 0 ? (const char *const *)(argv + at) : NULL,
        .command_argc = (argc - at) > 0 ? (size_t)(argc - at) : 0,
    };
    char err[512] = {0};
    int exit_code = 0;
    int rc = bm_acp_serve(&cfg, &exit_code, err, sizeof(err));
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
    int add_dir_count = q->dir_count;
    if (add_dir_count > ACP_MAX_ADD_DIRS || q->ref_count > ACP_MAX_SECRET_REFS ||
        (!q->agent && !q->argc)) return BACKMUX_EXIT_USAGE;
    if (!host && !policy) policy = "default";
    if (host && cwd && cwd[0] != '/') {
        fprintf(stderr, "backmux: error: --cwd needs an absolute path, as ACP does\n");
        return BACKMUX_EXIT_USAGE;
    }
    if (backmux_console_fallback_selected()) {
        fputs("backmux: error: sockets are unavailable, so no ACP broker can start\n", stderr);
        return 1;
    }
    if (q->argc == 0 && q->agent) {
        char aerr[256] = {0};
        if (bm_acp_validate_agent(q->agent, host, aerr, sizeof(aerr)) != BM_OK) {
            fprintf(stderr, "backmux: error: %s\n", aerr[0] ? aerr : "invalid --agent");
            return 1;
        }
    }
    char resolved_dirs[ACP_MAX_ADD_DIRS][PATH_MAX];
    for (int i = 0; i < add_dir_count; i++) {
        char derr[256] = {0};
        if (backmux_validate_add_dir(store, q->dirs[i], resolved_dirs[i], sizeof(resolved_dirs[i]), derr, sizeof(derr)) != 0) {
            fprintf(stderr, "backmux: error: %s\n", derr[0] ? derr : "invalid --add-dir path");
            return BACKMUX_EXIT_USAGE;
        }
    }
    char home_buf[BACKMUX_PATH_MAX] = "";
    const char *home = backmux_resolve_env_or_passwd_home(home_buf, sizeof(home_buf)) == 0 ? home_buf : "";
    if (policy) {
        if (!policy[0]) {
            fprintf(stderr, "backmux: error: --policy requires a non-empty policy name\n");
            return BACKMUX_EXIT_USAGE;
        }
        if (host && host[0]) {
            fprintf(stderr, "backmux: error: --policy cannot be combined with --host yet\n");
            return BACKMUX_EXIT_USAGE;
        }
        bm_policy_t *pol = NULL;
        char perr[256] = {0};
        if (bm_policy_load(home, policy, &pol, perr, sizeof(perr)) != BM_OK) {
            fprintf(stderr, "backmux: error: %s\n", perr[0] ? perr : "failed to load policy");
            return BACKMUX_EXIT_USAGE;
        }
        bm_policy_free(pol);
    }
#ifndef __linux__
    if (!backmux_self_exe_unchanged()) {
        fputs("backmux: error: the backmux binary changed since this process started; restart it\n", stderr);
        return 1;
    }
#endif
    char self[BACKMUX_PATH_MAX];
    const char **args = calloc((size_t)q->argc + (size_t)(add_dir_count + q->ref_count) * 2 + 24, sizeof(*args));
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
