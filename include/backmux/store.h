#pragma once
#ifndef BACKMUX_STORE_H
#define BACKMUX_STORE_H

#include "backmux/config.h"
#include "backmux/types.h"

int backmux_init_user_store_dir(const char *directory, struct backmux_store *store);
int backmux_init_user_store_from_home(const char *home, struct backmux_store *store);
int backmux_init_current_user_store(const char *home, struct backmux_store *store);
int backmux_ensure_user_store_for_current_user(struct backmux_store *store);
int backmux_ensure_invoking_user_store(const struct backmux_invocation *inv, struct backmux_store *store);
int backmux_init_system_store(struct backmux_store *store);
int backmux_ensure_system_store(struct backmux_store *store);
int backmux_write_record_atomic(const char *dir, const struct backmux_run_record *r, int argc, char **argv, char *out_json_path, size_t out_n);
int backmux_write_public_index_atomic(const struct backmux_store *store, const struct backmux_run_record *r,
                                     const char *observed_ports_csv);
/* Stamp the exit of the run whose program is pid (0: whatever the record
 * names). status is a wait status, or BACKMUX_STATUS_LOST: how the run
 * ended is not known (state "lost", shown as Lost; no exit code). -1 when the record is not there yet - or names another pid: this
 * run's launcher has not written it yet (a redial reuses the id), so the
 * caller retries; 1 when it was purged (final). */
#define BACKMUX_STATUS_LOST (-1)
int backmux_mark_run_finished(const struct backmux_store *store, const char *id, int status, pid_t pid);
/* Consume the launcher's publication signal or EOF and close the descriptor. */
void backmux_wait_record_ready(int fd);
/* Prior-boot reconciliation for local unstamped records (src/store/reconcile.c).
 * Stamps state="lost" without fabricating an exit code, updates the public
 * index if present, and unlinks the dead console socket inside console_dir.
 * Never touches remote records (recipe.has_host) or read-only/unowned stores. */
bool backmux_record_needs_prior_boot_reconcile(const struct backmux_run_record *r, const char *current_boot);
int backmux_reconcile_prior_boot_record(const struct backmux_store *store, const char *id, const char *current_boot);
void backmux_reconcile_prior_boot(const struct backmux_store *store);
/* Store-wide advisory lock (see atomic.c); -1 means proceed unlocked. */
int backmux_store_lock(const char *record_dir);
void backmux_store_unlock(int fd);

/* Two-phase creation, step 1: derive a collision-free hashed run id
 * (backmux-run-v1 material: exe, cwd, timestamp_ns, launcher pid, argc, argv[],
 * counter; <=1024 probes) and hold its .<id>.reserve marker (O_EXCL 0600).
 * A candidate colliding with ANY existing store material (record, .log,
 * .reserve, .sock, public projection) is skipped. Remove the marker with
 * backmux_abort_run_reservation after publishing the record or aborting. */
int backmux_reserve_run_id(const struct backmux_store *store,
                        const char *resolved_exec_path,
                        int argc, char **argv,
                        const char *cwd,
                        int64_t start_unix_ns,
                        char out_id[ID_STR_LEN]);
void backmux_abort_run_reservation(const struct backmux_store *store, const char *id);
/* Redial's claim on an existing process: the same .<id>.reserve, held under an
 * exclusive flock for the whole launch. A second redial of the process waits
 * here, then sees the first one's record, so one id never gets two
 * programs (checking "not running" and launching are otherwise separate
 * steps, and a burst of redials all passed the check). A lock, not O_EXCL
 * alone, so a launcher that died mid-launch leaves no claim behind. Release
 * the claim with backmux_release_existing_run after publishing or aborting.
 * Returns the locked fd, or -1 with errno. */
int backmux_claim_existing_run(const struct backmux_store *store, const char *id);
void backmux_release_existing_run(const struct backmux_store *store, const char *id, int fd);
/* For purge, under the store lock: true while a redial is launching the
 * process (its claim is held). Why: the redial wrote its running record only at
 * the end of the launch, so a purge in between removed a process that was
 * starting. An unheld claim is a dead launcher's litter, removed here, since
 * the record it belongs to is about to go and nothing else would. */
bool backmux_existing_run_claimed(const struct backmux_store *store, const char *id);
/* Initialize common launch fields: IDs, group identity, timestamps, state,
 * owner, and log path. Callers add recipe and observed metadata. */
