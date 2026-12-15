#pragma once
#ifndef BACKMUX_RUNTIME_H
#define BACKMUX_RUNTIME_H

#include "backmux/config.h"
#include "backmux/types.h"

bool backmux_start_target_is_within_invoking_home(const struct backmux_invocation *inv,
                                                 bool owned,
                                                 const char *command,
                                                 int argc,
                                                 char **argv);
/* Borrow the committed record during the callback. */
struct backmux_publication {
    void *context;
    void (*publish)(void *context, const struct backmux_run_record *record, bool records_exit);
};

struct backmux_start_options {
    const struct backmux_publication *publication;
    bool tail, suppress_launch_id;
    bool console_mode;
    bool auto_remove;
    bool wait; /* -w: keep a waiter that records the exit code */
    bool interactive_stdin;
    bool split_output;        /* retain stdout and stderr for non-terminal launches */
    int argc;
    char **argv;
    const char *exec_path;
    const char *run_name;
    int envc;
    char **env;
    int secretc;
    char **secrets; /* ENV=SECRET_NAME references */
    const char *restart_policy;
    int restart_delay_seconds; /* BACKMUX_RESTART_BACKOFF: none given, back off */
    int restart_signal, restart_timeout_ms;
    int size_cols, size_rows; /* --size, or a redialed recipe's: 0 = resolve (see start.c) */
    bool chat;                /* broker-composited chat for a retained mode_chat profile */
    bool user_mode;           /* retain mode_chat even when no terminal can display it */
    bool shell;               /* placed with backmux shell */
    const char *working;      /* explicitly selected working directory, if any */
    bool no_working;          /* recall of a process whose working was unset: record none */
    unsigned char chat_key;   /* the key that opens chat; 0 = the default */
    const char *existing_id;
    const char *existing_log_path;
    const char *existing_run_name;
    int64_t existing_created_unix_ns;
    const char *existing_created_at;
    /* recall rebuilding a terminal (runtime/restore.c): what to type into the
     * shell once it runs, and the terminal state the last run left, kept in
     * the record until this run is observed (so it is not lost if this run
     * ends unobserved) */
    const char *initial_input;
    const struct backmux_run_record *existing_record;
    /* A copy can execute a shell while retaining the original command.
     * Borrow only the recipe. Identity and observed state belong to the new process. */
    const struct backmux_recipe *copy_recipe;
    const char *inherited_home;
    const char *env_source; /* the environment source setting, carried over a relaunch */
    const char *host;       /* --host: run on this configured remote machine (runtime/start_remote.c) */
    const char *shown_host; /* the machine the process runs on or reaches: recorded, nothing more */
    /* What the broker runs instead of argv, which is recorded: for a
     * process on a remote machine, the transport (runtime/start_remote.c).
     * relay: that program is the relay for a process on a remote machine
     * (runtime/shim_relay.c; backmux_console_options.relay). */
    int exec_argc;
    char **exec_argv;
    bool relay;
    bool sandbox;
    bool sandbox_read_only;
    const char *sandbox_network;
    int sandbox_mountc;
    char **sandbox_mounts;
    int sandbox_tmpfsc;
    char **sandbox_tmpfs;
    int sandbox_portc;
    char **sandbox_ports;
    const char *policy;
    int sandbox_exclude_count;
    char **sandbox_exclude_sections;
};
int backmux_cmd_exec_request(const struct backmux_invocation *inv, const struct backmux_store *user,
                          const struct backmux_store *system, const char *token, const char *body, size_t size);
/* A lone word that names a remote machine and no program on PATH: the
 * machine's name (until the next call), else NULL; one that names a saved
 * layout and no program (runtime/pane_open.c). */
const char *backmux_lone_machine(const char *word);
bool backmux_lone_layout(const char *word);
/* Whether a terminal with panes shows the pane this runs in (BACKMUX_ID):
 * here, or on a linked machine whose workspace holds it over the link. */
bool backmux_shown_in_terminal(const struct backmux_store *user_store);
/* backmux NAME typed in a pane that a workspace shows: NAME opens in a new
 * pane there (runtime/pane_open.c). argv: every word after backmux, ending
 * in the cmd_argc command words; plain: no -- and no --host; named:
 * --name given. -1 when it cannot (the caller runs NAME as before), else
 * the exit status. */
int backmux_open_as_pane(const struct backmux_invocation *inv, const struct backmux_store *user_store,
                         const struct backmux_store *system_store, int argc, char **argv, int cmd_argc, char **cmd_argv,
                         bool plain, bool named);
int backmux_cmd_manager_action(const struct backmux_invocation *inv, const struct backmux_store *user,
                            const struct backmux_store *system, int argc, char **argv, bool json);
