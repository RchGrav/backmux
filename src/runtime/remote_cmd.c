#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/core.h"
#include "backmux/store.h"
#include "backmux/runtime.h"
#include "backmux/remote.h"
#include "remote_internal.h"
#include "shim_relay.h"

/* runtime/remote_cmd.c - backmux remote: the machines a process can be
 * started on with --host. add saves a machine by name with the command line
 * that reaches it; ls lists them; rm removes one. relay is the program of
 * the broker of a process on a machine (shim_relay.c), and serve --protocol
 * tells a machine's check which protocol an installed backmux speaks. */

static const char usage[] =
    "usage: backmux remote add <name> -- <command>...\n"
    "       backmux remote ls\n"
    "       backmux remote rm <name>\n";

static int list(const char *home) {
    struct backmux_remote machines[BACKMUX_REMOTE_MAX];
    int n = backmux_remotes_read(home, machines, BACKMUX_REMOTE_MAX);
    if (n < 0) {
        fprintf(stderr, "backmux: error: cannot read the remote machines: %s\n", strerror(errno));
        return 1;
    }
    if (n == 0) {
        printf("No remote machines. Add one with: backmux remote add NAME -- ssh HOST\n");
        return 0;
    }
    int width = 4;
    for (int i = 0; i < n; i++)
        if ((int)strlen(machines[i].name) > width) width = (int)strlen(machines[i].name);
    /* SYSTEM is what the machine said at the last launch there; none is asked here. */
    char systems[BACKMUX_REMOTE_MAX][64];
    int sw = 6;
    for (int i = 0; i < n; i++) {
        struct remote_system sys;
        if (remote_remembered(home, &machines[i], &sys) != 0) snprintf(systems[i], sizeof(systems[i]), "not checked");
        else if (sys.kind == REMOTE_KIND_SSH) snprintf(systems[i], sizeof(systems[i]), "plain ssh");
        else snprintf(systems[i], sizeof(systems[i]), "%s %s%s", sys.os, sys.arch, sys.kind == REMOTE_KIND_INSTALLED ? ", installed" : "");
        if ((int)strlen(systems[i]) > sw) sw = (int)strlen(systems[i]);
    }
    printf("%-*s  %-*s  %s\n", width, "NAME", sw, "SYSTEM", "COMMAND");
    for (int i = 0; i < n; i++) printf("%-*s  %-*s  %s\n", width, machines[i].name, sw, systems[i], machines[i].command);
    return 0;
}

int backmux_cmd_remote_action(const struct backmux_invocation *inv, const struct backmux_store *store, int argc,
                              char **argv) {
    (void)inv;
    if (argc == 2 && !strcmp(argv[0], "serve") && !strcmp(argv[1], "--protocol")) {
        printf("%d\n", REMOTE_PROTOCOL);
        return 0;
    }
    if (argc >= 1 && !strcmp(argv[0], "relay")) return backmux_remote_relay(store, argc - 1, argv + 1);
    const char *home = getenv("HOME");
    if (!home || !*home) {
        fprintf(stderr, "backmux: error: HOME is not set\n");
        return 1;
    }
    if (argc == 1 && (!strcmp(argv[0], "ls") || !strcmp(argv[0], "list"))) return list(home);
    if (argc == 2 && !strcmp(argv[0], "rm")) {
        struct backmux_remote found;
        int have = backmux_remote_find(home, argv[1], &found);
        if (have != 0) {
            fprintf(stderr, have > 0 ? "backmux: error: no remote machine is named %s\n"
                                     : "backmux: error: cannot read the remote machines (%s)\n",
                    have > 0 ? argv[1] : strerror(errno));
            return have > 0 ? 6 : 1;
        }
        if (backmux_remote_put(home, argv[1], 0, NULL) != 0) {
            fprintf(stderr, "backmux: error: cannot save the settings: %s\n", strerror(errno));
            return 1;
        }
        remote_forget(home, argv[1]);
        printf("Removed remote machine %s.\n", argv[1]);
        return 0;
    }
    if (argc >= 3 && !strcmp(argv[0], "add")) {
        if (backmux_remote_put(home, argv[1], argc - 2, argv + 2) != 0) {
            int err = errno;
            if (err == EINVAL)
                fprintf(stderr, "backmux: error: %s is not a valid name: use letters, digits, '-' and '_'\n", argv[1]);
            else if (err == ENOSPC)
                fprintf(stderr, "backmux: error: %d remote machines are configured, the most there can be\n", BACKMUX_REMOTE_MAX);
            else fprintf(stderr, "backmux: error: cannot save the settings: %s\n", strerror(err));
            return err == EINVAL ? BACKMUX_EXIT_USAGE : 1;
        }
        remote_forget(home, argv[1]);
        printf("Saved remote machine %s. Start a terminal there with: backmux -dt --host %s\n", argv[1], argv[1]);
        return 0;
    }
    fputs(usage, stderr);
    return BACKMUX_EXIT_USAGE;
}
