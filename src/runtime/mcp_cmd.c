#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/core.h"
#include "backmux/store.h"
#include "backmux/platform.h"
#include "backmux/runtime.h"
#include "backmux_core.h"
#include <signal.h>

/* runtime/mcp_cmd.c - backmux mcp add|ls|rm and Rust MCP broker mode
 * (--broker / --session / --expose), delegating to backmux-core. */

static const char mcp_usage[] =
    "usage: backmux mcp [--session <id>] [--expose <csv>] [--broker] [--control [--policy system]]\n"
    "       backmux mcp add <name> [--tag <tag>]... [--secret ENV=SECRET]... [--desc <text>] -- <cmd> [<args>...]\n"
    "       backmux mcp ls\n"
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
                if (append_csv(tags_csv, sizeof(tags_csv), argv[at]) != 0) return 1;
            } else if (!strcmp(flag, "--secret")) {
                if (append_csv(secrets_csv, sizeof(secrets_csv), argv[at]) != 0) return 1;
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
    char path[BACKMUX_PATH_MAX], home_buf[BACKMUX_PATH_MAX];
    const char *xdg = getenv("XDG_CONFIG_HOME");
    const char *home = backmux_home_dir(home_buf, sizeof(home_buf));
    int prc = -1;
    if (xdg && *xdg) prc = backmux_checked_snprintf(path, sizeof(path), "%s/backmux/mcp.json", xdg);
    else if (home && *home) prc = backmux_checked_snprintf(path, sizeof(path), "%s/.config/backmux/mcp.json", home);
    if (prc != 0) return 1;
    FILE *f = fopen(path, "r");
    if (!f) return errno == ENOENT ? 0 : 1;
    char buf[4096];
    size_t n;
    while ((n = fread(buf, 1, sizeof(buf), f)) > 0) (void)fwrite(buf, 1, n, stdout);
    fclose(f);
    return 0;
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
    if (argc >= 1 && !strcmp(argv[0], "add")) return cmd_mcp_add(argc, argv);
    if (argc >= 1 && !strcmp(argv[0], "ls")) return cmd_mcp_ls(argc);
    if (argc >= 1 && !strcmp(argv[0], "rm")) return cmd_mcp_rm(argc, argv);

    const char *session_id = NULL, *expose_csv = NULL, *bridge_sock = NULL;
    bool broker = false, control = false, admin = false;
    for (int i = 0; i < argc; i++) {
        if (!strcmp(argv[i], "--policy") && i + 1 < argc && !strcmp(argv[i + 1], "system")) {
            admin = true;
            i++;
        } else if (!strcmp(argv[i], "--control")) {
            control = broker = true;
        } else if (!strcmp(argv[i], "--broker")) {
            broker = true;
        } else if (!strcmp(argv[i], "--bridge") && i + 1 < argc) {
            bridge_sock = argv[++i];
        } else if (!strncmp(argv[i], "--bridge=", 9)) {
            bridge_sock = argv[i] + 9;
        } else if (!strcmp(argv[i], "--session") && i + 1 < argc) {
            session_id = argv[++i];
            broker = true;
        } else if (!strncmp(argv[i], "--session=", 10)) {
            session_id = argv[i] + 10;
            broker = true;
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
    if ((admin && !control) || (control && expose_csv)) {
        fputs(mcp_usage, stderr);
        return BACKMUX_EXIT_USAGE;
    }
    if (bridge_sock) {
        if (!bridge_sock[0] || broker) {
            fputs(mcp_usage, stderr);
            return BACKMUX_EXIT_USAGE;
        }
        char err[256] = {0};
        if (bm_mcp_run_bridge(bridge_sock, err, sizeof(err)) != BM_OK) {
            fprintf(stderr, "backmux: %s\n", err[0] ? err : "MCP bridge failed");
            return 1;
        }
        return 0;
    }
    if (!broker) {
        fputs(mcp_usage, stderr);
        return BACKMUX_EXIT_USAGE;
    }

    char self[BACKMUX_PATH_MAX] = "backmux";
    (void)backmux_resolve_self_executable_path("backmux", self, sizeof(self));
    char vault_path[BACKMUX_PATH_MAX] = "", home_buf[BACKMUX_PATH_MAX];
    const char *home = backmux_home_dir(home_buf, sizeof(home_buf));
    struct backmux_store store = {0};
    if (home && *home && backmux_init_user_store_from_home(home, &store) == 0) {
        char vp[BACKMUX_PATH_MAX];
        if (backmux_checked_snprintf(vp, sizeof(vp), "%s/vault", store.base) == 0 && backmux_path_exists(vp))
            snprintf(vault_path, sizeof(vault_path), "%s", vp);
    }

    bm_mcp_server_cfg_t cfg = {
        .session_id = session_id ? session_id : getenv("BACKMUX_ID"),
        .registry_path = NULL,
        .vault_path = vault_path[0] ? vault_path : NULL,
        .backmux_bin = self,
        .expose_csv = expose_csv,
        .verbs_csv = verbs,
        .control = control,
        .sandbox_admin = admin,
        .store_dir = store.base,
    };
    char err[256] = {0};
    /* An ACP history adapter may exit before reading its request. */
    (void)signal(SIGPIPE, SIG_IGN);
    int rc = bm_mcp_run_server(&cfg, err, sizeof(err));
    if (rc != BM_OK) {
        fprintf(stderr, "backmux: %s\n", err[0] ? err : "MCP server failed");
        return 1;
    }
    return 0;
}
