/* cli/run_options.c - the launch options (-d, -t, --name, --host, -e,
 * --size, --restart, ...): one argument at a time into cli_run_options, and
 * from there into the runtime's start options. */
#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/app.h"
#include "backmux/cli.h"
#include "backmux/runtime.h"
#include "backmux/core.h"
#include "backmux/sandbox.h"
#include "launch_values.h"
#include "run_options.h"

static int append_str_opt(const char *value, char ***list, int *count) {
    if (!value) return BACKMUX_EXIT_USAGE;
    char **next = realloc(*list, (size_t)(*count + 2) * sizeof(char *));
    if (!next) return 1;
    *list = next;
    (*list)[*count] = strdup(value);
    if (!(*list)[*count]) return 1;
    (*list)[++(*count)] = NULL;
    return 0;
}

void cli_free_run_options(struct cli_run_options *run) {
    if (!run) return;
    backmux_free_argv_alloc(run->env, run->envc);
    backmux_free_argv_alloc(run->secrets, run->secretc);
    backmux_free_argv_alloc(run->sandbox_mounts, run->sandbox_mountc);
    backmux_free_argv_alloc(run->sandbox_tmpfs, run->sandbox_tmpfsc);
    backmux_free_argv_alloc(run->sandbox_ports, run->sandbox_portc);
    memset(run, 0, sizeof(*run));
}

struct backmux_start_options cli_start_options_from_run(const struct cli_run_options *run,
                                                        bool tail,
                                                        bool console_mode,
                                                        bool interactive_stdin,
                                                        int argc,
                                                        char **argv) {
    return (struct backmux_start_options){
        .tail = tail,
        .console_mode = console_mode,
        .auto_remove = run->auto_remove,
        .wait = run->wait,
        .interactive_stdin = interactive_stdin,
        .argc = argc,
        .argv = argv,
        .run_name = run->name,
        .envc = run->envc,
        .env = run->env,
        .secretc = run->secretc,
        .secrets = run->secrets,
        .restart_policy = run->restart_policy[0] ? run->restart_policy : NULL,
        .restart_delay_seconds = run->restart_delay_seen ? run->restart_delay_seconds : BACKMUX_RESTART_BACKOFF,
        .size_cols = run->size_cols,
        .size_rows = run->size_rows,
        .host = run->host,
        .sandbox = run->sandbox,
        .sandbox_read_only = run->sandbox_read_only,
        .sandbox_network = run->sandbox_network,
        .sandbox_mountc = run->sandbox_mountc,
        .sandbox_mounts = run->sandbox_mounts,
        .sandbox_tmpfsc = run->sandbox_tmpfsc,
        .sandbox_tmpfs = run->sandbox_tmpfs,
        .sandbox_portc = run->sandbox_portc,
        .sandbox_ports = run->sandbox_ports,
        .policy = run->policy,
    };
}

static bool parse_docker_run_flag(const char *arg,
                                  bool *detach,
                                  bool *wait,
                                  bool *interactive,
                                  bool *tty) {
    if (!arg || arg[0] != '-') return false;
    if (!strcmp(arg, "-d") || !strcmp(arg, "--detach")) {
        *detach = true;
        return true;
    }
    if (!strcmp(arg, "-w") || !strcmp(arg, "--wait")) {
        *wait = true;
        return true;
    }
    if (!strcmp(arg, "-i") || !strcmp(arg, "--interactive")) {
        *interactive = true;
        return true;
    }
    if (!strcmp(arg, "-t") || !strcmp(arg, "--tty")) {
        *tty = true;
        return true;
    }
    /* Clusters of the boolean short flags: -it, -dt, -dw, -dit, ... */
    if (arg[1] && arg[1] != '-' && arg[2] && strspn(arg + 1, "ditw") == strlen(arg + 1)) {
        for (const char *p = arg + 1; *p; p++) {
            if (*p == 'd') *detach = true;
            else if (*p == 'w') *wait = true;
            else if (*p == 'i') *interactive = true;
            else *tty = true;
        }
        return true;
    }
    return false;
}

/* ---- launch options: one table drives both spellings of every value flag ---- */

