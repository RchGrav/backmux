#pragma once
#ifndef BACKMUX_RUNTIME_INTERNAL_H
#define BACKMUX_RUNTIME_INTERNAL_H

#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/runtime.h"
#include "backmux/platform.h"

void backmux_report_session_escapees(const struct backmux_run_record *r);
/* How backmux_signal_one waits. NOW sends and returns, as kill does. GRACE
 * waits for the process, and kills it if it is still running. ONLY sends
 * and says nothing more: the caller is ending several and waits for them
 * all (signal_many.c). */
enum { BACKMUX_SIGNAL_NOW = 0, BACKMUX_SIGNAL_GRACE = 1, BACKMUX_SIGNAL_ONLY = 2 };
bool backmux_render_json_format(FILE *f, const char *format, const char *doc);
enum run_state backmux_info_state(const struct backmux_store *store, struct backmux_run_record *r);
int backmux_write_process_json(FILE *f, const struct backmux_run_record *r, enum run_state state, bool docker, bool mask_env,
                               const struct backmux_store *store);
int backmux_recall_resolved(const struct backmux_invocation *inv, const struct backmux_resolved_target *target,
                            const struct backmux_publication *publication);
int backmux_recall_retained(const struct backmux_invocation *inv, const struct backmux_resolved_target *target,
                            const struct backmux_publication *publication);
int backmux_start_resolved(const struct backmux_invocation *inv, const struct backmux_resolved_target *target,
                           bool restart, const struct backmux_publication *publication, bool *already_running);
int backmux_start_retained(const struct backmux_invocation *inv, const struct backmux_store *store,
                        const struct backmux_run_record *r, bool attached, int signal, int timeout_ms,
                        const struct backmux_publication *publication);
int backmux_manager_launch(const struct backmux_invocation *inv, const struct backmux_store *store,
                           const char *id, const char *source, bool launch, const struct backmux_publication *publication);
/* A new process from record's launch recipe (multi=on): new ID, generated
 * name, unsaved, in the caller's folder unless the record pins one. */
int backmux_launch_copy(const struct backmux_invocation *inv, const struct backmux_store *store,
                        const struct backmux_run_record *record, const char *home,
                        const struct backmux_publication *publication);
/* The retained process again, under its Backmux ID. here: start in the
 * caller's folder unless the record pins one; otherwise in its own. */
int backmux_start_retained_home(const struct backmux_invocation *inv, const struct backmux_store *store,
                             const struct backmux_run_record *r, const char *home, bool here,
                             const struct backmux_publication *publication);
/* Compare the selected execution with the record used for delivery. */
enum { BACKMUX_SIGNAL_CHANGED = 12 };
int backmux_signal_through_broker(const struct backmux_store *store, const struct backmux_run_record *record, int sig);
int backmux_signal_one_timeout(const struct backmux_store *store, const char *id, const char *execution,
                            int sig, int wait, bool print_cmd, int timeout_ms, bool *already_done);
int backmux_terminate_resolved(const struct backmux_invocation *inv, const struct backmux_resolved_target *target,
                               const char *execution, const char *verb, bool *inactive);
int backmux_signal_targets(const struct backmux_invocation *inv, struct backmux_resolved_target *targets, int ntargets,
                        const char *command, int sig, bool graceful, bool print_cmd);
/* Parse a nonnegative, representable millisecond count: 0 succeeds, -1 is
 * invalid. Shared by inbox/monitor and msg --wait-reply. */
int backmux_parse_inbox_timeout_ms(const char *text, long *value);
/* Before attaching: if this process runs inside a process (BACKMUX_ID) that
 * has a console in one of these stores, the attach is nested in that process's
 * terminal; the console layer is told where that process's broker listens. */
void backmux_note_enclosing_call(const struct backmux_store *a, const struct backmux_store *b);
/* The lines a person reads when an attach is turned away (another client has
 * the console; by is its pid, 0 unknown) and after they detach. */
