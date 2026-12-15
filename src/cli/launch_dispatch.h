/* cli/launch_dispatch.h - bare invocation, launch/shell verb parsing, and
 * non-owned process/pane/redial dispatch (cli/launch_dispatch.c). */
#pragma once
#ifndef BACKMUX_CLI_LAUNCH_DISPATCH_H
#define BACKMUX_CLI_LAUNCH_DISPATCH_H
#include "backmux/cli.h"
#include "backmux/config.h"
#include "backmux/types.h"
#include "run_options.h"

void cli_launch_store(const struct backmux_invocation *inv, bool requested_system, int argc, char **argv,
                      struct backmux_store *store);

struct bm_broker_request;
int cli_start_broker(const struct backmux_invocation *inv, const struct bm_broker_request *request,
                     int argc, char **argv, void *context);
int cli_start_program(const struct backmux_invocation *inv, const struct backmux_store *store,
                      struct backmux_start_options opts, bool create);

struct cli_launch_ctx {
    const struct backmux_invocation *inv;
    const struct backmux_store *user_store;
    const struct backmux_store *system_store;
    const struct backmux_cli_owned_opts *oo;
    struct cli_run_options *run;
    bool create;
    bool docker;
    bool shell_mode;
    bool force_raw;
    bool tail;
    bool console_mode;
    bool interactive_stdin;
    bool explicit_session_mode;
    const char *workdir;
    int argc;
    char **argv;
    int cmd_argc;
    char **cmd_argv;
};

/* Bare `backmux` with no arguments: prints help when not on a terminal or
 * inside a managed process (returns true with *exit_rc = 0); otherwise
 * rewrites *argc and *argv to launch the default entry point. */
bool cli_bare_argv(int *argc, char ***argv, int *exit_rc);

/* Parses `call`, `server`, or `detach` verb options when present at
 * argv[*argi]. Returns true when execution should stop with *exit_rc. */
bool cli_parse_launch_verb(int argc, char **argv, int *argi, struct cli_run_options *run, bool *tail,
                           bool *console_mode, bool *force_raw, struct backmux_cli_owned_opts *oo, int *exit_rc);

/* Parses `shell` verb options when present at argv[*argi]. Sets *shell_mode
 * when matched. Returns true when execution should stop with *exit_rc. */
bool cli_parse_shell_verb(int argc, char **argv, int *argi, struct cli_run_options *run, bool *tail,
                          bool *console_mode, bool force_raw, struct backmux_cli_owned_opts *oo, bool *shell_mode,
                          int *exit_rc);

/* $SHELL, else the account's login shell, else /bin/sh. */
const char *cli_default_shell(char *buf, size_t n);

/* Dispatches a non-owned launch (process start, pane open, redial, remote
 * machine, or saved layout). Frees ctx->run before returning. */
int cli_dispatch_launch(struct cli_launch_ctx *ctx);

/* Only the CLI or an isolated worker may change the process directory. */
int cli_enter_workdir(const char *workdir);

#endif /* BACKMUX_CLI_LAUNCH_DISPATCH_H */