void backmux_record_init_running(struct backmux_run_record *r,
                              const char *id,
                              const char *log_path,
                              pid_t pid, pid_t pgid, pid_t sid,
                              int64_t start_unix_ns,
                              int64_t created_unix_ns);
/* Keep process settings and recent outcomes when replacing a launch. */
void backmux_record_continue(struct backmux_run_record *next, const struct backmux_run_record *prior);
bool backmux_same_execution(const struct backmux_run_record *a, const struct backmux_run_record *b);
bool backmux_execution_code(const struct backmux_run_record *current, const struct backmux_run_record *wanted, int *code);
int backmux_load_record(const char *path, struct backmux_run_record *r);
/* A record from its JSON text, as backmux_load_record reads a file: 0, or
 * -1 when the text is not a record. */
int backmux_parse_record_json(const char *json, struct backmux_run_record *r);
void backmux_free_run_record(struct backmux_run_record *r);
/* Initialize launch history from borrowed launch arguments and settings. */
void backmux_record_initial_launch(struct backmux_run_record *r, int argc, char **argv, const char *cwd);
void backmux_unlink_log_artifacts(const char *log_path);
/* The caller holds the store lock while replacing the record or its saved frames. */
void backmux_unlink_saved_frames(const struct backmux_store *store, const char *id);
bool backmux_owns_console(const struct backmux_store *store, const char *id, pid_t broker);
void backmux_sweep_auth_wraps(const char *store_base);
struct backmux_history {
    char name[ALIAS_MAX_LEN + 1];
    int64_t created_ns;
    bool log_protected, recording_protected;
};
/* Keep Running: whether purge all leaves this process running. The person's
 * setting for this run when there is one; otherwise on for a process without
 * a broker (a service) and off for any other. Saving does not change it. */
bool backmux_process_keep_running(const struct backmux_run_record *r);
int backmux_history_read(const struct backmux_store *store, const char *id, struct backmux_history *history);
int backmux_history_write(const struct backmux_store *store, const char *id, const struct backmux_history *history);
int backmux_history_retain_name(const struct backmux_store *store, const struct backmux_run_record *r);
bool backmux_media_exists(const struct backmux_store *store, const char *id, const char *suffix);
struct backmux_coverage {
    bool log_gap, run_gap, screen_gap;
    uint64_t log_end, run_ns, screen_ns;
};
struct backmux_coverage backmux_coverage_read(const struct backmux_store *store, const char *id);
void backmux_coverage_print(FILE *out, const struct backmux_coverage *c);
struct backmux_session_item {
    struct backmux_coverage coverage;
    char id[ID_STR_LEN], name[ALIAS_MAX_LEN + 1];
    char machine[ALIAS_MAX_LEN + 1]; /* a linked machine's process: that machine's name; "" here */
    int64_t created_ns;
    uint64_t log_bytes, recording_bytes;
    bool has_record, saved, protected, lost, log, recording, log_protected, recording_protected;
};
int backmux_session_list(const struct backmux_store *store, struct backmux_session_item **out, size_t *count);
bool backmux_recording_duplicate(int dir, const char *name, const struct stat *st);
bool backmux_recording_suffix(const char *suffix);
bool backmux_recording_exists(const struct backmux_store *store, const char *id);
/* Disk allocation at the process-list snapshot. UINT64_MAX means unknown. */
uint64_t backmux_pinot_allocated(int dir, const char *name);
int backmux_remove_pinot(int dir, const char *name);
uint64_t backmux_recording_allocated_at(int dir, const char *id);
int backmux_recording_disk_bytes(const struct backmux_store *store, uint64_t *bytes);
/* Choose a name shared by processes and operator inboxes, honoring records,
 * pending launch reservations and live inboxes. The caller holds the store
 * lock and records its claim before releasing it. */
int backmux_pick_run_name_locked(const struct backmux_store *store, const char *id, const char *requested,
                              char out[ALIAS_MAX_LEN + 1]);
int backmux_run_name_exists(const struct backmux_store *store, const char *name, const char *ignore_id);
int backmux_generate_run_name_for_id(const struct backmux_store *store, const char *id, const char *requested,
                                  char out[ALIAS_MAX_LEN + 1]);