void backmux_note_attached_elsewhere(const char *label, pid_t by, const struct backmux_store *a, const struct backmux_store *b);
/* An attach to a TTY process has come back (rc 0), or found its console already
 * gone (unseen). Says what that was - detached, or a program that closed its
 * terminal and runs on. Output that no attach showed (unseen) is printed from
 * the log. Returns true when the process has ended. */
bool backmux_after_attach(const struct backmux_invocation *inv, const struct backmux_store *store,
                       const struct backmux_run_record *r, const char *label, bool unseen);
/* Is the process running right now? (An attach that ended while its process runs
 * on was a detach.) */
bool backmux_call_still_running(const struct backmux_store *store, const char *id);
/* Say that more than one process matches token (an id prefix or a name, or with
 * name_prefix the start of a name), listing them; returns 6. */
int backmux_report_ambiguous(const struct backmux_store *store, const char *token, bool name_prefix);
/* Processes in store whose name starts with prefix (that command can act on;
 * NULL: any). matched gets the last one's id. */
int backmux_count_name_prefix(const struct backmux_store *store, const char *prefix, const char *command,
                           char matched[ID_STR_LEN]);
enum run_state backmux_eval_state(const struct backmux_run_record *r, const char *current_boot);
/* A place ("2C") on the terminal showing panes, as its process (mux_cmd.c). */
int backmux_place_to_id(const struct backmux_store *user_store, const char *word, char *id, size_t idn, char *name, size_t nn);
/* Whether a running process was launched in a different PID namespace.
 * Brokered processes can receive control requests through their console. */
bool backmux_call_elsewhere(const struct backmux_run_record *r, const char *current_boot);
/* Does a Backmux process record this target's exit code? A console broker or a
 * waiter (-w, foreground, --rm, --restart) does; a plain -d process has none. */
bool backmux_call_records_exit(const struct backmux_run_record *r);
/* Wakes a wait on a process record when the record folder changes (an exit
 * stamp, a rewrite, a removal) or when the record's program exits. */
struct backmux_record_watch {
    struct backmux_event_watch w;
    const char *record_dir;
    pid_t pid;
    bool armed;
    bool pid_unwatched; /* a running pid the system cannot watch (no pidfd) */
};
void backmux_record_watch_init(struct backmux_record_watch *rw, const char *record_dir);
/* The pid to watch: the record's program when it runs in this PID namespace, else 0. */
pid_t backmux_record_watch_pid(const struct backmux_run_record *r);
/* Watches the record folder and pid. True when it armed the watch now: the
 * caller reads the record again before waiting, so a change between its read
 * and the watch is not missed. */
bool backmux_record_watch_arm(struct backmux_record_watch *rw, pid_t pid);
/* Waits up to left_ms (< 0: no limit) for a change, or at most 100 ms
 * where the system gives no event for the folder or the pid. */
unsigned backmux_record_watch_wait(struct backmux_record_watch *rw, int64_t left_ms);
void backmux_record_watch_close(struct backmux_record_watch *rw);
int backmux_wait_record_exit(const struct backmux_store *store, const struct backmux_run_record *wanted,
                             const char *label, long timeout_ms);
int backmux_wait_token_exit(const struct backmux_invocation *inv, const struct backmux_store *user_store,
                            const struct backmux_store *system_store, const char *token, long timeout_ms);
/* SIGPIPE-safe 1-byte signaling channel (Unix stream socketpair with
 * MSG_NOSIGNAL / SO_NOSIGPIPE, falling back to an O_CLOEXEC pipe when Unix
 * sockets are restricted). */
int backmux_signal_pipe_open(int fds[2]);
void backmux_signal_pipe_send(int fd, char b);
/* Waiter completion handshake: await parent's record-ready byte on
 * record_ready_fd (when >= 0), stamp exit status, then close done_fd. */
void backmux_mark_finished_and_notify(const struct backmux_store *store, const char *id, int status, pid_t pid,
                                      int record_ready_fd, int done_fd);
