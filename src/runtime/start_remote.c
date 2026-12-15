#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/core.h"
#include "backmux/store.h"
#include "backmux/platform.h"
#include "backmux/console.h"
#include "backmux/runtime.h"
#include "backmux/runtime_internal.h"
#include "backmux/remote.h"
#include "remote_internal.h"
#include "remote_builds.h"

/* runtime/start_remote.c - a launch with --host NAME: the process runs on
 * that configured machine, and everything Backmux keeps for it is here. It
 * is a terminal here, with a broker, a record, a log and a recording, so
 * attach, peek, send, wait, end and the terminal reach it as any other.
 * What the broker runs depends on the machine (remote_probe.c): the relay
 * to a shim there, or a plain ssh session. */

static int refuse(const char *fmt, const char *arg);

int remote_put_quoted(char *dst, size_t n, size_t *at, const char *word) {
    bool plain = *word != '\0';
    for (const char *c = word; *c && plain; c++)
        plain = isalnum((unsigned char)*c) || strchr("_./:=@%+,-", *c);
    for (const char *c = plain ? word : "'"; *c; c++) {
        if (*at + 1 >= n) return -1;
        dst[(*at)++] = *c;
    }
    if (!plain) {
        for (const char *c = word; *c; c++) {
            const char *piece = *c == '\'' ? "'\\''" : NULL;
            size_t len = piece ? 4 : 1;
            if (*at + len + 1 >= n) return -1;
            if (piece) memcpy(dst + *at, piece, len);
            else dst[*at] = *c;
            *at += len;
        }
        if (*at + 1 >= n) return -1;
        dst[(*at)++] = '\'';
    }
    dst[*at] = '\0';
    return 0;
}

/* A machine that is not identified: the process is a plain ssh session, a
 * terminal here whose program is the machine's command, recorded here as
 * any terminal is. With a program to run there, it is one more word, and -t
 * after ssh gives it a terminal there; without one, the command alone opens
 * a login shell. The record keeps the command as given, so a relaunch asks
 * the machine again what it is. */
static int start_plain(const struct backmux_invocation *inv, const struct backmux_store *store,
                       const struct backmux_start_options *opts, char **transport, int tn) {
    bool login = opts->argc == 1 && !strcmp(opts->argv[0], "$SHELL");
    char line[8192];
    size_t at = 0;
    line[0] = '\0';
    for (int i = 0; !login && i < opts->argc; i++) {
        if (i && at + 2 < sizeof(line)) {
            line[at++] = ' ';
            line[at] = '\0';
        }
        if (remote_put_quoted(line, sizeof(line), &at, opts->argv[i]) != 0) return refuse("the command for %s is too long", opts->host);
    }
    char **argv = calloc((size_t)tn + 3, sizeof(*argv));
    if (!argv) return 1;
    int n = 0;
    bool tty_added = login;
    for (int i = 0; i < tn; i++) {
        argv[n++] = transport[i];
        const char *base = strrchr(transport[i], '/');
        if (!tty_added && !strcmp(base ? base + 1 : transport[i], "ssh")) argv[n++] = "-t", tty_added = true;
    }
    if (!login) argv[n++] = line;
    struct backmux_start_options plain = *opts;
    plain.host = NULL;
    plain.shown_host = opts->host;
    plain.exec_argc = n, plain.exec_argv = argv;
    int rc = backmux_perform_start_options(inv, store, &plain);
    free(argv);
    return rc;
}

/* A machine this build has a shim for: the process runs there under the
 * shim, and the broker's program is the relay (shim_relay.c). The record
 * keeps the command as given. */
