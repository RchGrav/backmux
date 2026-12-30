#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/core.h"
#include "backmux/store.h"
#include "backmux/platform.h"
#include "backmux/runtime.h"
#include "backmux_ffi.h"
#include "backmux/app.h"
#include "backmux/app_features.h"
#include <signal.h>

/* runtime/mcp_cmd.c - backmux mcp add|ls|rm and Rust MCP broker mode
 * (--broker / --session / --expose), delegating to crate `backmux`. */

static const char mcp_usage[] =
    "usage: backmux mcp [--session <id>] [--expose <csv>] [--broker] [--control]\n"
    "       backmux mcp --todo [--project <dir|name>] [--role <role>] [--client <name>]\n"
    "       backmux mcp tunnel [status|configure|start|stop|restart] [<options>...]\n"
    "       backmux mcp add <name> [--tag <tag>]... [--secret ENV=SECRET]... [--desc <text>] -- <cmd> [<args>...]\n"
    "       backmux mcp ls\n"
    "       backmux mcp mode <name> direct|brokered|disabled\n"
    "       backmux mcp rm <name>\n";

static int append_csv(char *dst, size_t cap, const char *item) {
    if (!item || !*item) return 0;
    size_t used = strlen(dst), need = strlen(item) + (used ? 1 : 0) + 1;
    if (used + need > cap) return -1;
    if (used) dst[used++] = ',';
    memcpy(dst + used, item, strlen(item) + 1);
    return 0;
}

static int cmd_mcp_add(int argc, char **argv) {
    if (argc < 3 || !argv[1][0] || argv[1][0] == '-') {
        fputs(mcp_usage, stderr);
        return BACKMUX_EXIT_USAGE;
    }
    const char *name = argv[1];
    const char *desc = NULL;
    char tags_csv[2048] = "";
    char secrets_csv[4096] = "";
    int at = 2;
    for (; at < argc && argv[at][0] == '-'; at++) {
        if (!strcmp(argv[at], "--")) {
            at++;
            break;
        }
        if ((!strcmp(argv[at], "--tag") || !strcmp(argv[at], "--secret") || !strcmp(argv[at], "--desc")) &&
            at + 1 < argc) {
            const char *flag = argv[at++];
            if (!strcmp(flag, "--tag")) {
                if (append_csv(tags_csv, sizeof(tags_csv), argv[at]) != 0) {
                    fputs("backmux: the tag list exceeds 2047 bytes.\n", stderr);
                    return 1;
                }
            } else if (!strcmp(flag, "--secret")) {
                if (!strchr(argv[at], '=')) {
                    fputs("backmux: provide both names in --secret ENV=SECRET.\n", stderr);
                    return 1;
                }
                if (append_csv(secrets_csv, sizeof(secrets_csv), argv[at]) != 0) {
                    fputs("backmux: the credential list exceeds 4095 bytes.\n", stderr);
                    return 1;
                }
            } else {
                desc = argv[at];
            }
        } else {
            fprintf(stderr, "backmux: error: unknown option '%s'\n%s", argv[at], mcp_usage);
            return BACKMUX_EXIT_USAGE;
        }
    }
    if (at >= argc) {
        fputs(mcp_usage, stderr);
        return BACKMUX_EXIT_USAGE;
    }
    const char *cmd = argv[at++];
    const char *const *cmd_args = (const char *const *)(argv + at);
    size_t cmd_argc = (size_t)(argc - at);
    char err[256] = {0};
    int rc = bm_mcp_registry_add(NULL, name, cmd, cmd_args, cmd_argc, secrets_csv[0] ? secrets_csv : NULL,
                                 tags_csv[0] ? tags_csv : NULL, desc, err, sizeof(err));
    if (rc != BM_OK) {
        fprintf(stderr, "backmux: %s\n", err[0] ? err : "failed to add MCP server");
        return 1;
    }
    return 0;
}