const char *backmux_record_execution_type(const struct backmux_run_record *r);
/* True when argv starts an ACP broker (`backmux acp _serve ...`). */
bool backmux_argv_is_acp_broker(int argc, char *const *argv);
/* True when record r is an ACP broker (explicit flag or `acp _serve` argv). */

/* Terminal state (src/store/term_state.c). */
bool backmux_argv_is_hosting_shell(int argc, char **argv);
/* Look at the live terminal of r (running, on a PTY) and fill *t: 0 when
 * observed, -1 when the process cannot be read, which says nothing about
 * whether it is idle or has ended. */
int backmux_observe_terminal(const struct backmux_run_record *r, struct backmux_term_state *t);
void backmux_free_term_state(struct backmux_term_state *t);
/* Observe a running terminal process and, when what it is doing changed,
 * keep the observation in its record (only a record this user owns). The
 * rewrite re-reads the record under the store lock. 0, or -1 when the
 * record could not be written. */
int backmux_refresh_terminal(const char *record_dir, const char *id);
int backmux_load_public_index(const char *path, struct backmux_public_index *pi);
int backmux_load_public_index_by_id(const struct backmux_store *store, const char *id, struct backmux_public_index *pi);
int backmux_load_record_by_id(const char *dir, const char *id, struct backmux_run_record *r, char *path, size_t n);

/* THE id resolver: exact 12-hex id if its file exists, else a prefix matching
 * exactly one <id>.json in dir. Works on record and public-index directories. */
/* 0 one match, -1 none (or an error), -2 several. */
int backmux_resolve_record_id(const char *dir, const char *token, char *resolved, size_t n);

/* Record iteration: fn runs per <id>.json with the loaded record, or r == NULL
 * when the file is corrupt (unloadable, invalid, or embedded id != filename).
 * The record is freed after fn returns; a nonzero return stops the walk and
 * becomes backmux_for_each_record's return value. An unopenable dir walks empty. */
typedef int (*backmux_record_fn)(const char *id, const char *path, struct backmux_run_record *r, void *ctx);
/* The checked walk also returns -1 for directory and path errors. */
int backmux_walk_records_checked(const char *record_dir, backmux_record_fn fn, void *ctx);
int backmux_for_each_record(const char *record_dir, backmux_record_fn fn, void *ctx);

/* Per-user settings (settings.c): "<home>/.config/backmux/config", one
 * "name value" line per setting; the person's own symlinks along that path
 * are followed. get: 0 with the value, 1 when unset, -1 on error. put
 * rewrites the file atomically, 0600 (value NULL removes the setting); it
 * runs with the caller's own rights only - never as root in another user's
 * home. */
int backmux_settings_path(const char *home, char *out, size_t n);
int backmux_settings_get(const char *home, const char *name, char *value, size_t n);
/* On success, changed reports whether this write replaced or removed the file. */
int backmux_settings_update(const char *home, const char *name, const char *value, bool *changed);
int backmux_settings_put(const char *home, const char *name, const char *value);
/* Writes multiple settings in one atomic temp-file + fsync + rename. */
int backmux_settings_put_many(const char *home, const char *const *names, const char *const *values, size_t count);
/* Whether HTML and MP4 exports use the CRT view (true unless export-crt is "off"). */
bool backmux_export_crt_default(const char *home);
/* Last used export destination and HTML playback/control preferences. */
struct backmux_export_prefs {
    char dest[BACKMUX_PATH_MAX];
    double speed;
    uint16_t font_size; /* 0 = Fit, else 8..128 */
    uint32_t controls;
    bool crt;
    bool autoplay;
    bool loop;
};
bool backmux_export_speed_valid(double speed);
void backmux_export_speed_format(char *out, size_t size, double speed);
void backmux_export_prefs_load(const char *home, struct backmux_export_prefs *out);
void backmux_export_prefs_save(const char *home, const struct backmux_export_prefs *prefs, bool save_html_opts);
/* True when first-run setup has not been answered yet: home is known, wizard
 * is unset, default-agent is unset (or "none"), and agent-features is not off. */
bool backmux_setup_is_pending(const char *home);
/* Initial mux command for backmux shell: 0 on first start (wizard unset and
 * default-agent unset), else 'c' on every non-first start (exact dev rule). */