static int start_shim(const struct backmux_invocation *inv, const struct backmux_store *store,
                      const struct backmux_start_options *opts) {
    char self[BACKMUX_PATH_MAX];
    if (backmux_resolve_self_executable_path("backmux", self, sizeof(self)) != 0) {
        fprintf(stderr, "backmux: error: cannot find this program's own file to run the relay: %s\n", strerror(errno));
        return 1;
    }
    /* The variables the launch set go to the process there: the relay is
     * given their names, and finds their values in its own environment. */
    char names[4096] = "";
    size_t used = 0;
    for (int i = 0; i < opts->envc; i++) {
        size_t len = strcspn(opts->env[i], "=");
        if (len && used + len + 2 < sizeof(names)) {
            used += (size_t)snprintf(names + used, sizeof(names) - used, "%s%.*s", used ? "," : "", (int)len, opts->env[i]);
        }
    }
    for (int i = 0; i < opts->secretc; i++) {
        size_t len = strcspn(opts->secrets[i], "=");
        if (len && used + len + 2 < sizeof(names)) {
            used += (size_t)snprintf(names + used, sizeof(names) - used, "%s%.*s", used ? "," : "", (int)len, opts->secrets[i]);
        }
    }
    char **argv = calloc((size_t)opts->argc + 8, sizeof(*argv));
    if (!argv) return 1;
    int n = 0;
    argv[n++] = self, argv[n++] = "remote", argv[n++] = "relay";
    if (names[0]) argv[n++] = "--env-names", argv[n++] = names;
    if (opts->restart_signal) argv[n++] = "--fresh"; /* restart: a process running there ends first */
    argv[n++] = (char *)opts->host, argv[n++] = "--";
    for (int i = 0; i < opts->argc; i++) argv[n++] = opts->argv[i];
    struct backmux_start_options shim = *opts;
    shim.host = NULL;
    shim.shown_host = opts->host;
    shim.exec_argc = n, shim.exec_argv = argv;
    shim.relay = true;
    int rc = backmux_perform_start_options(inv, store, &shim);
    free(argv);
    return rc;
}

static int refuse(const char *fmt, const char *arg) {
    fprintf(stderr, "backmux: error: ");
    fprintf(stderr, fmt, arg);
    fputc('\n', stderr);
    return BACKMUX_EXIT_USAGE;
}

int backmux_start_remote(const struct backmux_invocation *inv, const struct backmux_store *store,
                         const struct backmux_start_options *opts) {
    if (opts->sandbox || (opts->policy && opts->policy[0]))
        return refuse("%s cannot be combined with --host yet", opts->sandbox ? "--sandbox" : "--policy");
    char home_buf[BACKMUX_PATH_MAX];
    const char *home = backmux_home_dir(home_buf, sizeof(home_buf));
    struct backmux_remote machine;
    char now[ALIAS_MAX_LEN + 1]; /* a name from before backmux remote rename */
    int found = home ? backmux_remote_find(home, opts->host, &machine) : -1;
    if (found == 1 && backmux_link_renamed(store, opts->host, now, sizeof(now))) found = backmux_remote_find(home, now, &machine);
    if (found != 0)
        return refuse(found > 0 ? "no remote machine is named %s (backmux remote ls lists them)" : "cannot read the remote machines (%s)",
                      found > 0 ? opts->host : strerror(errno));
    if (!opts->console_mode || opts->restart_policy || opts->wait || opts->auto_remove || opts->shell)
        return refuse("%s runs a terminal: use -dt, or -t to attach (no --restart, -w, --rm or backmux shell)", "--host");
    if (inv && inv->euid_root) return refuse("%s runs a process as the person the machine's command logs in as: run it without sudo", "--host");
    char **transport = NULL;
    int tn = 0;
    if (backmux_split_words(machine.command, &transport, &tn) != 0 || tn == 0)
        return refuse("the command for %s cannot be read: check it with backmux remote ls", opts->host);
    struct remote_system sys;
    char why[400];
    if (remote_identify(home, &machine, transport, false, -1, &sys, why, sizeof(why)) != 0) {
        backmux_free_argv_alloc(transport, tn);
        fprintf(stderr, "backmux: error: %s\n", why);
        return 1;
    }
    /* The shim whenever this build carries one for the machine's system,
     * whether backmux is installed there or not, so a launch works the same
     * either way: an installed backmux matters only to a link. */
    bool shim = sys.os[0] && sys.arch[0] && remote_build_for(sys.os, sys.arch) >= 0;
    struct backmux_start_options named = *opts; /* the record names the machine as it is named now */
    named.host = machine.name;
    int rc = shim ? start_shim(inv, store, &named) : start_plain(inv, store, &named, transport, tn);
    backmux_free_argv_alloc(transport, tn);
    return rc;
}

void backmux_remote_unconfirmed(const struct backmux_run_record *r) {
    const char *name = r->has_name ? r->name : r->id;
    fprintf(stderr,
            "backmux: %s: %s has not reported that the process ended; the signal goes there once the machine can be reached\n"
            "  The record shows the process as running until then. While the machine cannot be reached, backmux kill %s stops"
            " waiting, and the record then shows Lost.\n",
            name, r->recipe.has_host ? r->recipe.host : "the machine", name);
}
