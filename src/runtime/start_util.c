/* Shared launch-list cleanup and start-failure reporting helpers. */
#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/core.h"
#include "backmux/runtime_internal.h"

void backmux_recipe_free_launch_lists(struct backmux_recipe *r) {
    if (!r) {
        return;
    }
    backmux_free_argv_alloc(r->env, r->envc);
    backmux_free_argv_alloc(r->secrets, r->secretc);
    r->env = NULL;
    r->secrets = NULL;
    r->envc = 0;
    r->secretc = 0;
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
