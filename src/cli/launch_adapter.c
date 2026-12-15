/* The worker passes launches to the same native runtime as the two
 * CLI grammars. Its arrays are borrowed. Only the CLI frees parsed options. */
#include "backmux/config.h"
#include "backmux/app.h"
#include "backmux/access.h"
#include "backmux/core.h"
#include "backmux/platform.h"
#include "backmux/runtime.h"
#include "backmux/runtime_internal.h"
#include "backmux/store.h"
#include "backmux/remote.h"
#include "backmux_core.h"
#include "launch_dispatch.h"
#include "launch_values.h"

struct publication {
    void *context;
    char store[17];
    bool system, already_running;
};

static void published(void *context, const struct backmux_run_record *r, bool records_exit) {
    struct publication *p = context;
    const struct bm_launch_publication result = {
        .store = p->store, .process = r->id, .execution = r->execution_id, .run_id = r->run_id,
        .start_ns = r->start_unix_ns, .pid = r->pid, .broker_pid = r->has_broker ? r->broker_pid : 0,
        .records_exit = records_exit, .auto_remove = r->auto_remove, .console = r->has_console,
        .split_output = r->recipe.split_output, .system_store = p->system,
        .already_running = p->already_running, .foreground = !r->recipe.mode_detach,
    };
    bm_launch_published(p->context, &result);
}

static bool selected_target(struct backmux_invocation *inv, const char *store, const char *process, bool system,
                            struct backmux_resolved_target *target) {
    if (backmux_detect_invocation(inv, false) || !backmux_valid_id(process)) return false;
    char actual[17];
    if ((system ? (!inv->euid_root || backmux_init_system_store(&target->store)) :
                  (inv->euid_root ? backmux_init_personal_store(inv, &target->store) :
                                    backmux_ensure_user_store_for_current_user(&target->store))) ||
        bm_process_store_id(target->store.base, actual, sizeof(actual)) || strcmp(store, actual)) {
        fprintf(stderr, "backmux: the selected process store changed\n");
        return false;
    }
    memcpy(target->id, process, sizeof(target->id));
    return true;
}

int bm_terminate(const char *store, const char *process, const char *execution, bool system, int action, bool *inactive) {
    struct backmux_invocation inv;
    struct backmux_resolved_target target = {0};
    if (!selected_target(&inv, store, process, system, &target)) return 3;
    if (!execution || !inactive || action < BM_END || action > BM_KILL) return 1;
    inv.quiet = true;
    const char *verb = action == BM_END ? "end" : action == BM_STOP ? "stop" : "kill";
    return backmux_terminate_resolved(&inv, &target, execution, verb, inactive);
}

int bm_launch_retained(const char *store, const char *process, bool system, int action,
                       const char *source, void *context) {
    backmux_capture_self_exe_fd();
    bm_history_register_spawner(backmux_acp_sandbox_spawn);
    struct backmux_invocation inv;
    struct backmux_resolved_target target = {0};
    if (!selected_target(&inv, store, process, system, &target)) return 1;
    inv.quiet = action == BM_START || action == BM_RESTART;
    struct publication result = {.context = context, .system = system};
    memcpy(result.store, store, sizeof(result.store));
    const struct backmux_publication publication = {.context = &result, .publish = published};
    if (action == BM_RECORD_LAUNCH || action == BM_RECORD_RELAUNCH)
        return backmux_manager_launch(&inv, &target.store, process, source ? source : getenv("BACKMUX_ID"),
                                      action == BM_RECORD_LAUNCH, &publication);
    if (action == BM_RECALL) return backmux_recall_resolved(&inv, &target, &publication);
    if (action != BM_START && action != BM_RESTART) return 1;
    return backmux_start_resolved(&inv, &target, action == BM_RESTART, &publication, &result.already_running);
}

static int count(char *const *items) {
    int n = 0;
    while (items && items[n]) ++n;
    return n;
}