int backmux_foreground_exit_status(const struct backmux_store *store, const struct backmux_run_record *wanted);
int backmux_tail_log_until_exit(const struct backmux_store *store, const struct backmux_run_record *r,
                                bool from_end, bool follow_until_exit);
int backmux_print_run_log(const struct backmux_run_record *r);
int backmux_follow_indexed_log(const struct backmux_store *store, const struct backmux_run_record *r, bool from_end, bool follow);
/* Follow a plain process this process just launched (or redialed) in the
 * foreground: Ctrl-C goes to the program, Ctrl-Space ] leaves it running.
 * notify_fd (>= 0) is the waiter-done pipe closed after drain and stamp. */
int backmux_follow_launched_call(const struct backmux_invocation *inv, const struct backmux_store *store,
                                 const struct backmux_run_record *r, const char *label, int notify_fd, int live_fd);
void backmux_rollback_spawned_group(pid_t pid, pid_t pgid);
bool backmux_wait_target_group_gone(const struct backmux_run_record *r, int timeout_ms);
bool backmux_target_session_live(const struct backmux_run_record *r);
int backmux_deliver_session_signal(const struct backmux_run_record *r, int sig, bool *already_done);
bool backmux_wait_target_session_gone(const struct backmux_run_record *r, int timeout_ms);
bool backmux_kill_target_session(const struct backmux_run_record *r, int timeout_ms);
void backmux_wait_session_gone(pid_t sid, int timeout_ms);
bool backmux_after_signal(const struct backmux_run_record *r, int sig, int graceful, int timeout_ms);
/* Returns once the program and every other process of its group have exited
 * (wait_record.c). */
void backmux_wait_program_gone(const struct backmux_run_record *r);
const char *backmux_state_str(enum run_state s);
int backmux_prune_named(const struct backmux_store *store, const struct backmux_run_record *wanted,
                        const char *boot, bool allow_unknown, const char *op, bool *removed);
int backmux_prune_execution(const struct backmux_store *store, const struct backmux_run_record *wanted,
                            const char *boot, bool *removed);
/* allow_unknown also removes a process this shell cannot judge (one
 * from another PID namespace whose end was never recorded): for delete, rm -f
 * and purge all. op names the operation in diagnostics ("purge", "delete",
 * "remove"); NULL prints nothing, for a caller that reports in its own words.
 * Returns 0 removed, 2 refused (still running, unknown, being redialed), 4 the
 * record could not be unlinked (errno kept), 5 no such record. */
int backmux_prune_one_run_ex(const struct backmux_store *store, const char *id, const char *boot, bool allow_stale,
                          bool allow_unknown, const char *op, bool *removed);
/* --rm: wait (up to timeout_ms) for the process's reaper to stamp its exit,
 * then remove it, so the verb that ended or awaited it returns with the
 * name free. No-op for processes without --rm or already gone. */
void backmux_auto_remove_settle(const struct backmux_store *store, const char *id, const char *execution,
                                int timeout_ms);
/* The exit code of an --rm process removed in the last minute, by id prefix or
 * name: removal leaves it behind so `backmux wait` can still report it. */
void backmux_write_exit_note(const struct backmux_store *store, const struct backmux_run_record *r);
bool backmux_removed_execution(const struct backmux_store *store, const char *id, const char *execution,
                               int *code, int *term_signal);
bool backmux_auto_removed_exit(const struct backmux_store *store, const char *token, int *code);
bool backmux_record_matches_alias_intent(const char *command, const struct backmux_run_record *r, enum run_state st);
bool backmux_bridge_id_allowed(const char *id);
int backmux_report_not_found(const char *token);
int backmux_report_requires_root(const char *token);
struct backmux_restore {
    char dir[BACKMUX_PATH_MAX];
    const char *exec_path; /* borrowed from the process record */
    int argc;
    char **argv;           /* borrowed from the process record */
    char *shell_argv[2];   /* Shell on: the shell, borrowed */
    char *input;
    char note[BACKMUX_PATH_MAX + 160]; /* room for a directory's path */
};
/* workload false: the shell starts with nothing typed into it (a layout
 * starting an unsaved terminal again; never its old foreground program). */
