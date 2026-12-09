#pragma once
#ifndef BACKMUX_CLI_H
#define BACKMUX_CLI_H

#include "backmux/config.h"
#include "backmux/types.h"

int backmux_cli_exec_action(const struct backmux_invocation *inv, const struct backmux_store *user,
                         const struct backmux_store *system, int argc, char **argv);

/* Flags the owned-command sweep can set — one bool per spec-gated flag. The
 * pre-scan seeds requested_system/quiet; the sweep may add to them. */
struct backmux_cli_owned_opts {
    bool all;              /* --all, and -a wherever --all is accepted */
    bool live_only;        /* -l/--live (list) */
    bool system_scope;     /* -s (list/purge store scope) */
    bool user_scope;       /* -u/--user (list/purge store scope) */
    bool force;            /* --force (purge family) */
    bool print_cmd;        /* --print (end/stop/kill) */
    bool no_stream;        /* --no-stream (stats) */
    bool requested_system; /* --system, the global store selector */
    bool quiet;            /* --quiet */
    bool saw_delimiter;    /* a literal `--` was seen */
    bool want_help;        /* -h/--help, anywhere among the verb's arguments */
    bool json, no_stdin;
};

/* backmux mcp: the commands as MCP tools on stdin and stdout (cli/mcp.c). */
int backmux_cli_mcp(const char *version, int argc, char **argv);
/* backmux interface: primary-screen interactive interface (cli/interface.c). */
int backmux_cli_interface(const char *version, const struct backmux_store *store, int argc, char **argv);
int backmux_show_help(const char *topic);
/* full: the whole page, not only the reader's part (runtime/help_reader.c). */
int backmux_show_help_for(const char *topic, bool full);
int backmux_help_command(int argc, char **argv);
bool backmux_cli_command_is_parser_owned(const char *s);
/* Every verb's name (aliases included), for matching a shortened word. */
size_t backmux_cli_verb_names(const char **out, size_t max);
const char *backmux_cli_command_usage(const char *s);
const char *backmux_cli_command_canon(const char *s);
int backmux_validate_owned_command_arity(const char *command, int argc);
int backmux_cli_collect_owned_args(const char *command, int argc, char **argv,
                                char **cmd_argv, int *cmd_argc,
                                struct backmux_cli_owned_opts *opts);

/* backmux run (src/cli/docker_run.c): Docker's run grammar read into native
 * launch words (the program after "--"), and the -w working directory to
 * change to (NULL: none). 0, or 125 after an error was printed. */
int backmux_cli_docker_run_words(int argc, char **argv, int *argc_out, char ***argv_out, const char **workdir_out);

#endif /* BACKMUX_CLI_H */