int backmux_create_process(const struct backmux_invocation *inv, const struct backmux_store *store,
                        const struct backmux_start_options *opts);
int backmux_perform_start_options(const struct backmux_invocation *inv,
                                 const struct backmux_store *store,
                                 const struct backmux_start_options *opts);
int backmux_start_remote(const struct backmux_invocation *inv, const struct backmux_store *store,
                         const struct backmux_start_options *opts);
/* How long end and kill wait for a remote machine to report that a
 * process ended; what they say when it has not (start_remote.c). */
#define BACKMUX_REMOTE_CONFIRM_MS 5000
void backmux_remote_unconfirmed(const struct backmux_run_record *r);
/* list is Backmux's scoped ledger: which stores it draws from depends on the
 * requested scope, resolved against the caller's privilege. */
enum backmux_list_scope {
    BACKMUX_LIST_SCOPE_DEFAULT, /* non-root: the user's own store; root: the global store */
    BACKMUX_LIST_SCOPE_USER,    /* -u/--user: personal processes only, even under sudo */
    BACKMUX_LIST_SCOPE_SYSTEM,  /* -s/--system: the global/system store only */
    BACKMUX_LIST_SCOPE_BOTH     /* -a/--all: user and system scopes together */
};

int backmux_cmd_list(const struct backmux_invocation *inv,
                    const struct backmux_store *user_store,
                    const struct backmux_store *system_store,
                    const char *name_filter,
                    enum backmux_list_scope scope,
                    bool live_only, bool json);
/* ps shows running processes, plus ended records with -a, across the user and
 * system stores available to the caller. It omits the USER column. */
int backmux_cmd_ps(const struct backmux_invocation *inv,
                  const struct backmux_store *user_store,
                  const struct backmux_store *system_store,
                  int argc, char **argv);
enum id_token_scope backmux_parse_id_token(const char *token, const char **id_out);
/* The signal that ends a process, chosen by what it is: SIGHUP for one that
 * has a terminal, SIGTERM for one that has none. Why: a hang-up is what
 * closing a terminal sends, and a program on a terminal expects it. An
 * interactive shell ignores SIGTERM, so it sat out the whole wait and was
 * then killed; hung up, it exits at once by its own hand and keeps its
 * history. */
#define BACKMUX_SIG_END 0
int backmux_cmd_docker_lifecycle(const struct backmux_invocation *inv, const struct backmux_store *user_store,
                              const struct backmux_store *system_store, const char *verb,
                              int argc, char **argv, bool print_cmd);
int backmux_cmd_signal_action(const struct backmux_invocation *inv,
                             const struct backmux_store *user_store,
                             const struct backmux_store *system_store,
                             const char *command,
                             int argc,
                             char **argv,
                             int sig,
                             bool graceful,
                             bool all,
                             bool print_cmd);
/* A top-level word that is no verb, no process, and no program: the start of
 * exactly one verb (1, *verb_out) or, for a lone word, of one process's name
 * (2, name_out); 0 when it is none of these (run it as a command); 6 when it
 * starts several (listed on stderr). */
int backmux_shorten_word(const char *word, bool lone, const char *const *verbs, size_t nverbs,
                      const char **verb_out, char *name_out, size_t name_n);
int backmux_cmd_tail_action(const struct backmux_invocation *inv,
                           const struct backmux_store *user_store,
                           const struct backmux_store *system_store,
                           const char *id_token);
/* --tail <word>: when the word names a process, follow its log as tail does and
 * return the exit status; otherwise return -1 (the word is a command). */
int backmux_cmd_tail_if_call(const struct backmux_invocation *inv,
                          const struct backmux_store *user_store,
                          const struct backmux_store *system_store,
                          const char *word);
int backmux_cmd_top(const struct backmux_invocation *inv, const struct backmux_store *user_store,
                 const struct backmux_store *system_store, int argc, char **argv);
int backmux_cmd_inspect_action(const struct backmux_invocation *inv,
                            const struct backmux_store *user_store,
                            const struct backmux_store *system_store, int argc, char **argv);
int backmux_cmd_view_action(const struct backmux_invocation *inv,
                           const struct backmux_store *user_store,
                           const struct backmux_store *system_store,
                           int argc,
                           char **argv);
/* Returned by a verb whose own parser met -h/--help (it alone can tell a
 * help flag from, say, send --text --help): the CLI prints the command's
 * help. Never an exit status. */
#define BACKMUX_RC_SHOW_HELP 1000

/* The screen verbs (src/runtime/screen_cmds.c): argv holds the target and
 * the verb's own flags. */
int backmux_cmd_peek_action(const struct backmux_invocation *inv, const struct backmux_store *user_store,
                         const struct backmux_store *system_store, int argc, char **argv);