int backmux_restore_plan(const struct backmux_run_record *r, bool workload, struct backmux_restore *p);
void backmux_restore_free(struct backmux_restore *p);
/* The retained process again, in the background, as a shell with nothing
 * typed into it (backmux_restore_plan with workload false). */
int backmux_start_retained_shell(const struct backmux_invocation *inv, const struct backmux_store *store,
                                 const struct backmux_run_record *r);
/* Ask the workspace that shows panes (chat/mux.<pid>.ask) and wait for its
 * answer: 0 and *answer "ok..." or "error WHY"; -1 when there was nobody
 * to ask (said on stderr). */
/* A linked machine's process, by its name (runtime/linked_find.c). */
struct backmux_linked_hit {
    char machine[ALIAS_MAX_LEN + 1], id[ID_STR_LEN], name[ALIAS_MAX_LEN + 1];
    bool running, tty;
};
/* How many linked machines' processes have the name word (prefix: whose
 * name starts with it); the first in hit. */
int backmux_linked_find(const struct backmux_store *store, const char *word, bool prefix, struct backmux_linked_hit *hit);
/* The process record a lone backmux TOKEN names (an ID, then a name), as
 * redial finds it: 1 found (its ID in out), 0 none, -2 ambiguous (said on
 * stderr), -1 unreadable. */
int backmux_find_record_token(const struct backmux_store *store, const char *token, char out[ID_STR_LEN]);
struct backmux_snapshot;
int backmux_mux_snapshot(const struct backmux_store *store, struct backmux_snapshot *snap);
struct backmux_peek_output {
    const struct backmux_render_options *render;
    const char *image;
    bool text, json, ruler, header, mcp;
};
int backmux_write_peek(const struct backmux_store *store, const struct backmux_run_record *record,
                       struct backmux_snapshot *snap, const struct backmux_peek_output *out);
int backmux_mux_pointer(const struct backmux_store *store, int argc, char **argv);
pid_t backmux_pick_target_terminal(const struct backmux_store *user_store, const char *verb);
int backmux_ask_terminal_pid(const struct backmux_store *user_store, pid_t target, const char *body, int wait_ms,
                             char *answer, size_t an);
int backmux_ask_terminal(const struct backmux_store *user_store, const char *body, int wait_ms, const char *verb,
                         char *answer, size_t an);
int backmux_collect_history(const struct backmux_store *store, const char *boot, bool include_lost, int *removed);
struct backmux_session_item;
int backmux_manager_recording(const struct backmux_session_item *item, const struct backmux_store *store,
                           const char *home, int argc, char **argv, bool json);
int backmux_select_record(const char *directory, bool system_allowed, const char *token, bool docker,
                          struct backmux_invocation *inv, struct backmux_resolved_target *target);
int backmux_resolve_action_token(const struct backmux_invocation *inv,
                                const struct backmux_store *current_user_store,
                                const struct backmux_store *system_store,
                                const char *command,
                                const char *token,
                                bool all,
                                struct backmux_resolved_target **targets_out,
                                int *count_out);

/* As backmux_resolve_action_token, for a caller with somewhere else to look
 * when the word names no process: nothing is reported, and a word that
 * cannot name one is 5, as one that names none. */
int backmux_resolve_quiet(const struct backmux_invocation *inv, const struct backmux_store *current_user_store,
                          const struct backmux_store *system_store, const char *command, const char *token,
                          struct backmux_resolved_target **targets_out, int *count_out);
/* Whether token names a process (or is malformed, which the caller reports);
 * false only for a well-formed token that matches nothing. Prints nothing. */
bool backmux_token_resolves(const struct backmux_invocation *inv,
                         const struct backmux_store *current_user_store,
                         const struct backmux_store *system_store,
                         const char *command,
                         const char *token);