enum run_opt_id { OPT_NAME, OPT_HOST, OPT_ENV, OPT_ENV_FILE, OPT_SECRET, OPT_DETACH_KEYS, OPT_CHAT_KEY, OPT_RESTART, OPT_RESTART_DELAY, OPT_VOLUME, OPT_TMPFS, OPT_NETWORK, OPT_PUBLISH, OPT_POLICY };

/* Rows with eq_form accept both --flag value and --flag=value. */
static const struct run_value_opt {
    const char *shortf;
    const char *longf;
    bool eq_form;
    enum run_opt_id id;
} run_value_opts[] = {
    {NULL, "--name", true, OPT_NAME},
    {NULL, "--host", true, OPT_HOST},
    {"-e", "--env", true, OPT_ENV},
    {NULL, "--env-file", true, OPT_ENV_FILE},
    {NULL, "--secret", true, OPT_SECRET},
    {NULL, "--detach-keys", true, OPT_DETACH_KEYS},
    {NULL, "--chat-key", true, OPT_CHAT_KEY},
    {NULL, "--restart", true, OPT_RESTART},
    {NULL, "--restart-delay", true, OPT_RESTART_DELAY},
    {"-v", "--volume", true, OPT_VOLUME},
    {NULL, "--tmpfs", true, OPT_TMPFS},
    {NULL, "--network", true, OPT_NETWORK},
    {NULL, "--net", true, OPT_NETWORK},
    {"-p", "--publish", true, OPT_PUBLISH},
    {NULL, "--policy", true, OPT_POLICY},
};

/* Command names take precedence over process names at the top level.
 * Reject new names that would prevent recall by name; existing records
 * are unaffected. */
bool bm_process_name_reserved(const char *name) {
    return name && (!strcmp(name, "all") || !strcmp(name, "run") || backmux_cli_command_is_parser_owned(name));
}

int cli_refuse_verb_name(const char *name) {
    if (!bm_process_name_reserved(name)) return 0;
    /* "all" too: list all and purge all would make a process named so
     * ambiguous. */
    if (name && (!strcmp(name, "all") || !strcmp(name, "run"))) {
        fprintf(stderr, "backmux: error: '%s' is reserved (%s); choose another name\n", name,
                !strcmp(name, "all") ? "backmux list all, backmux purge all" : "backmux run launches a program");
        return BACKMUX_EXIT_USAGE;
    }
    fprintf(stderr, "backmux: error: '%s' is a backmux command and cannot be used as a process name\n",
            name);
    return BACKMUX_EXIT_USAGE;
}

static int apply_run_value_opt(enum run_opt_id id, const char *value, struct cli_run_options *run) {
    switch (id) {
    case OPT_NAME:
        if (cli_refuse_verb_name(value) != 0) return BACKMUX_EXIT_USAGE;
        run->name = value;
        return 0;
    case OPT_HOST:
        run->host = value;
        return 0;
    case OPT_ENV:
        return cli_append_env_assignment(value, &run->env, &run->envc);
    case OPT_ENV_FILE:
        return cli_append_env_file(value, &run->env, &run->envc);
    case OPT_SECRET: {
        const char *eq = value ? strchr(value, '=') : NULL;
        if (!eq || eq == value || !eq[1]) {
            fprintf(stderr, "backmux: error: --secret requires ENV=NAME\n");
            return BACKMUX_EXIT_USAGE;
        }
        return cli_append_env_assignment(value, &run->secrets, &run->secretc);
    }
    case OPT_DETACH_KEYS:
        return cli_configure_detach_keys_option(value);
    case OPT_CHAT_KEY:
        /* The attach client owns the chat overlay and its shortcut. */
        (void)value;
        fprintf(stderr, "backmux: error: --chat-key is not supported; press Ctrl-Space c while attached to open chat\n");
        return BACKMUX_EXIT_USAGE;
    case OPT_RESTART:
        return cli_parse_restart_policy_arg(value, run->restart_policy);
    case OPT_RESTART_DELAY: {
        int rc = cli_parse_restart_delay_arg(value, &run->restart_delay_seconds);
        if (rc == 0) run->restart_delay_seen = true;
        return rc;
    }
    case OPT_VOLUME:
        return append_str_opt(value, &run->sandbox_mounts, &run->sandbox_mountc);
    case OPT_TMPFS:
        return append_str_opt(value, &run->sandbox_tmpfs, &run->sandbox_tmpfsc);
    case OPT_NETWORK:
        run->sandbox_network = value;
        return 0;
    case OPT_PUBLISH:
        return append_str_opt(value, &run->sandbox_ports, &run->sandbox_portc);
    case OPT_POLICY:
        if (!value || !value[0]) {
            fprintf(stderr, "backmux: error: --policy requires a non-empty policy name\n");
            return BACKMUX_EXIT_USAGE;
        }
        run->policy = value;
        return 0;
    }
    return 1;
}

