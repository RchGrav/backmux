/* cli/run_options.h - the launch options as parsed (cli/run_options.c). */
#pragma once
#ifndef BACKMUX_CLI_RUN_OPTIONS_H
#define BACKMUX_CLI_RUN_OPTIONS_H
#include "backmux/config.h"
#include "backmux/runtime.h"

struct cli_run_options {
    bool tail_flag; /* --tail/-f given: follow a named process's log, never redial it */
    bool detach;
    bool wait;
    bool interactive;
    bool tty;
    bool auto_remove;
    bool agent; /* --agent: the program is an agent harness; chat lists it, now and from now on */
    const char *name;
    const char *host; /* --host: a configured remote machine */
    char **env;
    int envc;
    char **secrets;
    int secretc;
    char restart_policy[64];
    int restart_delay_seconds;
    bool restart_delay_seen;
    int size_cols, size_rows; /* --size COLS ROWS: 0 = not given */
    bool chat_key_seen;       /* retained field; --chat-key is rejected */
    unsigned char chat_key;
    bool sandbox;
    bool sandbox_read_only;
    const char *sandbox_network;
    char **sandbox_mounts;
    int sandbox_mountc;
    char **sandbox_tmpfs;
    int sandbox_tmpfsc;
    char **sandbox_ports;
    int sandbox_portc;
    const char *policy;
};

void cli_free_run_options(struct cli_run_options *run);
struct backmux_start_options cli_start_options_from_run(const struct cli_run_options *run, bool tail, bool console_mode,
                                                        bool interactive_stdin, int argc, char **argv);
/* A name a new process may not take: a backmux command, or all or run. */
int cli_refuse_verb_name(const char *name);
/* The launch option at argv[*index], if it is one (*parsed): applied to run,
 * and *index moved past it and its value. Nonzero: a usage error, said. */
int cli_parse_run_options(int argc, char **argv, int *index, struct cli_run_options *run, bool *tail,
                          bool *console_mode, bool *parsed);
int cli_validate_sandbox_options(const struct cli_run_options *run);

#endif