unsigned char backmux_shell_start_cmd(const char *home);
/* True when s is a valid ACP registry agent ID: [a-z0-9][a-z0-9-]*, 1..=64 chars. */
bool backmux_valid_agent_id(const char *s);
/* The folder of the saved layouts: layouts beside the settings file
 * (~/.config/backmux/layouts). */
int backmux_layouts_dir(const char *home, char *out, size_t n);
/* The process records that layouts hold for panes of unsaved processes
 * (layout_records.c): record ID's file as one line (free it), or NULL.
 * drop removes "record ID" from every layout (backmux save); put adds it
 * to each layout with a pane of ID and no record line (backmux manager
 * unsave). */
char *backmux_record_json_line(const char *record_dir, const char *id);
/* Return the number of matching layouts that failed to write. */
int backmux_layouts_drop_record(const char *home, const char *id);
/* Return failed layout updates, or -1 if the source record could not be read. */
int backmux_layouts_put_record(const char *home, const char *record_dir, const char *id);
/* Takes the process out of every layout, its pane lines and its record
 * line. Count and name successful writes. Report failed writes separately. */
int backmux_layouts_forget(const char *home, const char *id, char *names, size_t cap, int *failures);
#define BACKMUX_FX_MIN_PERCENT 20
#define BACKMUX_FX_MAX_PERCENT 500
/* Return 0 for invalid input. Saved settings may use the older speed range. */
int backmux_fx_percent(const char *value, bool saved);
/* The layout that loads into zone Z (1-9) when the machine's first
 * terminal starts: the setting "layout-default-Z NAME" (backmux layout
 * default). A layout autoloads into one zone at most, and a zone has one
 * layout. get: 0 with the name, 1 when none, -1 on error. set with zone 0
 * clears NAME's zone; with 1-9 it moves NAME there and replaces the zone's
 * layout. */
int backmux_autoload_get(const char *home, int zone, char *name, size_t n);
int backmux_autoload_set(const char *home, const char *name, int zone);
/* Calls fn for each setting whose name starts with prefix, in file order,
 * with the rest of the name and the value. Stops at fn's first nonzero
 * return, which it returns; 0 when there is no file. */
typedef int (*backmux_setting_fn)(const char *rest, const char *value, void *ctx);
int backmux_settings_each(const char *home, const char *prefix, backmux_setting_fn fn, void *ctx);

/* Configured remote machines (remotes.c): a "remote.NAME COMMAND" setting
 * for each, in the order they were added. COMMAND is the command line that
 * reaches the machine (ssh host, boat ssh ID --, ...); Backmux adds one more
 * word to it: the shell command to run there. */
#define BACKMUX_REMOTE_MAX 16
struct backmux_remote {
    char name[ALIAS_MAX_LEN + 1];
    char command[BACKMUX_PATH_MAX]; /* as saved: words, quoted as a shell reads them */
    int color;                      /* its color, 0 to BACKMUX_REMOTE_COLORS - 1: as set, else its place in the list */
    bool linked;                    /* backmux remote link: its processes are listed here */
};
/* Up to BACKMUX_REMOTE_MAX machines into list; the count, or -1. */
int backmux_remotes_read(const char *home, struct backmux_remote *list, int max);
/* 0 with the machine, 1 when no machine has that name, -1 on error. */
int backmux_remote_find(const char *home, const char *name, struct backmux_remote *out);
/* The palette of machine colors (console/mux_links.c) has this many. */
#define BACKMUX_REMOTE_COLORS 8
/* Sets the color of machine name ("color.NAME N"), or with -1 drops it so
 * its place picks it again; 0 or -1 (EINVAL). A machine that links this one
 * and has no entry here keeps its color the same way. get: the color set,
 * or -1. */
int backmux_remote_color_put(const char *home, const char *name, int color);
int backmux_remote_color_get(const char *home, const char *name);
/* Last recorded status line, or an empty string when no observation is available. */
void backmux_link_status(const struct backmux_store *store, const char *name, char *out, size_t n);
/* The colors by name: blue, orange, purple, teal, red, green, pink, brown.
 * name: "" for none; parse: -1 for none. */
const char *backmux_remote_color_name(int color);
int backmux_remote_color_parse(const char *word);
/* A machine that links this one and was renamed here (backmux remote
 * rename) leaves <store>/links/OLD.renamed naming the new name, so the old
 * name still reaches it (remotes.c). True with the name it has now in out,
 * following up to four renames; false when name was not renamed. */
