/* Limit the host process table to the managed group and its descendants. */
#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/core.h"
#include "backmux/platform.h"
#include "backmux/runtime.h"
#include "backmux/runtime_internal.h"
#include "backmux/store.h"

#include "process_adapter.h"

int bm_tree_walk(const struct bm_process_snapshot *snapshot, bm_tree_emit emit, void *context,
                 int *group, int *session, bool *partial) {
    const struct backmux_run_record *r = &snapshot->record;
    char boot[128];
    uint64_t here = backmux_current_pid_ns();
    if (here && r->pid_ns && here != r->pid_ns) return EXDEV;
    enum run_state state = backmux_eval_state(r, backmux_boot_id_or_null(boot));
    if (state == STATE_UNKNOWN || state == STATE_STALE) return EIO;
    if (state != STATE_RUNNING) return ESRCH;
    *group = r->pgid;
    *session = r->sid;
    *partial = false;
    if (*group <= 1 || *session <= 0) return EIO;
    return backmux_process_relations(emit, context, partial) ? EIO : 0;
}

int backmux_cmd_top(const struct backmux_invocation *inv, const struct backmux_store *user_store,
                 const struct backmux_store *system_store, int argc, char **argv) {
    int i = 1;
    while (i < argc) {
        const char *a = argv[i++];
        if (!strcmp(a, "-o") && i < argc) { i++; continue; }
        if ((!strncmp(a, "-o", 2) && a[2]) || !strcmp(a, "-f") || !strcmp(a, "-l") || !strcmp(a, "-ww"))
            continue;
        fprintf(stderr, "backmux top: unsupported process-table option '%s'\n", a);
        return BACKMUX_EXIT_USAGE;
    }
    struct backmux_resolved_target target;
    bool found = false, loaded = false;
    int rc = backmux_resolve_single(inv, user_store, system_store, "inspect", "top", argv[0], &target, &found);
    if (!found) return rc;
    struct bm_process_snapshot snapshot = {0};
    char path[BACKMUX_PATH_MAX];
    rc = backmux_load_target_record(&target, false, &snapshot.record, path, sizeof(path), &loaded);
    if (!loaded) return rc;
    fflush(stdout);
    rc = bm_top_cli(&snapshot, argc - 1, argv + 1);
    backmux_free_run_record(&snapshot.record);
    return rc;
}