static bool select_store(const struct backmux_store *store, const char *expected, bool allow_system,
                         struct publication *result) {
    result->system = store->kind == STORE_SYSTEM_MANAGED;
    if ((result->system && !allow_system) ||
        bm_process_store_id(store->base, result->store, sizeof(result->store)) ||
        (!result->system && strcmp(expected, result->store))) {
        fprintf(stderr, "backmux: the selected process store changed before launch\n");
        return false;
    }
    return true;
}

int cli_start_broker(const struct backmux_invocation *inv, const struct bm_broker_request *q,
                     int argc, char **argv, void *context) {
    if (cli_refuse_verb_name(q->name)) return BACKMUX_EXIT_USAGE;
    struct backmux_store store;
    cli_launch_store(inv, false, argc, argv, &store);
    const struct cli_run_options run = {.name = q->name, .detach = true};
    struct backmux_start_options opts = cli_start_options_from_run(&run, false, false, false, argc, argv);
    struct publication result = {.context = context};
    const struct backmux_publication publication = {.context = &result, .publish = published};
    if (context) {
        if (!select_store(&store, q->store, q->allow_system, &result)) return 1;
        opts.publication = &publication;
        opts.suppress_launch_id = true;
    }
    return cli_start_program(inv, &store, opts, false);
}

int bm_launch_broker(const struct bm_broker_request *q, void *context) {
    backmux_capture_self_exe_fd();
    bm_history_register_spawner(backmux_acp_sandbox_spawn);
    struct backmux_invocation inv;
    if (backmux_detect_invocation(&inv, false)) return 1;
    inv.quiet = true;
    struct backmux_store store;
    if (inv.euid_root && !inv.have_sudo_user) {
        if (!q->allow_system || backmux_init_system_store(&store)) return 1;
    } else if (inv.euid_root ? backmux_init_personal_store(&inv, &store) :
                               backmux_ensure_user_store_for_current_user(&store)) return 1;
    return backmux_prepare_broker(&inv, &store, q, cli_start_broker, context);
}

int bm_launch_start(const struct bm_launch_request *q, void *context) {
    backmux_capture_self_exe_fd();
    bm_history_register_spawner(backmux_acp_sandbox_spawn);
    if (cli_enter_workdir(q->working)) return 125;
    struct cli_run_options run = {
        .detach = true, .wait = q->wait, .interactive = q->interactive, .tty = q->tty,
        .auto_remove = q->auto_remove, .name = q->name, .host = q->host,
        .env = q->env, .envc = count(q->env), .secrets = q->secrets, .secretc = count(q->secrets),
        .size_cols = q->cols, .size_rows = q->rows, .sandbox = q->sandbox, .policy = q->policy,
        .sandbox_read_only = q->read_only, .sandbox_network = q->network,
        .sandbox_mounts = q->mounts, .sandbox_mountc = count(q->mounts),
        .sandbox_tmpfs = q->tmpfs, .sandbox_tmpfsc = count(q->tmpfs),
        .sandbox_ports = q->ports, .sandbox_portc = count(q->ports),
    };
    if (cli_refuse_verb_name(q->name) ||
        (q->restart && cli_parse_restart_policy_arg(q->restart, run.restart_policy)))
        return BACKMUX_EXIT_USAGE;
    int rc = cli_validate_sandbox_options(&run);
    if (rc) return q->split_output ? 125 : rc;

    struct backmux_invocation inv;
    if (backmux_detect_invocation(&inv, false)) backmux_die_errno("backmux: failed to resolve invocation context");
    inv.quiet = inv.docker_run = true;
    struct backmux_store store;
    int argc = count(q->argv);
    cli_launch_store(&inv, false, argc, q->argv, &store);
    struct publication result = {.context = context};
    if (!select_store(&store, q->store, q->allow_system, &result)) return 1;
    const struct backmux_publication publication = {.context = &result, .publish = published};
    struct backmux_start_options opts =
        cli_start_options_from_run(&run, false, q->tty, q->interactive, argc, q->argv);
    opts.publication = &publication;
    opts.suppress_launch_id = true;
    opts.split_output = q->split_output;
    opts.working = q->working;
    return cli_start_program(&inv, &store, opts, q->create);
}
