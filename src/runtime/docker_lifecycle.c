/* Docker-style lifecycle commands use the same identity checks as native end. */
#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/core.h"
#include "backmux/console.h"
#include "backmux/platform.h"
#include "backmux/runtime.h"
#include "backmux/runtime_internal.h"
#include "backmux/store.h"
#include <limits.h>

static int signal_number(const char *value) {
    static const struct { const char *name; int number; } names[] = {
        {"HUP", SIGHUP}, {"INT", SIGINT}, {"QUIT", SIGQUIT}, {"ILL", SIGILL},
        {"TRAP", SIGTRAP}, {"ABRT", SIGABRT}, {"BUS", SIGBUS}, {"FPE", SIGFPE},
        {"KILL", SIGKILL}, {"USR1", SIGUSR1}, {"SEGV", SIGSEGV}, {"USR2", SIGUSR2},
        {"PIPE", SIGPIPE}, {"ALRM", SIGALRM}, {"TERM", SIGTERM}, {"CHLD", SIGCHLD},
        {"CONT", SIGCONT}, {"STOP", SIGSTOP}, {"TSTP", SIGTSTP}, {"TTIN", SIGTTIN},
        {"TTOU", SIGTTOU}, {"URG", SIGURG}, {"XCPU", SIGXCPU}, {"XFSZ", SIGXFSZ},
        {"VTALRM", SIGVTALRM}, {"PROF", SIGPROF}, {"WINCH", SIGWINCH},
        {"IO", SIGIO}, {"SYS", SIGSYS},
    };
    if (!strncasecmp(value, "SIG", 3)) value += 3;
    for (size_t i = 0; i < sizeof(names) / sizeof(names[0]); i++)
        if (!strcasecmp(value, names[i].name)) return names[i].number;
    char *end;
    errno = 0;
    long sig = strtol(value, &end, 10);
    return *value && !*end && !errno && sig > 0 && sig < NSIG ? (int)sig : -1;
}

struct lifecycle_opts {
    int signal, timeout;
    bool attaching, input;
    const struct backmux_publication *publication;
    bool *already_running;
    const char *execution;
    bool *inactive;
};

static int parse(const char *verb, int argc, char **argv, struct lifecycle_opts *opts) {
    bool start = !strcmp(verb, "start"), kill = !strcmp(verb, "kill"), literal = false;
    int n = 0;
    for (int i = 0; i < argc; i++) {
        char *a = argv[i];
        if (!literal && !strcmp(a, "--")) { literal = true; continue; }
        if (!literal && a[0] == '-' && a[1]) {
            if (!strcmp(a, "-h") || !strcmp(a, "--help")) return -BACKMUX_RC_SHOW_HELP;
            if (start && (!strcmp(a, "--attach") || !strcmp(a, "-a"))) opts->attaching = true;
            else if (start && (!strcmp(a, "--interactive") || !strcmp(a, "-i"))) opts->input = true;
            else if (start && (!strcmp(a, "-ai") || !strcmp(a, "-ia"))) opts->attaching = opts->input = true;
            else if (!start && (!strcmp(a, "-s") || !strcmp(a, "--signal") || !strncmp(a, "--signal=", 9))) {
                const char *eq = strchr(a, '=');
                const char *value = eq ? eq + 1 : ++i < argc ? argv[i] : NULL;
                if (!value || (opts->signal = signal_number(value)) < 0) goto invalid;
            } else if (!start && !kill && (!strcmp(a, "-t") || !strcmp(a, "--timeout") ||
                       !strcmp(a, "--time") || !strncmp(a, "--timeout=", 10) || !strncmp(a, "--time=", 7))) {
                const char *eq = strchr(a, '=');
                const char *value = eq ? eq + 1 : ++i < argc ? argv[i] : NULL;
                char *end;
                errno = 0;
                long seconds = value ? strtol(value, &end, 10) : -2;
                if (!value || !*value || *end || errno || seconds < -1 || seconds > (INT_MAX - 1000) / 1000)
                    goto invalid;
                opts->timeout = seconds < 0 ? -1 : (int)seconds * 1000;
            } else {
                goto invalid;
            }
        } else {
            argv[n++] = a;
        }
        continue;
invalid:
        fprintf(stderr, "backmux %s: invalid option or value '%s'\n", verb, a);
        return -BACKMUX_EXIT_USAGE;
    }
    if (!n || ((opts->attaching || opts->input) && n != 1)) {
        fprintf(stderr, "backmux %s: specify targets and use attachment options with a single target\n", verb);
        return -BACKMUX_EXIT_USAGE;
    }
    return n;
}

