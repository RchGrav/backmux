#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/runtime.h"
#include "backmux/runtime_internal.h"
#include "backmux/core.h"
#include "backmux/store.h"
#include "backmux/platform.h"
#include "backmux/observe.h"

/* backmux ports <target>: the listening sockets in use by the process's process
 * group, one per line, in the same "127.0.0.1:8080/tcp" form as the PORTS
 * column. Own processes need no root - the match runs against /proc socket inodes.
 * A process the invoking user cannot read (another user's) exits 3 with a note. */
int backmux_cmd_ports_action(const struct backmux_invocation *inv,
                          const struct backmux_store *user_store,
                          const struct backmux_store *system_store,
                          const char *id_token) {
    struct backmux_resolved_target *targets = NULL;
    int ntargets = 0;
    int rc = backmux_resolve_action_token(inv, user_store, system_store, "inspect", id_token, false, &targets, &ntargets);
    if (rc != 0) {
        free(targets);
        return rc;
    }
    if (ntargets == 0) {
        free(targets);
        return backmux_report_not_found(id_token);
    }
    struct backmux_resolved_target target = targets[0];
    if (target.requires_root) {
        free(targets);
        return backmux_report_requires_root(target.id);
    }
    struct backmux_run_record r;
    char path[BACKMUX_PATH_MAX];
    if (backmux_load_record_by_id(target.store.record_dir, target.id, &r, path, sizeof(path)) != 0) {
        free(targets);
        return 5;
    }
    char boot[128];
    const char *boot_id = backmux_boot_id_or_null(boot);
    enum run_state st = backmux_eval_state(&r, boot_id);
    if (st != STATE_RUNNING) {
        /* An ended process holds no sockets; that is a clean empty result, not an
         * error, so scripts can loop over it. */
        backmux_free_run_record(&r);
        free(targets);
        return 0;
    }
    struct backmux_port_list ports = {0};
    bool denied = false;
    rc = backmux_observe_run_ports(&r, &ports, &denied);
    if (rc != 0) {
        backmux_port_list_free(&ports);
        backmux_free_run_record(&r);
        free(targets);
        backmux_die_errno("backmux: failed to read ports");
    }
    int result = 0;
    if (denied && ports.count == 0) {
        char display_id[ID_DISPLAY_HEX_LEN + 1];
        backmux_run_id_display(r.id, display_id);
        fprintf(stderr, "backmux: error: cannot read the process table for '%s'\n", display_id);
        result = 3;
    } else {
        for (size_t i = 0; i < ports.count; i++) {
            printf("%s\n", ports.items[i]);
        }
    }
    backmux_port_list_free(&ports);
    backmux_free_run_record(&r);
    free(targets);
    return result;
}