bool backmux_link_renamed(const struct backmux_store *store, const char *name, char *out, size_t n);
/* Marks the machine linked or not ("link.NAME on" in the settings); 0 or -1. */
int backmux_remote_enable(const char *home, const struct backmux_remote *source);
int backmux_remote_link_put(const char *home, const char *name, bool on);
/* Replace the selected entry under the settings lock. ESTALE rejects a changed source. */
int backmux_remote_move(const char *home, const struct backmux_remote *source, const char *name);
/* Save (argc > 0) or remove (argc 0) a machine. Report ENOEXEC for an
 * empty program, EILSEQ for control characters, E2BIG for a command that
 * does not fit and ENOSPC for more than BACKMUX_REMOTE_MAX entries. */
int backmux_remote_put(const char *home, const char *name, int argc, char **argv);

/* Operator inboxes (inbox.c): replies for a sender outside any process, under a
 * generated name, in <store base>/inbox/. A name and its messages expire after
 * BACKMUX_INBOX_TTL_S unused. find: 0 and the name already given to key, 1 none
 * (expired names are removed on the way). claim: give name to key (fails with
 * EEXIST if it is taken). deliver: append one message (ENOENT: no live inbox).
 * read: call fn for each live message past from_off in order. A positive
 * return stops after that message. A negative return leaves the message
 * for the next read. *end_off is where to read from
 * next. Returns 1 if fn saw a message, 0 if none, -1 on error. Text handed to
 * fn has had control characters removed. */
typedef int (*backmux_inbox_fn)(time_t at, const char *from, const char *text, size_t len, void *ctx);
int backmux_inbox_dir(const struct backmux_store *s, char *out, size_t n);
bool backmux_inbox_live(const struct backmux_store *s, const char *name);
/* Seconds until name stops being live by the clock, 0 if it is not live now.
 * Expiry is a time, not an event: a waiter bounds its wait by this. */
long backmux_inbox_live_left_s(const struct backmux_store *s, const char *name);
/* The path of name's message file, which may not exist yet. */
int backmux_inbox_msgs_path(const struct backmux_store *s, const char *name, char *out, size_t n);
void backmux_inbox_touch(const struct backmux_store *s, const char *name);
int backmux_inbox_find(const struct backmux_store *s, const char *key, char *name, size_t n);
int backmux_inbox_owner(const struct backmux_store *s, const char *name, char *program, size_t n);
int backmux_inbox_claim(const struct backmux_store *s, const char *name, const char *key);
int backmux_inbox_deliver(const struct backmux_store *s, const char *name, const char *from, const char *text, size_t len);
off_t backmux_inbox_size(const struct backmux_store *s, const char *name);
int backmux_inbox_read(const struct backmux_store *s, const char *name, off_t from_off, off_t *end_off, backmux_inbox_fn fn, void *ctx);
/* How far into the inbox has been shown, and moving that mark forward. */
off_t backmux_inbox_seen(const struct backmux_store *s, const char *name);
int backmux_inbox_mark_seen(const struct backmux_store *s, const char *name, off_t off);
/* The person's chat name: the key it is claimed under. rename (the caller
 * holds the store lock) claims to under key and marks from "renamed": live
 * while touched, never found by key. A name a rename gave up can be taken
 * back. EEXIST: to is a process's name or another inbox's. release removes
 * a name a rename gave up, and nothing else. */
void backmux_inbox_person_key(char *key, size_t n);
bool backmux_inbox_renamed(const struct backmux_store *s, const char *name);
int backmux_inbox_rename(const struct backmux_store *s, const char *from, const char *to, const char *key);
void backmux_inbox_release(const struct backmux_store *s, const char *name);
/* The person's conversation log (store/chat_log.c). path: <store>/chat/
 * NAME.WHAT, the directory made. log_line: one line in or out, into
 * NAME.log. log_inbox: the inbox named inbox into into.log, each message
 * once, whoever reads it first; from: where the log starts when it has never
 * read this inbox. */
int backmux_chat_path(const struct backmux_store *s, const char *name, const char *what, char *out, size_t n);
void backmux_chat_log_line(const struct backmux_store *s, const char *name, bool mine, const char *peer,
                           const char *text, size_t len);
void backmux_chat_log_inbox(const struct backmux_store *s, const char *inbox, const char *into, off_t from);

#endif /* BACKMUX_STORE_H */