/* Single-target prologue shared by logs/inspect/tail and the screen verbs:
 * resolve one token (*hit false: return rc), then the requires-root gate and
 * record load (*ok false: return rc). */
int backmux_resolve_single(const struct backmux_invocation *inv,
                        const struct backmux_store *user_store,
                        const struct backmux_store *system_store,
                        const char *command,
                        const char *verb,
                        const char *token,
                        struct backmux_resolved_target *out,
                        bool *hit);
int backmux_load_target_record(const struct backmux_resolved_target *target,
                            bool need_log,
                            struct backmux_run_record *r,
                            char *path,
                            size_t path_len,
                            bool *ok);

/* What a --restart policy decides once the program exits with status
 * (runtime/restart_policy.c); failures counts the failed runs so far. */
bool backmux_restart_policy_enabled(const char *policy);
bool backmux_restart_status_failed(int status);
bool backmux_restart_should_run_again(const char *policy, int status, int failures);

struct backmux_sandbox_cfg;
struct bm_masker;
struct backmux_restart_supervisor_cfg {
    const struct backmux_store *store;
    const char *id;
    const char *log_path;
    int handshake_fd;
    const char *resolved_exec_path;
    char **launch_argv;
    const char *restart_policy;
    int restart_delay_seconds;
    bool split_output;
    bool liveness_lock;
    const struct backmux_sandbox_cfg *sandbox_cfg;
    struct bm_masker *secret_masker;
    int record_ready_fd;
    int done_fd;
    int live_fd;
};
_Noreturn void backmux_run_restart_supervisor(const struct backmux_restart_supervisor_cfg *cfg);

/* The launched program's environment (runtime/child_env.c). Prepare, before
 * fork, the identity a program will have; apply, in the child, the recipe's
 * envc/env overrides (on a clean base when clean_base), HOME when home is
 * set, TERM for a terminal, and that identity. */
void backmux_child_identity_prepare(const char *id, const char *name, bool tty);
/* Reads each --secret from the vault that `backmux secret` manages: the user
 * store's, also when a root launch records its process in the system store.
 * When `out_masker` is non-NULL and `secretc > 0`, builds a secret masker from
 * the opened vault for write-time log/screen masking; free with
 * `backmux_child_secrets_free_masker`. */
struct bm_masker;
int backmux_child_secrets_prepare(const struct backmux_invocation *inv, const struct backmux_store *store,
                                  int secretc, char **secrets, struct bm_masker **out_masker);
void backmux_child_secrets_free_masker(struct bm_masker *masker);
void backmux_child_secrets_clear(void);
int backmux_apply_child_env(int envc, char **env, bool clean_base, const char *home);
struct backmux_secret_masker;
struct backmux_snapshot;
int backmux_secret_mask_frame(struct backmux_secret_masker *m, struct backmux_snapshot *snap);
struct backmux_secret_masker *backmux_secret_masker_open(const struct backmux_store *user_store, bool *out_error);
int backmux_secret_mask_buf(struct backmux_secret_masker *m, const void *buf, size_t len,
                            uint8_t **out, size_t *out_len);
int backmux_secret_mask_write(struct backmux_secret_masker *m, int fd, const void *buf, size_t len);
int backmux_secret_mask_write_wrapped(struct backmux_secret_masker *m, int fd, const void *buf, size_t len,
                                      const bool *wrapped_rows, int nrows);
int backmux_secret_mask_stream_write(struct backmux_secret_masker *m, int fd, const void *buf, size_t len);
int backmux_secret_mask_stream_finish(struct backmux_secret_masker *m, int fd);
void backmux_secret_masker_close(struct backmux_secret_masker *m);

/* Sandbox launch preparation and recipe persistence (runtime/sandbox_prep.c). */
struct backmux_sandbox_cfg;
int backmux_sandbox_prepare(const struct backmux_invocation *inv, const struct backmux_store *store,
                            const struct backmux_start_options *opts, const char *cwd,
                            struct backmux_sandbox_cfg **out, char *err_out, size_t err_cap);