int backmux_cmd_send_action(const struct backmux_invocation *inv, const struct backmux_store *user_store,
                         const struct backmux_store *system_store, int argc, char **argv);
int backmux_cmd_wait_action(const struct backmux_invocation *inv, const struct backmux_store *user_store,
                         const struct backmux_store *system_store, int argc, char **argv);
int backmux_cmd_resize_action(const struct backmux_invocation *inv, const struct backmux_store *user_store,
                           const struct backmux_store *system_store, int argc, char **argv);
/* Operator inboxes (inbox.c): the name of a sender outside any process (0, or 1
 * when it has none and create is false), the note printed with its first
 * message, waiting on an inbox (forever_each: print every message until
 * stopped; else return after one; exit 0, 7 timed out, 8 the inbox expired),
 * and backmux inbox. */
int backmux_operator_name(const struct backmux_store *store, bool create, char *name, size_t n, bool *made);
void backmux_operator_first_note(const char *name);
int backmux_inbox_wait(const struct backmux_store *store, const char *name, off_t from_off, bool forever_each, long timeout_ms);
int backmux_person_chat_name(const struct backmux_store *store, const char *own, char *name, size_t n);
int backmux_person_chat_rename(const struct backmux_store *store, const char *to, char *from, size_t n);
int backmux_operator_name_peek(const struct backmux_store *store, bool person, char *name, size_t n);
bool backmux_inbox_target(const struct backmux_store *store, const char **word);

/* The pane a backmux msg is sent from (runtime/msg_sender.c): the pane the
 * command runs in, else the one pane whose program is connected to one of
 * its ancestors, else AS among several. id is empty when none is found.
 * Returns -1, having said why, when AS is not one of them or several are
 * found without it. */
int backmux_msg_sender(const struct backmux_store *store, const char *as, char id[ID_STR_LEN]);
/* Help for whoever runs it (runtime/help_reader.c): fills view for this
 * reader, or for the whole page when full. */
struct backmux_help_view;
void backmux_help_reader_view(struct backmux_help_view *view, bool full);
/* Before an attach at a terminal: what the compositor needs (the store,
 * the person's chat name). */
void backmux_prepare_mux(const struct backmux_invocation *inv, const struct backmux_store *store);
/* --agent: add the program's name to the person's agent list (the config's "agents"). */
void backmux_remember_agent(const struct backmux_invocation *inv, int argc, char **argv);
int backmux_cmd_layout_action(const struct backmux_invocation *inv, const struct backmux_store *user_store, int argc, char **argv);
int backmux_cmd_swap_action(const struct backmux_invocation *inv, const struct backmux_store *user_store,
                         const struct backmux_store *system_store, int argc, char **argv);
int backmux_cmd_open_action(const struct backmux_invocation *inv, const struct backmux_store *user_store,
                            const struct backmux_store *system_store, int argc, char **argv);
int backmux_cmd_inbox_action(const struct backmux_invocation *inv, const struct backmux_store *user_store, int argc, char **argv);
int backmux_cmd_monitor_action(const struct backmux_invocation *inv, const struct backmux_store *user_store, int argc, char **argv);
int backmux_cmd_msg_action(const struct backmux_invocation *inv, const struct backmux_store *user_store,
                        const struct backmux_store *system_store, int argc, char **argv);
/* backmux config get|set|unset <setting> [value] (src/runtime/config_cmd.c). */
int backmux_cmd_config_action(const struct backmux_invocation *inv, const struct backmux_store *user_store, int argc, char **argv);
/* backmux secret set|ls|rm|get (src/runtime/secret_cmd.c). */
int backmux_cmd_secret_action(const struct backmux_invocation *inv, const struct backmux_store *user_store, int argc, char **argv);
/* backmux network ls|create|inspect|rm (src/runtime/network_cmd.c). */
int backmux_cmd_network_action(const struct backmux_invocation *inv, const struct backmux_store *user_store, const struct backmux_store *system_store, int argc, char **argv);
/* backmux sandbox setup (src/runtime/sandbox_setup.c). */
int backmux_cmd_sandbox_action(const char *argv0, int argc, char **argv);
/* Internal fresh-process sandbox proxy entry point (src/runtime/sandbox_proxy_main.c). */
int backmux_cmd_sandbox_proxy_main(int argc, char **argv);
/* backmux mcp add|ls|rm and broker mode (src/runtime/mcp_cmd.c). */
int backmux_workspace_request(const struct backmux_store *store, const char *selector, const char *request);
int backmux_cmd_mcp_action(int argc, char **argv, const char *verbs);
/* The saved detach-size default: 0 with the size, 1 when unset, -1 (message
 * printed) when what is saved does not read as a size. */