int cli_validate_sandbox_options(const struct cli_run_options *run) {
    if (!run) return 0;
    if ((run->sandbox || (run->policy && run->policy[0])) && run->host && run->host[0]) {
        fprintf(stderr, "backmux: error: %s cannot be combined with --host yet\n",
                run->sandbox ? "--sandbox" : "--policy");
        return BACKMUX_EXIT_USAGE;
    }
    if (!run->sandbox) {
        if (run->policy) return 0;
        if (run->sandbox_mountc > 0) {
            fprintf(stderr,
                    "backmux: error: Backmux is not containerized and does not mount or remap volumes; pass host paths directly or use --sandbox to enable isolation\n");
            return BACKMUX_EXIT_USAGE;
        }
        if (run->sandbox_read_only) {
            fprintf(stderr, "backmux: error: --read-only requires --sandbox; use --sandbox to enable isolation\n");
            return BACKMUX_EXIT_USAGE;
        }
        if (run->sandbox_tmpfsc > 0) {
            fprintf(stderr, "backmux: error: --tmpfs requires --sandbox; use --sandbox to enable isolation\n");
            return BACKMUX_EXIT_USAGE;
        }
        if (run->sandbox_network) {
            fprintf(stderr, "backmux: error: --network requires --sandbox; use --sandbox to enable isolation\n");
            return BACKMUX_EXIT_USAGE;
        }
        if (run->sandbox_portc > 0) {
            fprintf(stderr,
                    "backmux: error: Backmux is not containerized and does not publish or forward ports; listening ports are observed automatically and shown in `backmux ps` (use --sandbox to enable isolation)\n");
            return BACKMUX_EXIT_USAGE;
        }
        return 0;
    }
    if (run->host && run->host[0]) {
        fprintf(stderr, "backmux: error: --sandbox cannot be combined with --host yet\n");
        return BACKMUX_EXIT_USAGE;
    }
    char err[256] = {0};
    for (int i = 0; i < run->sandbox_mountc; i++) {
        if (backmux_sandbox_parse_mount(run->sandbox_mounts[i], NULL, err, sizeof(err)) != 0) {
            fprintf(stderr, "backmux: error: %s\n", err);
            return BACKMUX_EXIT_USAGE;
        }
    }
    for (int i = 0; i < run->sandbox_tmpfsc; i++) {
        if (backmux_sandbox_validate_tmpfs(run->sandbox_tmpfs[i], err, sizeof(err)) != 0) {
            fprintf(stderr, "backmux: error: %s\n", err);
            return BACKMUX_EXIT_USAGE;
        }
    }
    if (run->sandbox_network &&
        backmux_sandbox_validate_network(run->sandbox_network, err, sizeof(err)) != 0) {
        fprintf(stderr, "backmux: error: %s\n", err);
        return BACKMUX_EXIT_USAGE;
    }
    for (int i = 0; i < run->sandbox_portc; i++) {
        if (backmux_sandbox_parse_port(run->sandbox_ports[i], NULL, err, sizeof(err)) != 0) {
            fprintf(stderr, "backmux: error: %s\n", err);
            return BACKMUX_EXIT_USAGE;
        }
    }
    if (run->sandbox_portc > 0 && run->sandbox_network && strcmp(run->sandbox_network, "host") == 0) {
        fprintf(stderr, "backmux: error: -p/--publish cannot be combined with --network host\n");
        return BACKMUX_EXIT_USAGE;
    }
    return 0;
}

