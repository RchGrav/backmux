/* Bare invocation, launch/shell verb parsing, and non-owned launch dispatch. */
#include "launch_dispatch.h"
#include "backmux/app.h"
#include "backmux/access.h"
#include "backmux/core.h"
#include "backmux/platform.h"
#include "backmux/runtime.h"
#include "backmux/store.h"

/* backmux shell with no shell named: $SHELL, else the account's login shell,
 * else /bin/sh. */
const char *cli_default_shell(char *buf, size_t n) {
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
    "                  [--record-compositor | --record-compositor-fx | --no-record-compositor]\n"
    "                  [--stream-compositor PATH] [-e KEY=VALUE]... [--rm] [shell [args...]]\n";

bool cli_bare_argv(int *argc, char ***argv, int *exit_rc) {
    /* Bare backmux on a terminal shows panes there, as backmux shell does;
     * with no terminal, or inside a backmux process, it prints help (docs/shell.md).
     * When start is explicitly set to interface, the first pane runs backmux interface. */
    static char *bare_shell[] = {NULL, "shell", NULL};
    static char self_path[BACKMUX_PATH_MAX];
    static char *bare_iface[] = {NULL, "shell", "--", self_path, "interface", NULL};
    if (*argc >= 2) return false;
    const char *in = getenv("BACKMUX_ID");
    if (!isatty(STDIN_FILENO) || !isatty(STDOUT_FILENO) || (in && *in)) {
        backmux_usage();
        *exit_rc = 0;
        return true;
    }
    struct backmux_invocation inv;
    const struct backmux_invocation *inv_ptr = backmux_detect_invocation(&inv, false) == 0 ? &inv : NULL;
    char home_buf[BACKMUX_PATH_MAX] = "";
    const char *home = backmux_resolve_home(inv_ptr, home_buf, sizeof(home_buf)) == 0 ? home_buf : NULL;
    char start_val[32] = "";
    int start_rc = (home && *home) ? backmux_settings_get(home, "start", start_val, sizeof(start_val)) : -1;
    if (start_rc == 0 && !strcmp(start_val, "interface") &&
        backmux_resolve_self_executable_path((*argv)[0], self_path, sizeof(self_path)) == 0) {
        bare_iface[0] = (*argv)[0];
        *argv = bare_iface;
        *argc = 5;
        return false;
    }
    bare_shell[0] = (*argv)[0];
    *argv = bare_shell;
    *argc = 2;
    return false;
}

bool cli_parse_launch_verb(int argc, char **argv, int *argi, struct cli_run_options *run, bool *tail,
                           bool *console_mode, bool *force_raw, struct backmux_cli_owned_opts *oo, int *exit_rc) {
    /* Launch commands select the I/O mode: call uses an attached PTY;
     * detach uses a detached PTY; server writes to a log, and accepts -w for
     * exit-code tracking.
     * The first non-option argument is a program, not a retained process. */
    if (*argi >= argc || *force_raw || *tail ||
        (strcmp(argv[*argi], "call") && strcmp(argv[*argi], "server") && strcmp(argv[*argi], "detach")))
        return false;

    const char *launch_verb = argv[(*argi)++];
    if (run->detach || run->interactive || run->tty || run->wait || *console_mode) {
        fprintf(stderr, "backmux: error: -d/-i/-t/-w and --console cannot precede backmux %s; the command selects the launch mode\n",
                launch_verb);
        cli_free_run_options(run);
        *exit_rc = BACKMUX_EXIT_USAGE;
        return true;
    }
    while (*argi < argc) {
        if (!strcmp(argv[*argi], "-h") || !strcmp(argv[*argi], "--help")) {
            cli_free_run_options(run);
            *exit_rc = backmux_show_help(launch_verb);
            return true;
        }
        bool d = run->detach, i = run->interactive, t = run->tty, w = run->wait;
        bool parsed_run_option = false;
        int option_rc = cli_parse_run_options(argc, argv, argi, run, tail, console_mode, &parsed_run_option);
        if (option_rc != 0) {
            cli_free_run_options(run);
            *exit_rc = option_rc;
            return true;
        }
        if (parsed_run_option) {
            bool session = run->detach != d || run->interactive != i || run->tty != t || *tail || *console_mode;
            bool wait_ok = run->wait != w && !strcmp(launch_verb, "server");
            if (session || (run->wait != w && !wait_ok)) {
                fprintf(stderr, "backmux: error: %s does not apply to backmux %s; the command selects the launch mode%s\n",
                        argv[*argi - 1], launch_verb,
                        run->wait != w ? " (backmux server -w records the exit code)" : "");
                cli_free_run_options(run);
                *exit_rc = BACKMUX_EXIT_USAGE;
                return true;
            }
            continue;
        }
        if (!strcmp(argv[*argi], "--system")) {
            oo->requested_system = true;
            (*argi)++;
            continue;
        }
        if (!strcmp(argv[*argi], "--quiet")) {
            oo->quiet = true;
            (*argi)++;
            continue;
        }
        if (!strcmp(argv[*argi], "--")) {
            (*argi)++;
            break;
        }
        if (argv[*argi][0] == '-') {
            fprintf(stderr, "backmux: error: unknown flag '%s' before the program\n%s\n", argv[*argi],
                    backmux_cli_command_usage(launch_verb));
            cli_free_run_options(run);
            *exit_rc = BACKMUX_EXIT_USAGE;
            return true;
        }
        break;
    }
    if (*argi >= argc) {
        fprintf(stderr, "%s\n", backmux_cli_command_usage(launch_verb));
        cli_free_run_options(run);
        *exit_rc = BACKMUX_EXIT_USAGE;
        return true;
    }
    if (!strcmp(launch_verb, "server")) {
        run->detach = true;
    } else if (!strcmp(launch_verb, "detach")) {
        run->detach = run->tty = true;
        *console_mode = true;
    } else {
        run->interactive = run->tty = true;
        *console_mode = true;
    }
    *force_raw = true;
    return false;
}

bool cli_parse_shell_verb(int argc, char **argv, int *argi, struct cli_run_options *run, bool *tail,
                          bool *console_mode, bool force_raw, struct backmux_cli_owned_opts *oo, bool *shell_mode,
                          int *exit_rc) {
    /* Shell arguments begin after the shell executable. The optional --
     * separator ends Backmux option parsing. */
    if (*argi >= argc || force_raw || *tail || strcmp(argv[*argi], "shell")) return false;
    *shell_mode = true;
    (*argi)++;
    while (*argi < argc) {
        bool parsed_run_option = false;
        if (!strcmp(argv[*argi], "-h") || !strcmp(argv[*argi], "--help")) {
            cli_free_run_options(run);
            *exit_rc = backmux_show_help("shell");
            return true;
        }
        int option_rc = cli_parse_run_options(argc, argv, argi, run, tail, console_mode, &parsed_run_option);
        if (option_rc != 0) {
            cli_free_run_options(run);
            *exit_rc = option_rc;
            return true;
        }
        if (parsed_run_option) continue;
        if (!strcmp(argv[*argi], "--system")) {
            oo->requested_system = true;
            (*argi)++;
            continue;
        }
        if (!strcmp(argv[*argi], "--quiet")) {
            oo->quiet = true;
            (*argi)++;
            continue;
        }
        if (!strcmp(argv[*argi], "--record-compositor")) {
            bm_comp_capture_set_session_override(1);
            (*argi)++;
            continue;
        }
        if (!strcmp(argv[*argi], "--record-compositor-fx")) {
            bm_comp_capture_set_session_override(2);
            (*argi)++;
            continue;
        }
        if (!strcmp(argv[*argi], "--no-record-compositor")) {
            bm_comp_capture_set_session_override(0);
            (*argi)++;
            continue;
        }
        if (!strcmp(argv[*argi], "--stream-compositor")) {
            if (*argi + 1 >= argc || !argv[*argi + 1][0]) {
                fprintf(stderr, "backmux: error: --stream-compositor requires a socket path\n%s", shell_usage);
                cli_free_run_options(run);
                *exit_rc = BACKMUX_EXIT_USAGE;
                return true;
            }
            bm_comp_capture_set_stream_path(argv[*argi + 1]);
            *argi += 2;
            continue;
        }
        if (!strcmp(argv[*argi], "--")) {
            (*argi)++;
            break;
        }
        if (argv[*argi][0] == '-') {
            fprintf(stderr, "backmux: error: unknown flag '%s' before the shell's name\n%s", argv[*argi], shell_usage);
            cli_free_run_options(run);
            *exit_rc = BACKMUX_EXIT_USAGE;
            return true;
        }
        break;
    }
    if (run->detach || run->wait || *tail || run->restart_policy[0]) {
        fprintf(stderr, "backmux: error: backmux shell requires an attached terminal; -d, -w, --tail and --restart do not apply "
                        "(use backmux detach <program> for a detached terminal process)\n");
        cli_free_run_options(run);
        *exit_rc = BACKMUX_EXIT_USAGE;
        return true;
    }
    run->tty = true;
    *console_mode = true;
    return false;
}

int cli_enter_workdir(const char *workdir) {
    if (!workdir || chdir(workdir) == 0) return 0;
    fprintf(stderr, "backmux: cannot use working directory %s: %s\n", workdir, strerror(errno));
    return 125;
}

void cli_launch_store(const struct backmux_invocation *inv, bool requested_system, int argc, char **argv,
                      struct backmux_store *store) {
    if (backmux_ensure_start_store_for_command(inv, requested_system, false, NULL, argc, argv, store) != 0) {
        if ((inv->euid_root || requested_system) &&
            backmux_start_target_is_within_invoking_home(inv, false, NULL, argc, argv)) {
            backmux_die_errno("backmux: failed to init invoking-user storage");
        }
        backmux_die_errno("backmux: failed to init start storage");
    }
}

int cli_dispatch_launch(struct cli_launch_ctx *ctx) {
    struct cli_run_options *run = ctx->run;
    int sb_rc = cli_validate_sandbox_options(run);
    if (sb_rc != 0) {
        cli_free_run_options(run);
        return ctx->docker ? 125 : sb_rc;
    }
    struct backmux_store start_store;
    cli_launch_store(ctx->inv, ctx->oo->requested_system, ctx->cmd_argc, ctx->cmd_argv, &start_store);
    /* --tail <process>: follow that process's log, as `backmux tail` does - no
     * PTY, no redial (Ctrl-C stops following; the process keeps running).
     * A word that names no process is still a command to launch. */
    if (run->tail_flag && !ctx->force_raw && !ctx->shell_mode && !run->name && ctx->cmd_argc == 1) {
        int rc = backmux_cmd_tail_if_call(ctx->inv, ctx->user_store, ctx->system_store, ctx->cmd_argv[0]);
        if (rc >= 0) return cli_free_run_options(run), rc;
    }
    /* A bare launch (no -d, -i, -t, -w, restart) typed in a pane that a
     * terminal shows opens in a new pane there (runtime/pane_open.c).
     * Otherwise a lone token naming a retained process (ID, then name)
     * relaunches it or reconnects to it; --, --name, and several words
     * launch a program. */
    bool restart_asked = run->restart_policy[0] && strcmp(run->restart_policy, "no") != 0;
    bool bare = !run->detach && !run->interactive && !run->tty && !ctx->console_mode && !run->tail_flag && !run->wait &&
                !restart_asked;
    bool lone = !ctx->force_raw && !ctx->shell_mode && !run->name && !run->host && !run->sandbox && !run->policy && ctx->cmd_argc == 1;
    int open_rc = !ctx->shell_mode && bare && !ctx->docker && !run->sandbox && !run->policy && backmux_shown_in_terminal(ctx->user_store)
                      ? backmux_open_as_pane(ctx->inv, ctx->user_store, ctx->system_store, ctx->argc - 1, ctx->argv + 1,
                                             ctx->cmd_argc, ctx->cmd_argv, !ctx->force_raw && !run->host,
                                             run->name != NULL)
                      : -1;
    if (open_rc >= 0) return cli_free_run_options(run), open_rc;
    if (lone) {
        bool redialed = false;
        int rc = backmux_cmd_redial(ctx->inv, ctx->user_store, ctx->system_store, ctx->tail, ctx->console_mode,
                                    run->auto_remove, run->wait, ctx->interactive_stdin, ctx->explicit_session_mode,
                                    run->restart_policy[0] ? run->restart_policy : NULL,
                                    run->restart_delay_seen ? run->restart_delay_seconds : BACKMUX_RESTART_BACKOFF,
                                    run->size_cols, run->size_rows, ctx->cmd_argv[0], &redialed);
        if (redialed) return cli_free_run_options(run), rc;
    }
    if (lone && (run->host = backmux_lone_machine(ctx->cmd_argv[0])) != NULL) ctx->cmd_argv[0] = (char *)"$SHELL"; /* its login shell */
    if (lone && !run->host && backmux_lone_layout(ctx->cmd_argv[0])) /* a saved layout, into the zone in view */
        return cli_free_run_options(run),
               backmux_cmd_layout_action(ctx->inv, ctx->user_store, 2, (char *[]){"load", ctx->cmd_argv[0], NULL});
    /* No process of that name: a PATH command, exec'd directly (a missing one
     * leaves no record); shell snippets use `backmux -- sh -c`. A bare launch
     * attaches a PTY, like backmux call; chat and pane controls stay the
     * attach client's, not the program's message-delivery mode. */
    if (!ctx->shell_mode && bare) {
        run->interactive = run->tty = true;
        ctx->console_mode = true;
        ctx->tail = true;
        ctx->interactive_stdin = false;
    }
    struct backmux_start_options opts = cli_start_options_from_run(run, ctx->tail, ctx->console_mode,
                                                                   ctx->interactive_stdin, ctx->cmd_argc,
                                                                   ctx->cmd_argv);
    opts.shell = ctx->shell_mode;
    opts.split_output = ctx->docker;
    opts.working = ctx->workdir;
    if (run->agent) backmux_remember_agent(ctx->inv, ctx->cmd_argc, ctx->cmd_argv);
    int rc = cli_start_program(ctx->inv, &start_store, opts, ctx->create);
    cli_free_run_options(run);
    return rc;
}

int cli_start_program(const struct backmux_invocation *inv, const struct backmux_store *store,
                      struct backmux_start_options opts, bool create) {
#ifdef __linux__
    /* acp --serve records an ordinary executable path for later starts.
     * The current launch must not follow a replacement at that path. */
    char self[BACKMUX_PATH_MAX];
    char *pinned[] = {"/proc/self/exe", NULL};
    if (!opts.console_mode && !opts.host && !create &&
        backmux_argv_is_acp_broker(opts.argc, opts.argv) &&
        backmux_resolve_self_executable_path(NULL, self, sizeof(self)) == 0 &&
        !strcmp(opts.argv[0], self) && !backmux_self_exe_unchanged()) {
        opts.exec_argv = pinned;
        opts.exec_argc = 1;
    }
#endif
    return create ? backmux_create_process(inv, store, &opts) : backmux_perform_start_options(inv, store, &opts);
}
