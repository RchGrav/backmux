/* cli/interface.c - backmux interface: open the Backmux primary-screen interface. */
#include "backmux/config.h"
#include "backmux/cli.h"
#include "backmux_core.h"
#include <stdio.h>
#include <unistd.h>

int backmux_cli_interface(const char *version, int argc, char **argv) {
    (void)argc;
    (void)argv;
    char cwd[BACKMUX_PATH_MAX];
    const char *cwd_ptr = getcwd(cwd, sizeof(cwd));
    if (!cwd_ptr) cwd_ptr = ".";

    bm_interface_cfg_t cfg = {
        .version = version,
        .cwd = cwd_ptr,
    };
    char err[512] = {0};
    int rc = bm_interface_run(&cfg, err, sizeof(err));
    if (rc != BM_OK) {
        fprintf(stderr, "backmux: %s\n", err[0] ? err : "interface failed");
        return 1;
    }
    return 0;
}
