/* cli/interface.c - backmux interface: open the Backmux primary-screen interface. */
#include "backmux/config.h"
#include "backmux/cli.h"
#include "backmux/types.h"
#include "backmux/core.h"
#include "backmux/platform.h"
#include "backmux/console.h"
#include "backmux/runtime.h"
#include "backmux_core.h"
#include <stdbool.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

static void resolve_prefix_label(char out[32]) {
    const char *env = getenv("BACKMUX_PREFIX_KEY");
    if (env && env[0] && strlen(env) < 31) {
        snprintf(out, 32, "%s", env);
        return;
    }
    unsigned char keys[8];
    size_t n = backmux_console_get_detach_keys(keys, sizeof(keys));
    unsigned char k = (n == 2) ? keys[0] : 0;
    if (k == 0) snprintf(out, 32, "Ctrl-Space");
    else if (k >= 1 && k <= 26) snprintf(out, 32, "Ctrl-%c", (char)('A' + k - 1));
    else if (k == 0x1b) snprintf(out, 32, "Esc");
    else if (k >= 0x1c && k <= 0x1f) snprintf(out, 32, "Ctrl-%c", (char)('\\' + (k - 0x1c)));
    else if (k >= 32 && k <= 126) snprintf(out, 32, "%c", (char)k);
    else snprintf(out, 32, "Ctrl-Space");
}

int backmux_cli_interface(const char *version, const struct backmux_store *store, int argc, char **argv) {
    bool skip_permissions = false;
    for (int i = 0; i < argc; i++) {
        if (!strcmp(argv[i], "-h") || !strcmp(argv[i], "--help")) {
            return BACKMUX_RC_SHOW_HELP;
        }
        if (!strcmp(argv[i], "--dangerously-skip-permissions")) {
            skip_permissions = true;
            continue;
        }
        fprintf(stderr, "backmux: error: unknown option '%s'\n", argv[i]);
        fprintf(stderr, "usage: backmux interface [--dangerously-skip-permissions]\n");
        return BACKMUX_EXIT_USAGE;
    }

    char cwd[BACKMUX_PATH_MAX];
    const char *cwd_ptr = getcwd(cwd, sizeof(cwd));
    if (!cwd_ptr) cwd_ptr = ".";

    char prefix_label[32] = "Ctrl-Space";
    resolve_prefix_label(prefix_label);

    char self[BACKMUX_PATH_MAX] = "";
    (void)backmux_resolve_self_executable_path("backmux", self, sizeof(self));
    struct backmux_acp_sandbox_ctx sb_ctx = {
        .store = store,
        .backmux_bin = self[0] ? self : NULL,
        .new_pgrp = true,
    };

    bm_interface_cfg_t cfg = {
        .version = version,
        .cwd = cwd_ptr,
        .store_dir = store && store->base[0] ? store->base : NULL,
        .skip_permissions = skip_permissions ? 1 : 0,
        .prefix_label = prefix_label,
        .sandbox_spawn = (store && store->base[0]) ? backmux_acp_sandbox_spawn : NULL,
        .sandbox_ctx = (store && store->base[0]) ? &sb_ctx : NULL,
    };
    char err[512] = {0};
    int rc = bm_interface_run(&cfg, err, sizeof(err));
    if (rc != BM_OK) {
        fprintf(stderr, "backmux: %s\n", err[0] ? err : "interface failed");
        return 1;
    }
    return 0;
}
