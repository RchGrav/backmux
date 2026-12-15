/* Reserve a managed identity and retain its launch settings without spawning. */
#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/core.h"
#include "backmux/runtime.h"
#include "backmux/runtime_internal.h"
#include "backmux/store.h"
#include "backmux/platform.h"

int backmux_create_process(const struct backmux_invocation *inv, const struct backmux_store *store,
                        const struct backmux_start_options *opts) {
    char cwd[BACKMUX_PATH_MAX], id[ID_STR_LEN], log[BACKMUX_PATH_MAX], path[BACKMUX_PATH_MAX];
    struct timespec now;
    if (!getcwd(cwd, sizeof(cwd)) || clock_gettime(CLOCK_REALTIME, &now) != 0) goto failed;
    if (inv->euid_root && inv->have_sudo_user && !opts->working) memcpy(cwd, "/", 2);
    int64_t created = (int64_t)now.tv_sec * 1000000000LL + now.tv_nsec;
    if (backmux_reserve_run_id(store, opts->argv[0], opts->argc, opts->argv, cwd, created, id) != 0) goto failed;

    int rc = 125, lock = backmux_store_lock(store->record_dir);
    if (lock < 0) {
        backmux_abort_run_reservation(store, id);
        goto failed;
    }
    if (backmux_checked_snprintf(log, sizeof(log), "%s/%s.log", store->log_dir, id) != 0) goto release;
    struct backmux_run_record r;
    backmux_record_init_running(&r, id, log, 0, 0, 0, 0, created);
    r.has_started_at = false;
    snprintf(r.state, sizeof(r.state), "created");
    if (backmux_pick_run_name_locked(store, id, opts->run_name, r.name) != 0) goto release;
    r.has_name = true;
    bool user_store = store->kind == STORE_USER_LOCAL && inv->euid_root && inv->have_sudo_user;
    if (user_store) {
        r.uid = inv->invoking_uid;
        r.gid = inv->invoking_gid;
    }
    r.recipe = (struct backmux_recipe){.mode_interactive = opts->interactive_stdin, .mode_tty = opts->console_mode,
                                    .mode_detach = true, .mode_wait = true, .has_working = true,
                                    .split_output = opts->split_output,
                                    .explicit_working = opts->working != NULL,
                                    .envc = opts->envc, .env = opts->env,
                                    .secretc = opts->secretc, .secrets = opts->secrets,
                                    .sandbox = opts->sandbox, .sandbox_explicit = opts->sandbox,
                                    .sandbox_read_only = opts->sandbox_read_only,
                                    .sandbox_mountc = opts->sandbox_mountc, .sandbox_mounts = opts->sandbox_mounts,
                                    .sandbox_tmpfsc = opts->sandbox_tmpfsc, .sandbox_tmpfs = opts->sandbox_tmpfs,
                                    .sandbox_portc = opts->sandbox_portc, .sandbox_ports = opts->sandbox_ports};
    if (opts->sandbox_network && opts->sandbox_network[0]) {
        r.recipe.has_sandbox_network = true;
        snprintf(r.recipe.sandbox_network, sizeof(r.recipe.sandbox_network), "%s", opts->sandbox_network);
    }
    if (opts->policy && opts->policy[0]) {
        r.recipe.has_policy = true;
        snprintf(r.recipe.policy, sizeof(r.recipe.policy), "%s", opts->policy);
    }
    snprintf(r.recipe.working, sizeof(r.recipe.working), "%s", cwd);
    r.recipe.has_executable = backmux_find_binary_path(opts->argv[0], r.recipe.executable, sizeof(r.recipe.executable)) == 0;
    if (opts->restart_policy) {
        r.recipe.has_restart_policy = true;
        snprintf(r.recipe.restart_policy, sizeof(r.recipe.restart_policy), "%s", opts->restart_policy);
    }
    r.auto_remove = opts->auto_remove;
    backmux_record_initial_launch(&r, opts->argc, opts->argv, cwd);
    if (backmux_write_record_atomic(store->record_dir, &r, opts->argc, opts->argv, path, sizeof(path)) != 0)
        goto release;
    if ((user_store && lchown(path, r.uid, r.gid) != 0) ||
        (store->kind == STORE_SYSTEM_MANAGED && backmux_write_public_index_atomic(store, &r, NULL) != 0)) {
        int error = errno;
        unlink(path);
        errno = error;
        goto release;
    }
    rc = 0;
release:
    backmux_store_unlock(lock);
    backmux_abort_run_reservation(store, id);
    if (!rc) {
        if (opts->publication) opts->publication->publish(opts->publication->context, &r, false);
        if (opts->suppress_launch_id) return 0;
        puts(id);
        return ferror(stdout) ? 125 : 0;
    }
failed:
    fprintf(stderr, "backmux create: could not retain the process configuration\n");
    return 125;
}
