/* CLI dispatch, launch-option parsing, and privilege checks.
 * cli/specs.c defines command names, shared options, arity, usage, and help.
 * Commands with specialized arguments also parse them in runtime/. */
#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/cli.h"
#include "backmux/runtime.h"
#include "backmux/access.h"
#include "backmux/console.h"
#include "backmux/store.h"
#include "backmux/platform.h"
#include "backmux/core.h"
#include "launch_values.h"

struct cli_run_options {
    bool tail_flag; /* --tail/-f given: follow a named process's log, never redial it */
    bool detach;
    bool wait;
    bool interactive;
    bool tty;
    bool auto_remove;
    bool agent; /* --agent: the program is an agent harness; chat lists it, now and from now on */
    const char *name;
    char **env;
    int envc;
    char restart_policy[64];
    int restart_delay_seconds;
    bool restart_delay_seen;
    int size_cols, size_rows; /* --size COLS ROWS: 0 = not given */
    bool chat_key_seen;       /* retained field; --chat-key is rejected */
    unsigned char chat_key;
};

static void free_run_options(struct cli_run_options *run) {
    if (!run) return;
    backmux_free_argv_alloc(run->env, run->envc);
    memset(run, 0, sizeof(*run));
}

static struct backmux_start_options start_options_from_run(const struct cli_run_options *run,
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
        .restart_policy = run->restart_policy[0] ? run->restart_policy : NULL,
        .restart_delay_seconds = run->restart_delay_seen ? run->restart_delay_seconds : BACKMUX_RESTART_BACKOFF,
        .size_cols = run->size_cols,
        .size_rows = run->size_rows,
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

enum run_opt_id { OPT_NAME, OPT_ENV, OPT_ENV_FILE, OPT_DETACH_KEYS, OPT_CHAT_KEY, OPT_RESTART, OPT_RESTART_DELAY };

/* Rows with eq_form accept both --flag value and --flag=value. */
static const struct run_value_opt {
    const char *shortf;
    const char *longf;
    bool eq_form;
    enum run_opt_id id;
} run_value_opts[] = {
    {NULL, "--name", true, OPT_NAME},
    {"-e", "--env", true, OPT_ENV},
    {NULL, "--env-file", true, OPT_ENV_FILE},
    {NULL, "--detach-keys", true, OPT_DETACH_KEYS},
    {NULL, "--chat-key", true, OPT_CHAT_KEY},
    {NULL, "--restart", true, OPT_RESTART},
    {NULL, "--restart-delay", true, OPT_RESTART_DELAY},
};

/* Command names take precedence over process names at the top level.
 * Reject new names that would prevent recall by name; existing records
 * are unaffected. */
static int refuse_verb_name(const char *name) {
    /* "all" too: list all and purge all would make a process named so
     * ambiguous. */
    if (name && (!strcmp(name, "all") || !strcmp(name, "run"))) {
        fprintf(stderr, "backmux: error: '%s' is reserved (%s); choose another name\n", name,
                !strcmp(name, "all") ? "backmux list all, backmux purge all" : "backmux run launches a program");
        return BACKMUX_EXIT_USAGE;
    }
    if (!name || !backmux_cli_command_is_parser_owned(name)) return 0;
    fprintf(stderr, "backmux: error: '%s' is a backmux command and cannot be used as a process name\n",
            name);
    return BACKMUX_EXIT_USAGE;
}

static int apply_run_value_opt(enum run_opt_id id, const char *value, struct cli_run_options *run) {
    switch (id) {
    case OPT_NAME:
        if (refuse_verb_name(value) != 0) return BACKMUX_EXIT_USAGE;
        run->name = value;
        return 0;
    case OPT_ENV:
        return cli_append_env_assignment(value, &run->env, &run->envc);
    case OPT_ENV_FILE:
        return cli_append_env_file(value, &run->env, &run->envc);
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
    }
    return 1;
}

static int parse_run_options(int argc,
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
    /* Backmux does not provide container port or filesystem mappings. */
    if (!strcmp(arg, "-p") || !strcmp(arg, "--publish") ||
        !strcmp(arg, "-P") || !strcmp(arg, "--publish-all") ||
        !strncmp(arg, "--publish=", 10)) {
        fprintf(stderr,
                "backmux: error: Backmux is not containerized and does not publish or forward ports; listening ports are observed automatically and shown in `backmux ps`\n");
        return BACKMUX_EXIT_USAGE;
    }
    if (!strcmp(arg, "-v") || !strcmp(arg, "--volume") || !strncmp(arg, "--volume=", 9)) {
        fprintf(stderr,
                "backmux: error: Backmux is not containerized and does not mount or remap volumes; pass host paths directly (prefer absolute paths)\n");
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
    *parsed = false;
    return 0;
}

/* backmux shell with no shell named: $SHELL, else the account's login shell,
 * else /bin/sh. */
static const char *default_shell(char *buf, size_t n) {
    const char *sh = getenv("SHELL");
    if (sh && sh[0] == '/' && access(sh, X_OK) == 0) return sh;
    struct backmux_passwd_entry pw;
    if (backmux_lookup_passwd_by_uid(getuid(), &pw) == 0 && pw.shell[0] == '/' && access(pw.shell, X_OK) == 0 &&
        backmux_checked_snprintf(buf, n, "%s", pw.shell) == 0)
        return buf;
    return "/bin/sh";
}

static const char shell_usage[] =
    "usage: backmux shell [--name NAME] [--size COLS ROWS]\n"
    "                  [-e KEY=VALUE]... [--rm] [shell [args...]]\n";

int backmux_cli_main(int argc, char **argv) {
    /* Bare backmux on a terminal opens the workspace, as backmux shell does;
     * with no terminal, or inside a backmux process, it prints help (docs/shell.md). */
    static char *bare_shell[] = {NULL, "shell", NULL};
    if (argc < 2) {
        const char *in = getenv("BACKMUX_ID");
        if (!isatty(STDIN_FILENO) || !isatty(STDOUT_FILENO) || (in && *in)) return backmux_usage(), 0;
        bare_shell[0] = argv[0], argv = bare_shell, argc = 2;
    }
    const char *workdir = NULL;
    bool create = !strcmp(argv[1], "create"), docker = create || !strcmp(argv[1], "run");
    if (docker) {
        int run_rc = backmux_cli_docker_run_words(argc, argv, &argc, &argv, &workdir);
        if (run_rc) return run_rc;
        if (workdir && chdir(workdir) != 0) {
            fprintf(stderr, "backmux: cannot use working directory %s: %s\n", workdir, strerror(errno));
            return 125;
        }
    }

    int argi = 1;
    bool tail = false;
    bool console_mode = false;
    bool force_raw = false;
    const char *launch_flag = NULL; /* first option restricted to process launches */
    struct cli_run_options run = {0};
    struct backmux_cli_owned_opts oo = {0};

    while (argi < argc) {
        bool parsed_run_option = false;
        const char *token = argv[argi];
        int option_rc = parse_run_options(argc, argv, &argi, &run, &tail, &console_mode, &parsed_run_option);
        if (option_rc != 0) {
            free_run_options(&run);
            return option_rc;
        }
        if (parsed_run_option) {
            /* --detach-keys also applies to attach. */
            if (!launch_flag && strncmp(token, "--detach-keys", 13) != 0) launch_flag = token;
            continue;
        }
        if (!strcmp(argv[argi], "--system")) {
            oo.requested_system = true;
            argi++;
            continue;
        }
        if (!strcmp(argv[argi], "--quiet")) {
            oo.quiet = true;
            argi++;
            continue;
        }
        if (!strcmp(argv[argi], "--")) {
            force_raw = true;
            argi++;
            break;
        }
        break;
    }

    /* Expand unique command and process-name prefixes before dispatch,
     * including the dedicated shell parser. */
    static char short_name[ALIAS_MAX_LEN + 1];
    if (!force_raw && !tail && !run.name && argi < argc &&
        !backmux_cli_command_is_parser_owned(argv[argi])) {
        const char *verbs[64];
        size_t nverbs = backmux_cli_verb_names(verbs, 64);
        const char *verb = NULL;
        int sr = backmux_shorten_word(argv[argi], argi == argc - 1, verbs, nverbs, &verb, short_name, sizeof(short_name));
        if (sr == 6) {
            free_run_options(&run);
            return 6;
        }
        if (sr == 1) argv[argi] = (char *)verb;
        if (sr == 2) argv[argi] = short_name;
    }
    /* Launch commands select the I/O mode: call uses an attached PTY;
     * detach uses a detached PTY; server writes to a log, and accepts -w for
     * exit-code tracking.
     * The first non-option argument is a program, not a retained process. */
    const char *launch_verb = NULL;
    if (argi < argc && !force_raw && !tail &&
        (!strcmp(argv[argi], "call") || !strcmp(argv[argi], "server") ||
         !strcmp(argv[argi], "detach"))) {
        launch_verb = argv[argi++];
        if (run.detach || run.interactive || run.tty || run.wait || console_mode) {
            fprintf(stderr, "backmux: error: -d/-i/-t/-w and --console cannot precede backmux %s; the command selects the launch mode\n",
                    launch_verb);
            free_run_options(&run);
            return BACKMUX_EXIT_USAGE;
        }
        while (argi < argc) {
            if (!strcmp(argv[argi], "-h") || !strcmp(argv[argi], "--help")) {
                free_run_options(&run);
                return backmux_show_help(launch_verb);
            }
            bool d = run.detach, i = run.interactive, t = run.tty, w = run.wait;
            bool parsed_run_option = false;
            int option_rc = parse_run_options(argc, argv, &argi, &run, &tail, &console_mode, &parsed_run_option);
            if (option_rc != 0) {
                free_run_options(&run);
                return option_rc;
            }
            if (parsed_run_option) {
                bool session = run.detach != d || run.interactive != i || run.tty != t || tail || console_mode;
                bool wait_ok = run.wait != w && !strcmp(launch_verb, "server");
                if (session || (run.wait != w && !wait_ok)) {
                    fprintf(stderr, "backmux: error: %s does not apply to backmux %s; the command selects the launch mode%s\n",
                            argv[argi - 1], launch_verb,
                            run.wait != w ? " (backmux server -w records the exit code)" : "");
                    free_run_options(&run);
                    return BACKMUX_EXIT_USAGE;
                }
                continue;
            }
            if (!strcmp(argv[argi], "--system")) {
                oo.requested_system = true;
                argi++;
                continue;
            }
            if (!strcmp(argv[argi], "--quiet")) {
                oo.quiet = true;
                argi++;
                continue;
            }
            if (!strcmp(argv[argi], "--")) {
                argi++;
                break;
            }
            if (argv[argi][0] == '-') {
                fprintf(stderr, "backmux: error: unknown flag '%s' before the program\n%s\n", argv[argi],
                        backmux_cli_command_usage(launch_verb));
                free_run_options(&run);
                return BACKMUX_EXIT_USAGE;
            }
            break;
        }
        if (argi >= argc) {
            fprintf(stderr, "%s\n", backmux_cli_command_usage(launch_verb));
            free_run_options(&run);
            return BACKMUX_EXIT_USAGE;
        }
        if (!strcmp(launch_verb, "server")) {
            run.detach = true;
        } else if (!strcmp(launch_verb, "detach")) {
            run.detach = run.tty = true;
            console_mode = true;
        } else {
            run.interactive = run.tty = true;
            console_mode = true;
        }
        force_raw = true;
    }

    /* Shell arguments begin after the shell executable. The optional --
     * separator ends Backmux option parsing. */
    bool shell_mode = false;
    char shell_buf[BACKMUX_PATH_MAX];
    char *shell_argv[2] = {NULL, NULL};
    if (argi < argc && !force_raw && !tail && !strcmp(argv[argi], "shell")) {
        shell_mode = true;
        argi++;
        while (argi < argc) {
            bool parsed_run_option = false;
            if (!strcmp(argv[argi], "-h") || !strcmp(argv[argi], "--help")) {
                free_run_options(&run);
                return backmux_show_help("shell");
            }
            int option_rc = parse_run_options(argc, argv, &argi, &run, &tail, &console_mode, &parsed_run_option);
            if (option_rc != 0) {
                free_run_options(&run);
                return option_rc;
            }
            if (parsed_run_option) continue;
            if (!strcmp(argv[argi], "--system")) {
                oo.requested_system = true;
                argi++;
                continue;
            }
            if (!strcmp(argv[argi], "--quiet")) {
                oo.quiet = true;
                argi++;
                continue;
            }
            if (!strcmp(argv[argi], "--")) {
                argi++;
                break;
            }
            if (argv[argi][0] == '-') {
                fprintf(stderr, "backmux: error: unknown flag '%s' before the shell's name\n%s", argv[argi], shell_usage);
                free_run_options(&run);
                return BACKMUX_EXIT_USAGE;
            }
            break;
        }
        if (run.detach || run.wait || tail || run.restart_policy[0]) {
            fprintf(stderr, "backmux: error: backmux shell requires an attached terminal; -d, -w, --tail and --restart do not apply "
                            "(use backmux detach <program> for a detached terminal process)\n");
            free_run_options(&run);
            return BACKMUX_EXIT_USAGE;
        }
        run.tty = true;
        console_mode = true;
    }

    if (argi >= argc && !shell_mode) {
        fprintf(stderr, "usage: backmux [flags] <cmd|id|name> [args...]\n");
        return BACKMUX_EXIT_USAGE;
    }
    /* A word that starts with a dash where the command belongs is a mistyped
     * flag, not a program to run. */
    if (!shell_mode && !force_raw && argv[argi][0] == '-' && argv[argi][1] && strcmp(argv[argi], "--version") != 0 &&
        strcmp(argv[argi], "-V") != 0 && strcmp(argv[argi], "--help") != 0 && strcmp(argv[argi], "-h") != 0) {
        fprintf(stderr, "backmux: error: unknown flag '%s'\n"
                        "  backmux help launch lists process launch options;\n"
                        "  to run a command whose name starts with a dash, put -- before it\n",
                argv[argi]);
        free_run_options(&run);
        return BACKMUX_EXIT_USAGE;
    }

    /* Whether the invocation named a session mode explicitly, captured before the
     * bare-form tail defaulting below rewrites `tail`. On redial this decides
     * whether the recipe's recorded mode applies or the invocation overrides it. */
    bool explicit_session_mode = run.detach || run.interactive || run.tty || console_mode || tail;

    bool owned = !shell_mode && !force_raw && !tail && backmux_cli_command_is_parser_owned(argv[argi]);
    const char *command = owned ? argv[argi++] : NULL;
    int cmd_argc = 0;
    char **cmd_argv = NULL;

    if (owned) {
        cmd_argv = calloc((size_t)(argc - argi + 1), sizeof(char *));
        if (!cmd_argv) {
            return 1;
        }
        int flag_rc = backmux_cli_collect_owned_args(command, argc - argi, argv + argi,
                                                  cmd_argv, &cmd_argc, &oo);
        if (flag_rc != 0) {
            free(cmd_argv);
            free_run_options(&run);
            return flag_rc;
        }
    } else {
        cmd_argc = argc - argi;
        cmd_argv = argv + argi;
        if (shell_mode && cmd_argc == 0) {
            shell_argv[0] = (char *)default_shell(shell_buf, sizeof(shell_buf));
            cmd_argc = 1;
            cmd_argv = shell_argv;
        }
    }

    if (!owned && !shell_mode && !force_raw && !tail && (!strcmp(argv[argi], "--version") || !strcmp(argv[argi], "-V"))) {
        puts(BACKMUX_BUILD_VERSION);
        return 0;
    }
    if (!owned && !shell_mode && !force_raw && !tail && (!strcmp(argv[argi], "--help") || !strcmp(argv[argi], "-h"))) {
        backmux_usage();
        return 0;
    }
    if (owned && !strcmp(command, "help")) {
        int rc = backmux_help_command(cmd_argc, cmd_argv);
        free(cmd_argv);
        return rc;
    }
    if (owned && (oo.want_help || (!oo.saw_delimiter && cmd_argc == 1 &&
                                   (!strcmp(cmd_argv[0], "--help") || !strcmp(cmd_argv[0], "-h"))))) {
        int rc = backmux_show_help(command);
        free(cmd_argv);
        free_run_options(&run);
        return rc;
    }
    if (owned && launch_flag) {
        fprintf(stderr, "backmux: error: %s is for launching a process; it does not apply to 'backmux %s'\n", launch_flag, command);
        free(cmd_argv);
        free_run_options(&run);
        return BACKMUX_EXIT_USAGE;
    }
    /* backmux attach <target> --detach-keys KEYS: after the target too. */
    if (owned && (!strcmp(backmux_cli_command_canon(command), "attach") || !strcmp(command, "start"))) {
        int kept = 0;
        for (int i = 0; i < cmd_argc; i++) {
            const char *value = NULL;
            if (!strcmp(cmd_argv[i], "--detach-keys") && i + 1 < cmd_argc) value = cmd_argv[++i];
            else if (!strncmp(cmd_argv[i], "--detach-keys=", 14)) value = cmd_argv[i] + 14;
            else {
                cmd_argv[kept++] = cmd_argv[i];
                continue;
            }
            int keys_rc = cli_configure_detach_keys_option(value);
            if (keys_rc != 0) {
                free(cmd_argv);
                free_run_options(&run);
                return keys_rc;
            }
        }
        cmd_argc = kept;
    }
    if (owned) {
        int arity_rc = backmux_validate_owned_command_arity(command, cmd_argc);
        if (arity_rc != 0) {
            free(cmd_argv);
            return arity_rc;
        }
    }
    if (run.restart_delay_seen && !cli_restart_policy_arg_enabled(run.restart_policy)) {
        fprintf(stderr, "backmux: error: --restart-delay requires --restart with an active policy\n");
        if (owned) free(cmd_argv);
        free_run_options(&run);
        return BACKMUX_EXIT_USAGE;
    }

    struct backmux_invocation inv;
    if (backmux_detect_invocation(&inv, oo.requested_system) != 0) {
        backmux_die_errno("backmux: failed to resolve invocation context");
    }
    inv.quiet = oo.quiet;
    /* Foreground launches stream output. Detached launches print the ID. */
    inv.docker_run = !owned;
    if (!owned) {
        if (!run.detach && (!console_mode || run.tty)) {
            tail = true;
        }
        if (run.detach) {
            tail = false;
        }
    }
    bool interactive_stdin = run.interactive && !run.tty;

    /* Aliases fold onto their canonical verb (the specs table); dispatch below
     * keys on canon. ps is deliberately NOT folded onto list: they diverge
     * (ps mirrors Docker's machine-wide running view, list is Backmux's scoped
     * ledger). */
    const char *canon = owned ? backmux_cli_command_canon(command) : NULL;
    /* Both read views may look at the system store without being root; only
     * acting on it requires root. */
    bool is_read_view = owned && (!strcmp(canon, "list") || !strcmp(canon, "ps"));

    /* The root-managed store is visible to everyone (the read views stay open),
     * but only root may act on it, so a normal user asking for it is refused -
     * except purge, which re-runs itself through sudo below so sudo can ask for
     * the password. */
    if (oo.requested_system && !inv.euid_root && !is_read_view && !(owned && !strcmp(canon, "purge"))) {
        fprintf(stderr, "backmux: error: the root-managed store requires root; re-run as root or with sudo\n");
        if (owned) free(cmd_argv);
        free_run_options(&run);
        return 3;
    }

    struct backmux_store user_store;
    struct backmux_store system_store;
    memset(&user_store, 0, sizeof(user_store));
    if (backmux_init_system_store(&system_store) != 0) {
        backmux_die_errno("backmux: failed to resolve system storage");
    }

    if (!inv.euid_root) {
        if (backmux_ensure_user_store_for_current_user(&user_store) != 0) {
            backmux_die_errno("backmux: failed to init user storage");
        }
    } else {
        /* Root has no store of its own in the normal flow (its processes are
         * system-managed), but list -u / purge -u still need a personal store
         * handle: the invoking user's under sudo, else root's own home. The
         * paths are resolved without creating anything; an absent store simply
         * lists empty. */
        const char *home = inv.have_sudo_user && inv.invoking_home[0] ? inv.invoking_home : getenv("HOME");
        if (home && *home) {
            (void)backmux_init_user_store_from_home(home, &user_store);
        }
    }

    if (!owned) {
        struct backmux_store start_store;
        if (backmux_ensure_start_store_for_command(&inv, oo.requested_system, false, NULL, cmd_argc, cmd_argv, &start_store) != 0) {
            if ((inv.euid_root || oo.requested_system) &&
                backmux_start_target_is_within_invoking_home(&inv, false, NULL, cmd_argc, cmd_argv)) {
                backmux_die_errno("backmux: failed to init invoking-user storage");
            }
            backmux_die_errno("backmux: failed to init start storage");
        }
        /* --tail <process>: follow that process's log, as `backmux tail` does - no
         * PTY, no redial (Ctrl-C stops following; the process keeps running).
         * A word that names no process is still a command to launch. */
        if (run.tail_flag && !force_raw && !shell_mode && !run.name && cmd_argc == 1) {
            int rc = backmux_cmd_tail_if_call(&inv, &user_store, &system_store, cmd_argv[0]);
            if (rc >= 0) {
                free_run_options(&run);
                return rc;
            }
        }
        /* A lone token resolving to a retained process (ID, then name) can
         * relaunch it or reconnect to it. --, --name, and multi-token argv
         * force a fresh program launch. */
        if (!force_raw && !shell_mode && !run.name && cmd_argc == 1) {
            bool redialed = false;
            int rc = backmux_cmd_redial(&inv, &user_store, &system_store, tail, console_mode,
                                     run.auto_remove, run.wait, interactive_stdin, explicit_session_mode,
                                     run.restart_policy[0] ? run.restart_policy : NULL,
                                     run.restart_delay_seen ? run.restart_delay_seconds : BACKMUX_RESTART_BACKOFF,
                                     run.size_cols, run.size_rows,
                                     cmd_argv[0], &redialed);
            if (redialed) {
                free_run_options(&run);
                return rc;
            }
        }
        /* Resolution fell through to a PATH command: exec argv directly (a
         * missing command fails without leaving a record), matching the doc's
         * "process id -> process name -> PATH command" order. Shell snippets go
         * through an explicit `backmux -- sh -c ...`. */
        /* A bare program launch uses an attached PTY, like backmux call.
         * Chat and pane controls belong to the attach client; they do not
         * change the launched program's message-delivery mode. */
        bool restart_asked = run.restart_policy[0] && strcmp(run.restart_policy, "no") != 0;
        bool bare = !run.detach && !run.interactive && !run.tty && !console_mode && !run.tail_flag && !run.wait &&
                    !restart_asked;
        if (!shell_mode && bare) {
            run.interactive = run.tty = true;
            console_mode = true;
            tail = true;
            interactive_stdin = false;
        }
        struct backmux_start_options opts = start_options_from_run(&run, tail, console_mode,
                                                                interactive_stdin, cmd_argc, cmd_argv);
        opts.shell = shell_mode;
        opts.split_output = docker;
        opts.working = workdir;
        if (run.agent) backmux_remember_agent(&inv, cmd_argc, cmd_argv);
        int rc = create ? backmux_create_process(&inv, &start_store, &opts) : backmux_perform_start_options(&inv, &start_store, &opts);
        free_run_options(&run);
        return rc;
    }
    int rc = 0;
    if (!strcmp(canon, "info")) {
        rc = backmux_cmd_info_action(&inv, &user_store, &system_store, cmd_argv[0], oo.json);
    } else if (!strcmp(canon, "recall")) {
        rc = backmux_cmd_recall_action(&inv, &user_store, &system_store, cmd_argv[0]);
    } else if (!strcmp(canon, "delete")) {
        rc = backmux_cmd_delete_action(&inv, &user_store, &system_store, cmd_argv[0]);
    } else if (!strcmp(canon, "set") || !strcmp(canon, "unset")) {
        bool unset = !strcmp(canon, "unset");
        rc = !unset && cmd_argc >= 2 && !strncmp(cmd_argv[1], "name=", 5) ? refuse_verb_name(cmd_argv[1] + 5) : 0;
        if (rc == 0) rc = backmux_cmd_set_action(&inv, &user_store, &system_store, cmd_argc, cmd_argv, unset, NULL);
    } else if (!strcmp(canon, "layout") || !strcmp(canon, "manager")) {
        rc = !strcmp(canon, "layout") ? backmux_cmd_layout_action(&inv, &user_store, cmd_argc, cmd_argv)
                                       : backmux_cmd_manager_action(&inv, &user_store, &system_store, cmd_argc, cmd_argv, oo.json);
    } else if (!strcmp(canon, "swap")) {
        rc = backmux_cmd_swap_action(&inv, &user_store, &system_store, cmd_argc, cmd_argv);
    } else if (!strcmp(canon, "save")) {
        rc = backmux_cmd_save_action(&inv, &user_store, &system_store, cmd_argv[0]);
    } else if (!strcmp(canon, "rename")) {
        rc = refuse_verb_name(cmd_argv[1]);
        if (rc == 0) rc = backmux_cmd_rename_action(&inv, &user_store, &system_store, cmd_argv[0], cmd_argv[1]);
    } else if (!strcmp(canon, "ps")) {
        rc = backmux_cmd_ps(&inv, &user_store, &system_store, cmd_argc, cmd_argv);
    } else if (!strcmp(canon, "list")) {
        /* An unfiltered list defaults to running processes. list all adds
         * ended records; list NAME filters across states. ps uses -a. */
        bool list_all = cmd_argc >= 1 && !strcmp(cmd_argv[0], "all") && !strcmp(canon, "list");
        const char *name_filter = list_all ? (cmd_argc == 2 ? cmd_argv[1] : NULL) : (cmd_argc == 1 ? cmd_argv[0] : NULL);
        if (!list_all && cmd_argc == 2) {
            fprintf(stderr, "%s\n", backmux_cli_command_usage(command));
            free(cmd_argv);
            return BACKMUX_EXIT_USAGE;
        }
        if (!list_all && !name_filter) oo.live_only = true;
        if (name_filter && !backmux_valid_alias(name_filter)) {
            fprintf(stderr, "backmux: error: invalid name '%s'\n", name_filter);
            rc = 5;
        } else {
            /* list is Backmux's scoped ledger. The scope flags select which stores
             * it draws from; the command resolves DEFAULT against privilege. */
            enum backmux_list_scope scope = BACKMUX_LIST_SCOPE_DEFAULT;
            if (oo.user_scope) {
                scope = BACKMUX_LIST_SCOPE_USER;
            } else if (oo.system_scope || oo.requested_system) {
                scope = BACKMUX_LIST_SCOPE_SYSTEM;
            } else if (oo.all) {
                scope = BACKMUX_LIST_SCOPE_BOTH;
            }
            rc = backmux_cmd_list(&inv, &user_store, &system_store, name_filter, scope, oo.live_only, oo.json);
        }
    } else if (!strcmp(canon, "tail")) {
        rc = backmux_cmd_tail_action(&inv, &user_store, &system_store, cmd_argv[0]);
    } else if (!strcmp(canon, "inspect")) {
        rc = backmux_cmd_inspect_action(&inv, &user_store, &system_store, cmd_argc, cmd_argv);
    } else if (!strcmp(canon, "top")) {
        rc = backmux_cmd_top(&inv, &user_store, &system_store, cmd_argc, cmd_argv);
    } else if (!strcmp(canon, "exec")) {
        rc = backmux_cli_exec_action(&inv, &user_store, &system_store, cmd_argc, cmd_argv);
    } else if (!strcmp(canon, "ports")) {
        rc = backmux_cmd_ports_action(&inv, &user_store, &system_store, cmd_argv[0]);
    } else if (!strcmp(canon, "stats")) {
        rc = backmux_cmd_stats_action(&inv, &user_store, &system_store, cmd_argc, cmd_argv);
    } else if (!strcmp(canon, "logs")) {
        rc = backmux_cmd_view_action(&inv, &user_store, &system_store, cmd_argc, cmd_argv);
    } else if (!strcmp(canon, "peek")) {
        rc = backmux_cmd_peek_action(&inv, &user_store, &system_store, cmd_argc, cmd_argv);
    } else if (!strcmp(canon, "send")) {
        rc = backmux_cmd_send_action(&inv, &user_store, &system_store, cmd_argc, cmd_argv);
    } else if (!strcmp(canon, "wait")) {
        rc = backmux_cmd_wait_action(&inv, &user_store, &system_store, cmd_argc, cmd_argv);
    } else if (!strcmp(canon, "msg")) {
        rc = backmux_cmd_msg_action(&inv, &user_store, &system_store, cmd_argc, cmd_argv);
    } else if (!strcmp(canon, "inbox")) {
        rc = backmux_cmd_inbox_action(&inv, &user_store, cmd_argc, cmd_argv);
    } else if (!strcmp(canon, "monitor")) {
        rc = backmux_cmd_monitor_action(&inv, &user_store, cmd_argc, cmd_argv);
    } else if (!strcmp(canon, "resize")) {
        rc = backmux_cmd_resize_action(&inv, &user_store, &system_store, cmd_argc, cmd_argv);
    } else if (!strcmp(canon, "config")) {
        rc = backmux_cmd_config_action(&inv, &user_store, cmd_argc, cmd_argv);
    } else if (!strcmp(canon, "attach")) {
        backmux_console_set_no_stdin(oo.no_stdin);
        rc = backmux_cmd_console_action(&inv, &user_store, &system_store, cmd_argv[0]);
    } else if (!strcmp(canon, "purge")) {
        /* The words purge takes are all and lost; a process name belongs to delete. */
        const char *word = cmd_argc > 0 ? cmd_argv[0] : NULL;
        bool all_word = word && !strcmp(word, "all"), lost_word = word && !strcmp(word, "lost");
        if (word && !all_word && !lost_word) {
            fprintf(stderr, "backmux: error: purge takes no process name; to remove one process: backmux delete %s\n",
                    word);
            const char *usage = backmux_cli_command_usage(command);
            if (usage) fprintf(stderr, "%s\n", usage);
            rc = 1;
        } else {
            /* -u/--user forces the personal sweep; -s/--system (or --system)
             * sweeps the global store. -a keeps its state meaning here
             * (include stale). */
            bool purge_system = (oo.system_scope || oo.requested_system) && !oo.user_scope;
            if (purge_system && !inv.euid_root) {
                /* Re-execute a non-root system-store purge (either form) through
                 * sudo, so sudo can ask for the password; the elevated
                 * invocation performs it directly. */
                char self[BACKMUX_PATH_MAX];
                if (backmux_resolve_self_executable_path(argv[0], self, sizeof(self)) == 0) {
                    char *sudo_argv[8];
                    int k = 0;
                    sudo_argv[k++] = "sudo";
                    sudo_argv[k++] = self;
                    sudo_argv[k++] = "purge";
                    if (word) sudo_argv[k++] = (char *)word;
                    sudo_argv[k++] = "--system";
                    if (oo.all) sudo_argv[k++] = "--all";
                    sudo_argv[k] = NULL;
                    execvp("sudo", sudo_argv);
                }
                fprintf(stderr, "backmux: global purge needs root: sudo backmux purge%s%s --system\n", word ? " " : "", word ? word : "");
                rc = 3;
            } else if (all_word) {
                rc = backmux_cmd_purge_all_action(&inv, &user_store, &system_store, purge_system);
            } else {
                rc = backmux_cmd_purge_action(&inv, &user_store, &system_store, lost_word ? 2 : oo.all ? 1 : 0, purge_system);
            }
        }
    } else if (!strcmp(canon, "rm")) {
        rc = backmux_cmd_rm_action(&inv, &user_store, &system_store, cmd_argc, cmd_argv, oo.force);
    } else if (!strcmp(canon, "end")) {
        rc = backmux_cmd_signal_action(&inv, &user_store, &system_store, "stop", cmd_argc, cmd_argv, BACKMUX_SIG_END, true, false, oo.print_cmd);
    } else if (!strcmp(canon, "kill") || !strcmp(canon, "stop") || !strcmp(canon, "start") || !strcmp(canon, "restart")) {
        rc = backmux_cmd_docker_lifecycle(&inv, &user_store, &system_store, canon, cmd_argc, cmd_argv, oo.print_cmd);
    } else {
        backmux_usage();
        rc = 1;
    }
    if (rc == BACKMUX_RC_SHOW_HELP) rc = backmux_show_help(canon);
    free(cmd_argv);
    return rc;
}