/* Policy loading, sandbox merging, and terminal harness skip-permission flag
 * injection (runtime/policy_apply.c). */
struct backmux_policy_plan {
    int argc;
    char **argv; /* non-NULL only when argv was augmented with skip-permission flags */
};
int backmux_policy_prepare_sandbox(const struct backmux_invocation *inv, const struct backmux_store *store,
                                   const struct backmux_start_options *opts, const char *cwd,
                                   bool *allow_skip_perms_out, struct backmux_sandbox_cfg **sandbox_out,
                                   char *err_out, size_t err_cap);
int backmux_policy_apply(const struct backmux_invocation *inv, const struct backmux_store *store,
                         const struct backmux_start_options *opts, const char *cwd,
                         struct backmux_policy_plan *plan, struct backmux_sandbox_cfg **sandbox_out);
int backmux_policy_prepare_launch(const struct backmux_invocation *inv, const struct backmux_store *store,
                                  const struct backmux_start_options *opts, const char *cwd,
                                  int *argc_inout, char ***observed_out, char ***launch_out,
                                  struct backmux_sandbox_cfg **sandbox_out);
void backmux_policy_plan_free(struct backmux_policy_plan *plan);
void backmux_sandbox_exec_or_fail(const struct backmux_sandbox_cfg *cfg, int handshake_fd,
                                  const char *exec_path, char *const *argv);
int backmux_recipe_copy_sandbox(struct backmux_recipe *dst, const struct backmux_start_options *opts);
void backmux_recipe_free_launch_lists(struct backmux_recipe *r);
int backmux_report_start_failure(const char *name, int err_no, const char *detail);

/* Host-side sandbox proxy lifecycle and live network switching (runtime/sandbox_proxy.c). */
int backmux_sandbox_proxy_start(const struct backmux_store *store, const char *id,
                                struct backmux_sandbox_cfg *cfg, char *err_out, size_t err_cap);
int backmux_sandbox_network_live_switch(const struct backmux_invocation *inv,
                                        const struct backmux_store *user_store,
                                        const struct backmux_store *system_store,
                                        const char *home,
                                        const char *net_name,
                                        const char *target_token);

/* Message input, delivery and history (runtime/acp_msg.c). */
/* Validate the exact API byte count or trim line endings for CLI input. */
bool backmux_msg_stdin_size(const char *text, size_t *length);

struct bm_message_route;
int backmux_prepare_message(const struct backmux_store *store, const char *as, const char *target,
                            bool embedded, bool wait_reply, struct bm_message_route *route);
int backmux_message_sender(const struct backmux_store *store, const char *as, bool embedded, char id[ID_STR_LEN]);
int backmux_acp_msg_deliver(const struct backmux_store *target_store,
                            const char *target_id, const char *target_label, bool submit,
                            const struct bm_message_route *route,
                            const char *text,
                            size_t text_len);
int backmux_msg_history(const struct backmux_store *target_store,
                        const struct backmux_store *user_store,
                        const struct backmux_run_record *r,
                        const char *target_label,
                        const char *want);
bool backmux_acp_msg_has_pending(const struct backmux_store *store,
                                 const struct backmux_run_record *r);

void backmux_cleanup_mcp_bridge_dir(const struct backmux_store *store, const char *id);
void backmux_sandbox_expose_runtime_paths(struct backmux_sandbox_cfg *sb, int argc, char *const *argv);
bool backmux_sandbox_has_writable_symlink_component(const struct backmux_sandbox_cfg *sb, const char *path);
void backmux_sandbox_remove_dir_tree(const char *dir);
void backmux_sandbox_gc_stale_dirs(const char *store_base);
int backmux_sandbox_get_private_self_bin(const char *store_base, char *out_path, size_t out_cap,
                                         char *err_out, size_t err_cap);
int backmux_sandbox_collect_hidden_paths(const struct backmux_store *store, const char *home,
                                         char out[][BACKMUX_PATH_MAX], int cap);

#endif /* BACKMUX_RUNTIME_INTERNAL_H */
