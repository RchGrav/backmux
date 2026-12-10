/* cli/interface.c - backmux interface: open the Backmux primary-screen interface. */
#include "backmux/config.h"
#include "backmux/cli.h"
#include "backmux/types.h"
#include "backmux/runtime.h"
#include "backmux_core.h"
#include <stdbool.h>
#include <stdio.h>
#include <string.h>
#include <unistd.h>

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

    bm_interface_cfg_t cfg = {
        .version = version,
        .cwd = cwd_ptr,
        .store_dir = store && store->base[0] ? store->base : NULL,
        .skip_permissions = skip_permissions ? 1 : 0,
    };
    char err[512] = {0};
    int rc = bm_interface_run(&cfg, err, sizeof(err));
    if (rc != BM_OK) {
        fprintf(stderr, "backmux: %s\n", err[0] ? err : "interface failed");
        return 1;
    }
    return 0;
}