static int act(const struct backmux_invocation *inv, const struct backmux_store *user_store,
               const struct backmux_store *system_store, const char *verb, const char *token,
               const struct lifecycle_opts *opts, bool print_cmd, const struct backmux_resolved_target *target) {
    bool start = !strcmp(verb, "start"), restart = !strcmp(verb, "restart"), kill = !strcmp(verb, "kill");
    bool loaded = false;
    if (restart && !target->requires_root && backmux_refresh_terminal(target->store.record_dir, target->id) != 0) {
        fprintf(stderr, "backmux restart: %s: could not retain the terminal configuration\n", token);
        return 1;
    }
    struct backmux_run_record r;
    char path[BACKMUX_PATH_MAX], boot[128];
    int rc = backmux_load_target_record(target, false, &r, path, sizeof(path), &loaded);
    if (!loaded) return rc;
    if (opts->execution && (strcmp(r.id, target->id) || strcmp(r.execution_id, opts->execution))) {
        backmux_free_run_record(&r);
        fprintf(stderr, "backmux: %s changed execution before signal delivery\n", target->id);
        return BACKMUX_SIGNAL_CHANGED;
    }
    bool diagnosed = false;
    enum run_state state = backmux_eval_state(&r, backmux_boot_id_or_null(boot));
    if (start && state == STATE_RUNNING) {
        if (opts->publication) {
            *opts->already_running = true;
            opts->publication->publish(opts->publication->context, &r, backmux_call_records_exit(&r));
        } else if (opts->attaching || opts->input)
            rc = r.has_console ? backmux_cmd_console_action(inv, user_store, system_store, token) :
                                 backmux_cmd_tail_action(inv, user_store, system_store, token);
    } else {
        bool ended = state == STATE_EXITED || state == STATE_FAILED || state == STATE_CREATED;
        if (!strcmp(verb, "end") && state == STATE_STALE) ended = true;
        if (opts->inactive) *opts->inactive = ended;
        if (kill && ended) {
            if (state == STATE_EXITED || state == STATE_FAILED)
                fprintf(stderr, "backmux kill: %s: process is not running (already exited; see 'backmux help delete' to remove the record)\n", token);
            else
                fprintf(stderr, "backmux kill: %s: process is not running\n", token);
            diagnosed = true;
            rc = 1;
        } else if (!start && !restart && (print_cmd || !ended)) {
            bool done = false;
            rc = backmux_signal_one_timeout(&target->store, target->id, r.execution_id, opts->signal,
                                         kill ? BACKMUX_SIGNAL_NOW : BACKMUX_SIGNAL_GRACE, print_cmd, opts->timeout, &done);
            if (opts->inactive && done) *opts->inactive = true;
            if (kill && (done || ended) && rc == 0) {
                fprintf(stderr, "backmux kill: %s: process is not running (already exited; see 'backmux help delete' to remove the record)\n", token);
                diagnosed = true;
                rc = 1;
            }
        }
        if (!rc && (start || restart))
            rc = backmux_start_retained(inv, &target->store, &r, opts->attaching || opts->input,
                                     restart ? opts->signal : 0, opts->timeout, opts->publication);
        else if (!rc && !print_cmd)
            backmux_auto_remove_settle(&target->store, target->id, r.execution_id, 3000);
    }
    if (rc && restart && r.auto_remove) backmux_auto_remove_settle(&target->store, target->id, r.execution_id, 2000);
    backmux_free_run_record(&r);
    if (!rc && !print_cmd && !opts->attaching && !opts->input && !opts->publication && !opts->execution) puts(token);
    if (rc && !start && !restart && !diagnosed) fprintf(stderr, "backmux %s: %s: operation failed\n", verb, token);
    return rc;
}

static struct lifecycle_opts defaults(const char *verb) {
    return (struct lifecycle_opts){.signal = !strcmp(verb, "kill") ? SIGKILL : SIGTERM, .timeout = 10000};
}

int backmux_terminate_resolved(const struct backmux_invocation *inv, const struct backmux_resolved_target *target,
                               const char *execution, const char *verb, bool *inactive) {
    struct lifecycle_opts opts = defaults(verb);
    if (!strcmp(verb, "end")) {
        opts.signal = BACKMUX_SIG_END;
        opts.timeout = STOP_TIMEOUT_MS;
    }
    opts.execution = execution;
    opts.inactive = inactive;
    return act(inv, NULL, NULL, verb, target->id, &opts, false, target);
}

int backmux_start_resolved(const struct backmux_invocation *inv, const struct backmux_resolved_target *target,
                           bool restart, const struct backmux_publication *publication, bool *already_running) {
    const char *verb = restart ? "restart" : "start";
    struct lifecycle_opts opts = defaults(verb);
    opts.publication = publication;
    opts.already_running = already_running;
    return act(inv, NULL, NULL, verb, target->id, &opts, false, target);
}

int backmux_cmd_docker_lifecycle(const struct backmux_invocation *inv, const struct backmux_store *user_store,
                              const struct backmux_store *system_store, const char *verb,
                              int argc, char **argv, bool print_cmd) {
    struct lifecycle_opts opts = defaults(verb);
    int n = parse(verb, argc, argv, &opts);
    if (n < 0) return -n;
    struct backmux_invocation quiet = *inv;
    quiet.quiet = true;
    backmux_console_set_no_stdin(opts.attaching && !opts.input);
    int result = 0;
    for (int i = 0; i < n; i++) {
        struct backmux_resolved_target target;
        bool found = false;
        int rc = backmux_resolve_single(&quiet, user_store, system_store, "inspect", verb, argv[i], &target, &found);
        if (found) rc = act(&quiet, user_store, system_store, verb, argv[i], &opts, print_cmd, &target);
        if (rc && !result) result = rc;
    }
    return result;
}
