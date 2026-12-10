/* runtime/sandbox_proxy_ctl.c - live `backmux network connect|disconnect` control. */
#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/core.h"
#include "backmux/platform.h"
#include "backmux/store.h"
#include "backmux/term.h"
#include "backmux/network.h"
#include "backmux/sandbox.h"
#include "backmux/runtime.h"
#include "backmux/runtime_internal.h"
#include "backmux_core.h"

#include <errno.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static const char **build_host_ptrs(const struct backmux_net_list *list) {
    if (!list || list->count == 0) return NULL;
    const char **ptrs = calloc(list->count, sizeof(*ptrs));
    if (!ptrs) return NULL;
    for (size_t i = 0; i < list->count; i++) {
        ptrs[i] = list->rules[i].host;
    }
    return ptrs;
}

int backmux_sandbox_network_live_switch(const struct backmux_invocation *inv,
                                        const struct backmux_store *user_store,
                                        const struct backmux_store *system_store,
                                        const char *home,
                                        const char *net_name,
                                        const char *target_token) {
    if (!net_name || !net_name[0] || !target_token || !target_token[0]) {
        return BACKMUX_EXIT_USAGE;
    }
    if (strcmp(net_name, "host") == 0) {
        fprintf(stderr, "backmux: error: cannot switch a running sandboxed process to 'host' network\n");
        return 1;
    }

    struct backmux_net_list list = {0};
    char err[256] = {0};
    if (backmux_network_load(home, net_name, &list, err, sizeof(err)) != 0) {
        fprintf(stderr, "backmux: error: %s\n", err[0] ? err : "failed to load network");
        return 1;
    }

    struct backmux_resolved_target resolved;
    bool hit = false;
    int rc = backmux_resolve_single(inv, user_store, system_store, "inspect", "network", target_token, &resolved, &hit);
    if (!hit) {
        backmux_net_list_free(&list);
        return rc;
    }

    struct backmux_run_record r = {0};
    char rec_path[BACKMUX_PATH_MAX] = {0};
    bool ok = false;
    rc = backmux_load_target_record(&resolved, false, &r, rec_path, sizeof(rec_path), &ok);
    if (!ok) {
        backmux_net_list_free(&list);
        return rc;
    }

    char boot[128] = {0};
    enum run_state st = backmux_eval_state(&r, backmux_boot_id_or_null(boot));
    if (st != STATE_RUNNING) {
        fprintf(stderr, "backmux: error: process '%s' is not running\n", target_token);
        backmux_free_run_record(&r);
        backmux_net_list_free(&list);
        return 1;
    }
    if (!r.recipe.sandbox) {
        fprintf(stderr, "backmux: error: process '%s' is not running in a sandbox\n", target_token);
        backmux_free_run_record(&r);
        backmux_net_list_free(&list);
        return 1;
    }
    if (r.recipe.has_sandbox_network && strcmp(r.recipe.sandbox_network, "host") == 0) {
        fprintf(stderr, "backmux: error: process '%s' uses --network host and cannot be switched live\n", target_token);
        backmux_free_run_record(&r);
        backmux_net_list_free(&list);
        return 1;
    }

    if (!r.has_sandbox_dir || !r.sandbox_dir[0] ||
        strchr(r.sandbox_dir, '/') != NULL || strstr(r.sandbox_dir, "..") != NULL) {
        fprintf(stderr, "backmux: error: process '%s' has no active sandbox proxy directory\n", target_token);
        backmux_free_run_record(&r);
        backmux_net_list_free(&list);
        return 1;
    }
    char ctl_sock[BACKMUX_PATH_MAX];
    if (backmux_checked_snprintf(ctl_sock, sizeof(ctl_sock), "%s/sandbox/%s/ctl.sock",
                                 resolved.store.base, r.sandbox_dir) != 0) {
        fprintf(stderr, "backmux: error: sandbox proxy control socket path too long\n");
        backmux_free_run_record(&r);
        backmux_net_list_free(&list);
        return 1;
    }

    const char **host_ptrs = build_host_ptrs(&list);
    if (list.count > 0 && !host_ptrs) {
        fprintf(stderr, "backmux: error: out of memory\n");
        backmux_free_run_record(&r);
        backmux_net_list_free(&list);
        return 1;
    }

    int reload_rc = bm_sandbox_proxy_reload(ctl_sock, net_name, host_ptrs, list.count, err, sizeof(err));
    free(host_ptrs);
    backmux_net_list_free(&list);

    if (reload_rc != BM_OK) {
        fprintf(stderr, "backmux: error: %s\n", err[0] ? err : "failed to update sandbox proxy network");
        backmux_free_run_record(&r);
        return 1;
    }

    r.recipe.has_sandbox_network = true;
    snprintf(r.recipe.sandbox_network, sizeof(r.recipe.sandbox_network), "%s", net_name);
    char out_path[BACKMUX_PATH_MAX];
    if (backmux_write_record_atomic(resolved.store.record_dir, &r, r.recipe.argc, r.recipe.argv,
                                    out_path, sizeof(out_path)) != 0) {
        fprintf(stderr, "backmux: warning: proxy updated, but failed to update record: %s\n", strerror(errno));
    }
    backmux_free_run_record(&r);
    return 0;
}
