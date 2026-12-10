/* runtime/start_store.c - sudo-home store routing for launch targets.
 * A root or sudo start of something under the invoking user's home goes into
 * that user's store: the user started it, and people keep track of what they
 * start in their own store. */
#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/runtime.h"
#include "backmux/core.h"
#include "backmux/platform.h"
#include "backmux/store.h"

bool backmux_start_target_is_within_invoking_home(const struct backmux_invocation *inv,
                                                 bool owned,
                                                 const char *command,
                                                 int argc,
                                                 char **argv) {
    /* Only launch targets are inspected; management commands do not select
     * a store from their program arguments. */
    if (argc <= 0 || !argv || !argv[0] || !*argv[0] ||
        (owned && !(command && strcmp(command, "start") == 0))) {
        return false;
    }
    const char *target = argv[0];

    const char *home = NULL;
    if (inv && inv->euid_root && inv->have_sudo_user && inv->invoking_home[0]) {
        home = inv->invoking_home;
    } else {
        home = getenv("HOME");
    }
    if (!home || !*home) {
        return false;
    }

    char resolved[BACKMUX_PATH_MAX];
    if (backmux_resolve_binary_path(target, resolved, sizeof(resolved)) != 0) {
        return false;
    }
    if (backmux_path_is_within_dir(resolved, home)) {
        return true;
    }

    char cwd[BACKMUX_PATH_MAX] = {0};
    if (!getcwd(cwd, sizeof(cwd))) {
        cwd[0] = '\0';
    }
    for (int i = 1; i < argc; i++) {
        const char *arg = argv ? argv[i] : NULL;
        if (!arg || !*arg) {
            continue;
        }
        if (arg[0] == '-') {
            const char *eq = strchr(arg, '=');
            if (!eq || !eq[1]) {
                continue;
            }
            arg = eq + 1;
        }
        char path[BACKMUX_PATH_MAX];
        if (backmux_resolve_existing_path_from_cwd(arg, cwd[0] ? cwd : NULL, path, sizeof(path)) == 0 &&
            backmux_path_is_within_dir(path, home)) {
            return true;
        }
    }
    return false;
}

int backmux_ensure_start_store_for_command(const struct backmux_invocation *inv,
                                          bool requested_system,
                                          bool owned,
                                          const char *command,
                                          int argc,
                                          char **argv,
                                          struct backmux_store *store) {
    bool wants_system_store = (inv && inv->euid_root) || requested_system;

    if (wants_system_store &&
        backmux_start_target_is_within_invoking_home(inv, owned, command, argc, argv)) {
        if (inv && inv->euid_root && inv->have_sudo_user) {
            return backmux_ensure_invoking_user_store(inv, store);
        }
        return backmux_ensure_user_store_for_current_user(store);
    }

    if (wants_system_store) {
        return backmux_ensure_system_store(store);
    }
    return backmux_ensure_user_store_for_current_user(store);
}