static int cmd_mcp_ls(int argc) {
    if (argc != 1) {
        fputs(mcp_usage, stderr);
        return BACKMUX_EXIT_USAGE;
    }
    char err[256] = "";
    uint8_t *data = NULL;
    size_t len = 0;
    if (bm_mcp_registry_bytes(&data, &len, err, sizeof(err)) != BM_OK) {
        fprintf(stderr, "backmux: %s\n", *err ? err : "cannot read the MCP registry");
        return 1;
    }
    bool ok = !len || fwrite(data, 1, len, stdout) == len;
    if (data) bm_bytes_free(data, len);
    return ok ? 0 : 1;
}

static int cmd_mcp_rm(int argc, char **argv) {
    if (argc != 2 || !argv[1][0]) {
        fputs(mcp_usage, stderr);
        return BACKMUX_EXIT_USAGE;
    }
    char err[256] = {0};
    int rc = bm_mcp_registry_remove(NULL, argv[1], err, sizeof(err));
    if (rc != BM_OK) {
        fprintf(stderr, "backmux: %s\n", err[0] ? err : "failed to remove MCP server");
        return 1;
    }
    return 0;
}

int backmux_cmd_mcp_action(int argc, char **argv, const char *verbs) {
    if (argc >= 1 && (!strcmp(argv[0], "-h") || !strcmp(argv[0], "--help"))) return BACKMUX_RC_SHOW_HELP;
    if (!bm_has_feature(BM_FEAT_AI)) {
        fputs("backmux: mcp is not enabled in this build (FEAT_AI=0).\n", stderr);
        return 1;
    }
    if (argc >= 1 && !strcmp(argv[0], "add")) return cmd_mcp_add(argc, argv);
    if (argc >= 1 && !strcmp(argv[0], "mode")) {
        if (argc != 3) {
            fputs(mcp_usage, stderr);
            return BACKMUX_EXIT_USAGE;
        }
        char err[256] = "";
        if (bm_mcp_registry_mode(argv[1], argv[2], err, sizeof(err)) != BM_OK) {
            fprintf(stderr, "backmux: %s\n", *err ? err : "Cannot change the server mode.");
            return 1;
        }
        printf("%s is %s for new agents. Running agents keep their settings.\n", argv[1], argv[2]);
        return 0;
    }
    if (argc >= 1 && !strcmp(argv[0], "ls")) return cmd_mcp_ls(argc);
    if (argc >= 1 && !strcmp(argv[0], "rm")) return cmd_mcp_rm(argc, argv);
    if (argc >= 1 && !strcmp(argv[0], "tunnel")) {
        char home_buf[BACKMUX_PATH_MAX];
        const char *home = backmux_home_dir(home_buf, sizeof(home_buf));
        struct backmux_store store = {0};
        if (!home || !*home || backmux_init_current_user_store(home, &store) != 0) {
            fputs("backmux: cannot resolve current user store.\n", stderr);
            return 1;
        }
        char err[512] = {0};
        const char *const *sub_args = (const char *const *)(argv + 1);
        size_t sub_argc = (size_t)(argc - 1);
        int rc = bm_mcp_tunnel_command(store.base, sub_args, sub_argc, err, sizeof(err));
        if (rc != BM_OK) {
            fprintf(stderr, "backmux: %s\n", err[0] ? err : "MCP tunnel command failed");
            return 1;
        }
        return 0;
    }

    const char *session_id = NULL, *expose_csv = NULL;
    const char *todo_project = NULL, *todo_role = NULL, *todo_client = NULL;
    bool broker = false, todo_mode = false, control = true;
    for (int i = 0; i < argc; i++) {
        if (!strcmp(argv[i], "--todo")) {
            todo_mode = true;
        } else if ((!strcmp(argv[i], "--project") || !strcmp(argv[i], "-C")) && i + 1 < argc) {
            todo_project = argv[++i];
        } else if (!strncmp(argv[i], "--project=", 10)) {
            todo_project = argv[i] + 10;
        } else if (!strcmp(argv[i], "--role") && i + 1 < argc) {
            todo_role = argv[++i];
        } else if (!strncmp(argv[i], "--role=", 7)) {
            todo_role = argv[i] + 7;
        } else if (!strcmp(argv[i], "--client") && i + 1 < argc) {
            todo_client = argv[++i];
        } else if (!strncmp(argv[i], "--client=", 9)) {
            todo_client = argv[i] + 9;
        } else if (!strcmp(argv[i], "--policy") && i + 1 < argc) {
            /* Accepted for compatibility with older callers. */
            broker = true;
            i++;
        } else if (!strncmp(argv[i], "--policy=", 9)) {
            broker = true;
        } else if (!strcmp(argv[i], "--control") || !strcmp(argv[i], "--broker")) {
            broker = true;
        } else if (!strcmp(argv[i], "--session") && i + 1 < argc) {
            session_id = argv[++i];

        } else if (!strncmp(argv[i], "--session=", 10)) {
            session_id = argv[i] + 10;

        } else if (!strcmp(argv[i], "--expose") && i + 1 < argc) {
            expose_csv = argv[++i];
            broker = true;
        } else if (!strncmp(argv[i], "--expose=", 9)) {
            expose_csv = argv[i] + 9;
            broker = true;
        } else {
            fprintf(stderr, "backmux: error: unknown mcp option '%s'\n%s", argv[i], mcp_usage);
            return BACKMUX_EXIT_USAGE;
        }
    }
    if (todo_mode && (broker || expose_csv)) {
        fputs("backmux: error: --todo cannot be combined with --broker or --expose\n", stderr);
        return BACKMUX_EXIT_USAGE;
    }
    if (!todo_mode && (todo_project || todo_role || todo_client)) {
        fputs("backmux: error: --project, --role, and --client require --todo\n", stderr);
        return BACKMUX_EXIT_USAGE;
    }
    if (session_id && !todo_mode) broker = true;
    if (!broker && !todo_mode) {
        fputs(mcp_usage, stderr);
        return BACKMUX_EXIT_USAGE;
    }

    char self[BACKMUX_PATH_MAX] = "backmux";
    (void)backmux_resolve_self_executable_path("backmux", self, sizeof(self));
    char vault_path[BACKMUX_PATH_MAX] = "", home_buf[BACKMUX_PATH_MAX];
    const char *home = backmux_home_dir(home_buf, sizeof(home_buf));
    struct backmux_store store = {0};
    if (home && *home && backmux_init_current_user_store(home, &store) == 0) {
        char vp[BACKMUX_PATH_MAX];
        if (backmux_checked_snprintf(vp, sizeof(vp), "%s/vault", store.base) == 0)
            snprintf(vault_path, sizeof(vault_path), "%s", vp);
    }

    (void)signal(SIGPIPE, SIG_IGN);
    if (todo_mode) {
        bm_mcp_todo_cfg_t tcfg = {
            .session_id = session_id,
            .vault_path = vault_path[0] ? vault_path : NULL,
            .backmux_bin = self,
            .store_dir = store.base,
            .project = todo_project,
            .role = todo_role,
            .client_name = todo_client,
        };
        char err[512] = {0};
        int rc = bm_mcp_run_todo_server(&tcfg, err, sizeof(err));
        if (rc != BM_OK) {
            fprintf(stderr, "backmux: %s\n", err[0] ? err : "Todo MCP server failed");
            return 1;
        }
        return 0;
    }

    bm_mcp_server_cfg_t cfg = {
        .session_id = session_id,
        .registry_path = NULL,
        .vault_path = vault_path[0] ? vault_path : NULL,
        .backmux_bin = self,
        .expose_csv = expose_csv,
        .verbs_csv = verbs,
        .control = control,
        .store_dir = store.base,
    };
    char err[256] = {0};
    int rc = bm_mcp_run_server(&cfg, err, sizeof(err));
    if (rc != BM_OK) {
        fprintf(stderr, "backmux: %s\n", err[0] ? err : "MCP server failed");
        return 1;
    }
    return 0;
}