int cli_parse_run_options(int argc,
                             char **argv,
                             int *index,
                             struct cli_run_options *run,
                             bool *tail,
                             bool *console_mode,
                             bool *parsed) {
    const char *arg = argv[*index];
    *parsed = true;
    if (parse_docker_run_flag(arg, &run->detach, &run->wait, &run->interactive, &run->tty)) {
        if (run->tty) *console_mode = true;
        (*index)++;
        return 0;
    }
    /* -P/--publish-all requires container image EXPOSE metadata. */
    if (!strcmp(arg, "-P") || !strcmp(arg, "--publish-all")) {
        fprintf(stderr,
                "backmux: error: Backmux is not containerized and does not publish or forward ports; listening ports are observed automatically and shown in `backmux ps` (use --sandbox -p HOSTPORT:PORT to forward specific ports)\n");
        return BACKMUX_EXIT_USAGE;
    }
    if (!strcmp(arg, "--privileged")) {
        /* Rejected, never remapped (docs/docker-familiarity-contract.md). */
        fprintf(stderr,
                "backmux: error: --privileged is not supported; backmux launches with the invoker's rights.\n"
                "  To start a process in the root-managed store, run backmux as root (or with sudo).\n");
        return BACKMUX_EXIT_USAGE;
    }
    if (!strcmp(arg, "--cap-add") || !strncmp(arg, "--cap-add=", 10) ||
        !strcmp(arg, "--cap-drop") || !strncmp(arg, "--cap-drop=", 11)) {
        /* Linux capability management is outside the launch interface. */
        fprintf(stderr,
                "backmux: error: %s is not supported; backmux does not manage capabilities.\n"
                "  Constrain the command itself instead, e.g. via capsh or systemd-run.\n",
                arg);
        return BACKMUX_EXIT_USAGE;
    }
    for (size_t i = 0; i < sizeof(run_value_opts) / sizeof(run_value_opts[0]); i++) {
        const struct run_value_opt *opt = &run_value_opts[i];
        size_t longn = strlen(opt->longf);
        int rc;
        if ((opt->shortf && !strcmp(arg, opt->shortf)) || !strcmp(arg, opt->longf)) {
            if (*index + 1 >= argc) {
                fprintf(stderr, "usage: backmux [flags] <cmd|id|name> [args...]\n");
                return BACKMUX_EXIT_USAGE;
            }
            rc = apply_run_value_opt(opt->id, argv[*index + 1], run);
            if (rc != 0) return rc;
            *index += 2;
            return 0;
        }
        if (opt->eq_form && !strncmp(arg, opt->longf, longn) && arg[longn] == '=') {
            rc = apply_run_value_opt(opt->id, arg + longn + 1, run);
            if (rc != 0) return rc;
            (*index)++;
            return 0;
        }
    }
    if (!strcmp(arg, "--size") || !strncmp(arg, "--size=", 7)) {
        /* --size COLS ROWS (or COLSxROWS, or --size=...): the same grammar
         * and bounds as backmux resize and the saved detach-size. */
        bool eq = arg[6] == '=';
        int at = eq ? *index : *index + 1;
        const char *first = eq ? arg + 7 : (at < argc ? argv[at] : NULL);
        const char *second = at + 1 < argc ? argv[at + 1] : NULL;
        char why[160];
        int used = backmux_parse_term_size(first, second, &run->size_cols, &run->size_rows, why, sizeof(why));
        if (used < 0) {
            fprintf(stderr, "backmux: error: --size: %s\n", why);
            return BACKMUX_EXIT_USAGE;
        }
        *index = at + used;
        return 0;
    }
    if (!strcmp(arg, "--rm")) {
        run->auto_remove = true;
        (*index)++;
        return 0;
    }
    if (!strcmp(arg, "--agent")) {
        run->agent = true;
        (*index)++;
        return 0;
    }
    if (!strcmp(arg, "--tail") || !strcmp(arg, "-f")) {
        *tail = true;
        run->tail_flag = true;
        (*index)++;
        return 0;
    }
    if (!strcmp(arg, "--console")) {
        *console_mode = true;
        (*index)++;
        return 0;
    }
    if (!strcmp(arg, "--sandbox")) {
        run->sandbox = true;
        (*index)++;
        return 0;
    }
    if (!strcmp(arg, "--read-only")) {
        run->sandbox_read_only = true;
        (*index)++;
        return 0;
    }
    *parsed = false;
    return 0;
}
