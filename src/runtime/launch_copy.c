/* A new process from a record's launch recipe: what a launch does for a
 * record whose multi setting is on, and what a layout load does for one
 * that another pane shows (console/mux_layout_member.c). The record itself
 * is not touched. The new process gets its own Backmux ID and the record's
 * name with the first free number after it (NAME-2, NAME-3, ...), or a
 * generated name when the record has none. It starts unsaved and runs in
 * the caller's folder unless the record pins one. */
#include "backmux/config.h"
#include "backmux/core.h"
#include "backmux/runtime_internal.h"
#include "backmux/store.h"

int backmux_launch_copy(const struct backmux_invocation *inv, const struct backmux_store *store,
                        const struct backmux_run_record *record, const char *home) {
    const struct backmux_recipe *r = &record->recipe;
    if (r->argc <= 0 || !r->argv || !r->argv[0]) {
        fprintf(stderr, "backmux: error: %s has no program to launch\n", record->has_name ? record->name : record->id);
        return 5;
    }
    if (r->explicit_working && r->has_working && chdir(r->working) != 0) {
        fprintf(stderr, "backmux: error: cannot enter %s: %s\n", r->working, strerror(errno));
        return 5;
    }
    char name[ALIAS_MAX_LEN + 1] = "";
    for (int n = 2; record->has_name && !name[0] && n < 1000; n++) {
        char number[8];
        int len = snprintf(number, sizeof(number), "-%d", n);
        snprintf(name, sizeof(name), "%.*s%s", ALIAS_MAX_LEN - len, record->name, number);
        if (backmux_run_name_exists(store, name, NULL)) name[0] = '\0';
    }
    struct backmux_start_options opts = {
        .run_name = name[0] ? name : NULL,
        .console_mode = r->mode_tty,
        .wait = r->mode_wait,
        .interactive_stdin = r->mode_interactive,
        .split_output = r->split_output,
        .argc = r->argc,
        .argv = r->argv,
        .exec_path = r->has_executable ? r->executable : r->argv[0],
        .envc = r->envc,
        .env = r->env,
        .secretc = r->secretc,
        .secrets = r->secrets,
        .restart_policy = r->has_restart_policy ? r->restart_policy : NULL,
        .restart_delay_seconds = r->has_restart_delay ? r->restart_delay_seconds : BACKMUX_RESTART_BACKOFF,
        .size_cols = r->has_size ? r->size_cols : 0,
        .size_rows = r->has_size ? r->size_rows : 0,
        .working = r->explicit_working && r->has_working ? r->working : NULL,
        .env_source = r->has_env_source ? r->env_source : NULL,
        .chat_key = r->has_chat_key ? (unsigned char)r->chat_key : 0,
        .auto_remove = record->auto_remove,
        .inherited_home = record->dynamic_home ? home : NULL,
        .sandbox = r->has_policy ? r->sandbox_explicit : r->sandbox,
        .sandbox_read_only = r->sandbox_read_only,
        .sandbox_network = r->has_sandbox_network ? r->sandbox_network : NULL,
        .sandbox_mountc = r->sandbox_mountc,
        .sandbox_mounts = r->sandbox_mounts,
        .sandbox_tmpfsc = r->sandbox_tmpfsc,
        .sandbox_tmpfs = r->sandbox_tmpfs,
        .sandbox_portc = r->sandbox_portc,
        .sandbox_ports = r->sandbox_ports,
        .policy = r->has_policy ? r->policy : NULL,
    };
    return backmux_perform_start_options(inv, store, &opts) ? 1 : 0;
}