int backmux_saved_detach_size(const struct backmux_invocation *inv, int *cols, int *rows);
int backmux_cmd_console_action(const struct backmux_invocation *inv,
                              const struct backmux_store *user_store,
                              const struct backmux_store *system_store,
                              const char *id_token);
int backmux_cmd_ports_action(const struct backmux_invocation *inv,
                            const struct backmux_store *user_store,
                            const struct backmux_store *system_store,
                            const char *id_token);
int backmux_cmd_stats_action(const struct backmux_invocation *inv, const struct backmux_store *user_store,
                          const struct backmux_store *system_store, int argc, char **argv);
/* purge: remove every ended, unsaved process in one store; no names. lost:
 * 0 ended ones only, 1 lost ones too (-a), 2 lost ones only (purge lost). */
int backmux_cmd_purge_action(const struct backmux_invocation *inv,
                            const struct backmux_store *user_store,
                            const struct backmux_store *system_store,
                            int lost,
                            bool system_scope);
/* The Docker-style rm (src/runtime/remove.c): remove each named process. */
int backmux_cmd_rm_action(const struct backmux_invocation *inv, const struct backmux_store *user_store,
                       const struct backmux_store *system_store, int argc, char **argv, bool force);
/* A process's settings and the verbs around them (src/runtime/settings.c). */
int backmux_cmd_set_action(const struct backmux_invocation *inv, const struct backmux_store *user_store,
                        const struct backmux_store *system_store, int argc, char **argv, bool unset,
                        const char *scoped_target);
int backmux_cmd_info_action(const struct backmux_invocation *inv, const struct backmux_store *user_store,
                         const struct backmux_store *system_store, const char *token, bool json);
int backmux_cmd_recall_action(const struct backmux_invocation *inv, const struct backmux_store *user_store,
                           const struct backmux_store *system_store, const char *token);
int backmux_cmd_delete_action(const struct backmux_invocation *inv, const struct backmux_store *user_store,
                           const struct backmux_store *system_store, const char *token);
int backmux_cmd_purge_all_action(const struct backmux_invocation *inv, const struct backmux_store *user_store,
                              const struct backmux_store *system_store, bool system_scope);
/* Process-record operations (src/runtime/call.c): redial a retained recipe, save or
 * rename a process, and assign a generated adjective_noun name. */
int backmux_cmd_rename_action(const struct backmux_invocation *inv,
                             const struct backmux_store *user_store,
                             const struct backmux_store *system_store,
                             const char *target_token,
                             const char *new_name);
int backmux_cmd_redial(const struct backmux_invocation *inv,
                      const struct backmux_store *user_store,
                      const struct backmux_store *system_store,
                      bool tail,
                      bool console_mode,
                      bool auto_remove,
                      bool wait,
                      bool interactive_stdin,
                      bool explicit_session_mode,
                      const char *restart_policy,
                      int restart_delay_seconds,
                      int size_cols,
                      int size_rows,
                      const char *token,
                      bool *redialed);
int backmux_cmd_save_action(const struct backmux_invocation *inv,
                           const struct backmux_store *user_store,
                           const struct backmux_store *system_store,
                           const char *target_token);
int backmux_ensure_start_store_for_command(const struct backmux_invocation *inv,
                                          bool requested_system,
                                          bool owned,
                                          const char *command,
                                          int argc,
                                          char **argv,
                                          struct backmux_store *store);
void backmux_usage(void);

/* backmux _run ID.TOKEN, the helper backmux exec types into a shell (src/runtime/shell_run.c). */
int backmux_shell_run(const char *arg);

/* Sandboxed ACP child launcher context (src/runtime/remote_acp_sandbox.c),
 * passed as `void *vctx` to bm_acp_sandbox_spawn_fn. */
struct backmux_acp_sandbox_ctx {
    const struct backmux_store *store;
    const char *backmux_bin;
    const char *stage_dir, *stage_source;
    bool new_pgrp; /* true for probes on macOS; false for brokers so kill(-pgid) reaches agent */
    const char *const *add_dirs;
    int add_dir_count;
};
struct bm_acp_sandbox_child;
int backmux_acp_sandbox_spawn(void *vctx,
                              const char *id,
                              const char *cwd,
                              const char *policy_name,
                              const char *mcp_bridge_dir,
                              const char *const *argv,
                              size_t argc,
                              const char *const *env_pairs,
                              size_t env_count,
                              struct bm_acp_sandbox_child *out,
                              char *err,
                              size_t err_cap);
int backmux_validate_add_dir(const struct backmux_store *store,
                             const char *dir,
                             char *resolved_out,
                             size_t out_cap,
                             char *err,
                             size_t err_cap);

#endif /* BACKMUX_RUNTIME_H */
