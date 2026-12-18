#pragma once
/* Application ABI. Rust owns the compositor session and the wait buffers.
 * C borrows the buffers for one call. Only the opaque console retains the
 * store pointer, which the caller keeps valid until backmux_mux_run returns. */
#include <poll.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

struct backmux_store;
struct backmux_help_view;
struct backmux_help_page;

/* Borrow the optional home, configured names and argv for this call. The caller
 * owns out (n bytes), which may be NULL for a predicate. Only built-in and
 * explicitly configured programs qualify for automatic message input. */
enum bm_agent_mode { BM_AGENT_LABEL, BM_AGENT_INPUT, BM_AGENT_PROGRAM };
bool bm_agent_match(const char *home, const char *extra, const char *const *argv, int argc,
                    int mode, char *out, size_t n);

/* On success the caller owns *buf and releases it with bm_bytes_free(*buf, *len).
 * A missing registry returns NULL and zero bytes. The error buffer is borrowed. */
int bm_mcp_registry_bytes(uint8_t **buf, size_t *len, char *err, size_t err_cap);

/* The caller owns context and the input strings for the call. Each row and
 * its strings are borrowed until emit returns. Redacted rows omit user,
 * argv and saved. Scope uses the backmux_list_scope values. The optional
 * filter borrows each ID for one call before the collector observes it. */
struct bm_process_row {
    const char *id, *name, *type, *user, *shell, *command, *state;
    const char *const *argv;
    int argc, pid;
    bool saved, redacted;
};
typedef bool (*bm_process_filter)(void *context, const char *id);
typedef void (*bm_process_emit)(void *context, const struct bm_process_row *row);
int bm_process_list(const char *directory, int scope, bool all, const char *name,
                    bm_process_filter filter, bm_process_emit emit, void *context);

/* The name is borrowed for this call. On success free *out with free().
 * The returned text excludes embedded records. Failure returns an errno. */
int bm_layout_read(const char *name, char **out);
/* All row pointers are borrowed for one callback. A missing time is NULL.
 * A startup zone of zero means no default was found. The host owns context
 * throughout the call. On success free *table with free(). */
struct bm_layout_row {
    const char *name, *saved_utc;
    unsigned panes, processes, startup_zone;
    bool format_supported;
};
typedef void (*bm_layout_emit)(void *context, const struct bm_layout_row *row);
int bm_layout_list(bm_layout_emit emit, void *context, char **table);

/* Strings and buffers are borrowed for the call. Both path outputs hold
 * BACKMUX_PATH_MAX bytes. A null home selects the invoking user's home.
 * The caller supplies a replacement name for rename, otherwise zone -1
 * removes a layout and 0..9 clears or sets the default. The message buffer
 * holds cap bytes. Status 2 means the file changed but the setting failed. */
int bm_layout_paths(const char *explicit_home, char *home, char *dir);
bool bm_layout_file(const char *path, bool require_readable);
int bm_layout_edit(const char *home, const char *name, const char *replacement,
                   int zone, char *message, size_t cap);

struct bm_broker_request {
    const char *store, *name, *host, *cwd, *agent, *policy, *role, *system_prompt;
    const char *const *refs, *const *dirs;
    char **argv;
    int ref_count, dir_count, argc;
    bool vault, allow_system;
};
/* The worker owns the request, arrays and strings until return. The
 * publication callback borrows the broker's process record for one call. */
int bm_launch_broker(const struct bm_broker_request *request, void *context);

/* One isolated launch. The worker owns every string and null-terminated
 * array through bm_launch_start. The callback borrows the publication for
 * one call after publication or when reporting an existing execution. */
struct bm_launch_request {
    const char *store, *name, *host, *restart, *policy, *working;
    char **argv, **env, **secrets;
    int cols, rows;
    bool tty, interactive, split_output, wait, auto_remove, allow_system, create;
};
struct bm_launch_publication {
    const char *store, *process, *execution, *run_id;
    int64_t start_ns;
    int pid, broker_pid;
    bool records_exit, auto_remove, console, split_output, system_store, already_running, foreground;
};
/* Native panes borrow the store directory, null-terminated argument vector
 * and optional strings for this call. The caller supplies space for the
 * 12-digit process ID and terminator, and a diagnostic buffer on failure. */
struct bm_view_cleanup;
struct bm_terminal {
    const char *directory;
    const char *const *argv;
    const char *cwd, *name, *prefix;
    bool auto_remove;
    /* Optional caller-owned slot, initially NULL. On success release the
     * returned handle exactly once, even if the pane cannot be placed. */
    struct bm_view_cleanup **cleanup;
};
/* Zero means published. EILSEQ rejects non-UTF-8 input before submission.
 * EEXIST means the name was taken. Never retry a negative result. */
int bm_terminal_start(const struct bm_terminal *request, char *id, size_t capacity, char *error, size_t size);
/* Local pane edits borrow all strings for this call. A null name saves.
 * The caller owns the optional diagnostic buffer. Zero means committed,
 * including a warning about secondary writes. EILSEQ precedes any change. */
int bm_pane_edit(const char *directory, const char *id, const char *name, char *message, size_t size);

/* Borrow strings until return. The caller owns the 13-byte started ID
 * and error buffer. EILSEQ permits CLI fallback before submission.
 * Other failures return the negative CLI status. */
int bm_pane_launch_record(const char *directory, const char *target, const char *source, const char *cwd,
                          bool launch, char started[13], char *error, size_t size);

/* Consume the handle. With end set, request shutdown of this execution. */
void bm_view_release(struct bm_view_cleanup *cleanup, bool end);

int bm_launch_start(const struct bm_launch_request *request, void *context);
/* Resolve both selectors in one store. The caller owns out. A null source
 * inherits the worker's BACKMUX_ID. Strings are borrowed until return. */
struct bm_record_selection {
    char store[17], recipe[13], source[13];
    bool system;
};
int bm_select_recipe(const char *directory, bool system_allowed, const char *target, const char *source,
                     struct bm_record_selection *out);
/* All IDs are borrowed until return. A running start reports the current
 * record through the same callback without publishing another execution. */
enum bm_retained_action { BM_START, BM_RESTART, BM_RECALL, BM_RECORD_LAUNCH, BM_RECORD_RELAUNCH };
int bm_launch_retained(const char *store, const char *process, bool system, int action,
                       const char *source, void *context);
/* Borrow the store, process and execution IDs through the call. The caller
 * owns inactive, which reports that the target was already inactive. */
enum bm_termination { BM_END, BM_STOP, BM_KILL };
int bm_terminate(const char *store, const char *process, const char *execution, bool system, int action, bool *inactive);
void bm_launch_published(void *context, const struct bm_launch_publication *publication);

/* Borrow the null-terminated page and optional reader variables for this call. */
void bm_print_help(const char *const *lines, const struct backmux_help_view *view);
/* Borrows the sentinel-terminated page table and NUL-terminated query for
 * this call. Returns true if the search printed at least one match. */
bool bm_search_help(const struct backmux_help_page *pages, const char *query,
                    bool agent, bool tasks_only);
struct th_state;
/* The renderer borrows the masked screen for one call. On success the
 * caller owns *bytes and releases it with free() after reading *len bytes. */
int bm_render_recording(const struct th_state *screen, bool png, unsigned char **bytes, size_t *len);
/* The run index borrows both strings until output completes. Returns
 * zero on success or a positive errno. */
int bm_recording_runs(const char *directory, const char *id, bool json);
/* The application opens a local log after checking the caller's scope.
 * Both strings are borrowed only during open. On success the caller owns
 * one snapshot until close. Each visit starts at the beginning of the
 * same captured byte ranges. The sink borrows unmasked bytes for one call
 * and returns false to stop. No callback or context survives the visit.
 * Open and visit return zero or a positive errno. */
struct bm_log_snapshot;
typedef bool (*bm_log_sink)(void *ctx, bool stderr_stream, const unsigned char *bytes, size_t len);
int bm_log_open(const char *directory, const char *id, struct bm_log_snapshot **out);
int bm_log_visit(const struct bm_log_snapshot *snapshot, bm_log_sink sink, void *ctx);
/* The snapshot owns both identity strings through close. An empty execution
 * identifies a record without an execution ID. Follow borrows wake_fd until
 * return. It starts at byte zero and stops on cancellation, sink rejection,
 * execution change or exit. It leaves the captured ranges unchanged. */
const char *bm_log_identity(const struct bm_log_snapshot *snapshot, const char **execution);
int bm_log_follow(const struct bm_log_snapshot *snapshot, int wake_fd, bm_log_sink sink, void *ctx);
void bm_log_close(struct bm_log_snapshot *snapshot);
/* The caller owns all buffers. Input strings are NUL-terminated and
 * borrowed for one call. On success begin and remember write one
 * NUL-terminated string, and exit writes one recorded status. A negative
 * code in remember means no exit status was available at replacement. */
/* Borrow cwd and optional broker argv until return. The caller owns out,
 * which receives a NUL-terminated local history scope on success. */
bool bm_project_scope(const char *cwd, int argc, char *const *argv, char *out, size_t cap);
bool bm_execution_begin(char *out, size_t cap);
bool bm_execution_remember(const char *id, const char *prior, int code, int signal, char *out, size_t cap);
bool bm_execution_exit(const char *id, const char *prior, int *code);
/* Every view identifies the selected local store. Inputs are borrowed
 * for one call. On success the caller owns the snapshot and borrows all
 * strings until bm_process_close. The optional details string contains
 * private JSON for info or inspect. An absent exit code is -1.
 * The watch borrows the wake descriptor until close. The application
 * reads the record again after arming. Calls return zero or an errno. */
struct bm_process_snapshot;
struct bm_process_watch;
struct bm_process_fields {
    const char *store, *id, *name, *execution, *recent, *state, *type, *details;
    int64_t start_ns;
    int pid, broker_pid, watch_pid, exit_code, term_signal;
    bool records_exit, auto_remove, console, acp, multi;
};
enum bm_process_view { BM_OBSERVE, BM_INFO, BM_INSPECT, BM_INSPECT_MASKED };
int bm_process_open(const char *directory, const char *token, int view, struct bm_process_snapshot **out,
                    struct bm_process_fields *fields);
/* Borrow directory through return. Copy the nearest running ancestor's record and
 * execution IDs into caller-owned buffers. Both are empty without a match. */
int bm_caller_record(const char *directory, char *id, size_t n, char execution[33]);
/* Sender verification uses the host process and its session claim. Strings
 * are borrowed until return. The caller owns the copied route and must
 * release a successful wire buffer with free(). */
struct bm_message_route {
    char id[65], label[130], console_from[130], operator_name[65], inbox[65];
    bool is_operator, reply, made;
};
int bm_message_prepare(const char *user_dir, const char *session, const char *target,
                       struct bm_message_route *route);
int bm_message_inbox(const char *user_dir, const char *inbox, const char *from,
                     const char *text, size_t length);
/* Read this outside sender's inbox. A negative wake_fd lists retained
 * messages once. Otherwise monitor unread messages until wake_fd is readable.
 * A null sender announces the inbox. False rejects the current row and stops
 * before marking it read. The callback receives unmasked text. Mask it before display.
 * All pointers and the fd are borrowed through return.
 * Row strings expire when emit returns. */
enum bm_inbox_status {
    BM_INBOX_OK, BM_INBOX_MISSING, BM_INBOX_MANAGED, BM_INBOX_EXPIRED,
    BM_INBOX_READ_FAILED, BM_INBOX_MARK_FAILED, BM_INBOX_STOPPED
};
typedef bool (*bm_inbox_emit)(void *context, const char *name, int64_t timestamp, const char *sender,
                              const char *text, const char *rendered);
int bm_inbox_read(const char *directory, int wake_fd, bm_inbox_emit emit, void *context);

int bm_message_wire(const char *from, bool op, bool safe, bool submit, const char *text,
                    size_t length, char **out, size_t *size);

/* All inputs are borrowed until return. Row pointers expire when emit returns.
 * Text contains a masked preview unless want selects a full message. A null
 * row checks cancellation during a filtered scan. Return an errno to stop. */
struct bm_message_row {
    const char *id, *sender, *status, *text, *rendered;
    size_t length, rendered_length;
    int64_t timestamp;
    bool truncated;
};
typedef int (*bm_message_emit)(void *, const struct bm_message_row *);
int bm_process_messages(const struct bm_process_snapshot *snapshot, const char *user_dir,
                        const char *want, bm_message_emit emit, void *context);

/* The snapshot owns the array and strings until the next port query or close.
 * A partial result omits some process descriptors or socket tables. */
int bm_process_ports(struct bm_process_snapshot *snapshot, const char *const **items, size_t *count, bool *partial);
/* Start and finish a sample on the same snapshot. The caller owns the
 * result. Empty display strings indicate unavailable measurements. */
struct bm_process_stats {
    double cpu_percent;
    uint64_t rss_bytes;
    size_t pids;
    char cpu[32], memory[32];
};
/* Borrow the snapshot and context for the call. The application filters
 * the visible table to the returned group and descendants before exposure.
 * Copy each name before returning. The CLI lends its options until return. */
typedef void (*bm_tree_emit)(void *, int pid, int parent, int group, int session, const char *name);
int bm_tree_walk(const struct bm_process_snapshot *snapshot, bm_tree_emit emit, void *context,
                 int *group, int *session, bool *partial);
int bm_top_cli(const struct bm_process_snapshot *snapshot, int argc, char *const *argv);
void bm_stats_begin(struct bm_process_snapshot *snapshot);
void bm_stats_finish(struct bm_process_snapshot *snapshot, struct bm_process_stats *result);
void bm_process_close(struct bm_process_snapshot *snapshot);
int bm_process_watch_open(const char *directory, int pid, int wake, struct bm_process_watch **out);
int bm_process_watch_wait(struct bm_process_watch *watch, int timeout_ms);
void bm_process_watch_close(struct bm_process_watch *watch);
/* Copy the root-managed store path for a privileged caller. The caller
 * owns the output buffer. An absent store returns ENOENT. */
int bm_process_system_directory(char *out, size_t cap);
/* Inputs are borrowed for this call. The caller owns the complete result.
 * admit runs synchronously after selection and before pruning. A false
 * return cancels removal. The caller owns context until this call returns.
 * Zero means removed. Failures use native status codes, including 12 when
 * another execution replaced the selected one. No force option is exposed. */
struct bm_removal {
    char store[17], process[13], execution[33], label[65], layouts[512];
    int layout_count, layout_write_failures;
    bool system_store, saved;
};
typedef bool (*bm_record_admit)(void *context);

/* A null store selects the personal store. Requests borrow arguments until return. Row and result strings
 * live only for their callback. A null system means no matching cached probe.
 * The link status is the last recorded state, independent of link enablement.
 * The caller owns wake_fd through return. Readability cancels a probe or
 * ends the initial wait for an enabled link. Pass -1 for no cancellation. */
enum bm_machine_action { BM_MACHINE_LIST, BM_MACHINE_COLOR, BM_MACHINE_ADD, BM_MACHINE_REMOVE, BM_MACHINE_UNLINK, BM_MACHINE_RENAME,
                         BM_MACHINE_CHECK, BM_MACHINE_LINK };
struct bm_machine_row {
    const char *machine, *command, *color, *system, *arch, *link_status;
    unsigned protocol;
    bool installed, link_enabled;
    const char *transport; /* Set for a fresh probe. The command and color are omitted. */
};
typedef void (*bm_machine_emit)(void *context, const struct bm_machine_row *row);
/* Rename details are borrowed during finish. A committed rename can
 * report incomplete record or link updates. */
struct bm_machine_rename {
    unsigned records_updated, records_failed;
    bool changed, incoming, reconnect_pending, incomplete;
};
typedef void (*bm_machine_finish)(void *context, const char *error, const char *color,
                                  const char *output, const char *diagnostics, const struct bm_machine_rename *rename);
int bm_machine_apply(const struct backmux_store *store, enum bm_machine_action action,
                     const char *name, int argc, char **argv,
                     int wake_fd, bm_record_admit admit, bm_machine_emit emit, bm_machine_finish finish, void *context);

/* Resolve the saved command without opening a connection. The caller owns
 * name and context through return. Copy the words during emit. No callback
 * on failure. Returns 0, 6 for a missing machine, or 1 for a read error. */
typedef void (*bm_transport_emit)(void *context, int argc, const char *const *argv);
int bm_machine_transport(const char *name, bm_transport_emit emit, void *context);

/* Borrow name through return. The returned shell script has static lifetime.
 * Returns NULL for an invalid alias. */
const char *bm_machine_peer_script(const char *name);

/* Borrow a non-null harness name through return. The caller owns out[cap].
 * True means out contains a NUL-terminated script for the remote shell. */
bool bm_machine_login_script(const char *harness, char *out, size_t cap);

/* All request pointers are borrowed through return. The result strings
 * are borrowed only during emit. A null value means the setting is unset.
 * A non-null renamed_from records a committed inbox rename even on error. */
enum bm_config_action { BM_CONFIG_GET, BM_CONFIG_SET, BM_CONFIG_UNSET };
struct bm_config_result {
    const char *error, *value, *when_unset, *renamed_from;
    bool changed;
};
typedef void (*bm_config_emit)(void *context, const struct bm_config_result *result, const char *message);
int bm_config_apply(enum bm_config_action action, const char *name, const char *value,
                    bm_record_admit admit, bm_config_emit emit, void *context);

/* The caller lends all pointers until return. After admission, counts include
 * partial work even on status 4. Free the returned diagnostic with free(). */
struct bm_purge_counts {
    int removed, orphaned, kept_live, kept_stale, kept_saved, kept_queued;
    int kept_changed, kept_other, corrupt_removed, failed, failed_errno, history_removed;
    int artifact_failures;
    bool history_failed, scan_failed;
};
int bm_process_purge(const char *directory, bm_record_admit admit, void *context,
                     struct bm_purge_counts *result, char **message);
int bm_process_remove(const char *directory, bool system_allowed, const char *token, bool docker,
                      bm_record_admit admit, void *context, struct bm_removal *result);
/* A null name saves the current process record. A name renames it.
 * All inputs and the optional admission callback are borrowed synchronously.
 * The caller owns the result. On success, index and layout failures describe
 * secondary writes after the process record committed. */
struct bm_record_edit {
    char store[17], process[13], name[65];
    int layout_write_failures;
    bool system_store, saved, changed, index_write_failed;
};
bool bm_process_name_reserved(const char *name);
int bm_process_edit(const char *directory, bool system_allowed, const char *token, const char *name,
                    bm_record_admit admit, void *context, struct bm_record_edit *out);
/* Borrow the setting, strings and argument array until return. For args,
 * a null value selects the exact argument list. The caller owns out. */
struct bm_setting {
    const char *key, *value;
    const char *const *args;
    int count;
    bool unset;
};
int bm_process_setting(const char *directory, bool system_allowed, const char *token,
                       const struct bm_setting *setting, bm_record_admit admit, void *context,
                       struct bm_record_edit *out);
/* The inventory borrows directory, target and context for the call. A null
 * target lists all rows. Copy the row and its strings before emit returns. */
struct bm_inventory_row {
    const char *id, *name;
    int64_t created_ns;
    uint64_t log_bytes, recording_bytes, log_good_bytes, lines_good_ns, screens_good_ns;
    bool has_record, saved, keep_running, log, log_protected, recording, recording_protected;
    bool log_incomplete, lines_incomplete, screens_incomplete;
};
typedef void (*bm_inventory_emit)(void *context, const struct bm_inventory_row *row);
int bm_record_inventory(const char *directory, bool system_allowed, const char *target,
                        bm_inventory_emit emit, void *context);

/* The caller owns out and borrows all inputs through return. A false
 * admission cancels the operation before taking the store lock. */
enum bm_retention_item { BM_RECIPE, BM_KEEP_RUNNING, BM_LOG, BM_RECORDING };
struct backmux_store;
/* Borrow the manager's store, home and full ID until return. A positive
 * result means the row was skipped, a negative result means failure. */
int bm_grid_delete(const struct backmux_store *store, const char *home, const char *id, bool record, bool running);
/* Local grid changes borrow directory and process through return. The caller
 * owns the diagnostic buffer. A committed change may report a warning. */
int bm_grid_change(const char *directory, const char *process, int item, bool keep, char *message, size_t size);
struct bm_retention {
    char store[17], process[13];
    int layout_write_failures;
    bool system_store, previous, index_write_failed;
};
int bm_record_retention(const char *directory, bool system_allowed, const char *target, int item, bool keep,
                        bm_record_admit admit, void *context, struct bm_retention *out);
int bm_process_store_id(const char *directory, char *out, size_t cap);
/* Complete --rm after observing a known exit. Borrow all inputs for
 * this call. Ignore a missing record or a replacement execution. */
void bm_process_settle(const char *directory, const char *id, const char *execution);
/* Read a recent --rm receipt. All pointers are borrowed for this call.
 * No matching execution returns ENOENT. Success writes the exit code
 * and terminating signal (zero for an ordinary exit). */
int bm_process_removed(const char *directory, const char *id, const char *execution, int *code, int *term_signal);
/* Terminal calls borrow the process observation, input and wake descriptor
 * for one call. Each returns zero or an errno. A time limit is in milliseconds.
 * Free each successful reply and frame payload with free(). A complete write
 * can have no acknowledgement. Never repeat input on that evidence alone. */
int bm_terminal_keys(const char *const *keys, size_t count);
int bm_terminal_exchange(struct bm_process_snapshot *target, const unsigned char *request, size_t len,
                         int timeout_ms, int wake, unsigned char **reply, size_t *reply_len, bool *submitted);
struct bm_masker;
struct bm_frame_options {
    struct bm_masker *masker; /* borrowed through render, null if the vault is empty */
    bool alt, png, ruler, cursor_ring, no_ruler, no_mouse_marker, no_footer;
    int scale, timeout_ms, wake;
};
struct bm_frame_data {
    unsigned char *bytes;
    size_t len;
    uint64_t seq;
    uint32_t idle_ms;
    int exit_code, mouse, mouse_row, mouse_col;
    uint16_t rows, cols, cursor_row, cursor_col;
    bool running, cursor_visible, alt_screen, paste, cursor_keys, size_by_agent;
    char title[256];
};
/* Null wire input selects the saved frame of the same execution. Text
 * includes a newline per row. A missing exit or mouse coordinate is -1. */
int bm_terminal_frame(struct bm_process_snapshot *target, const unsigned char *wire, size_t len,
                      const struct bm_frame_options *options, struct bm_frame_data *out);
/* Check a final screen with the same match rules as the command. */
int bm_terminal_match(struct bm_process_snapshot *target, const char *pattern, bool regex, const char *since,
                      int timeout_ms, int wake, bool *hit, uint64_t *seq, int *exit_code);
/* Probe the local console transport for a new process. */
bool bm_console_use_fifo(void);
struct bm_console;
struct bm_windows;
/* Rust owns the table. The console borrows it on the compositor thread
 * through bm_console_close. Snapshots cross the boundary by value. */
struct bm_zone_window {
    int x, y, width, height, cols, rows, pid, shown_w, shown_h;
    bool grid;
};
struct bm_zone_window bm_zone_window(const struct bm_windows *table, int zone);
bool bm_zone_remember(struct bm_windows *table, int zone, struct bm_zone_window window);

/* Each mask uses one bit per pane in zone order. An occupied pane can
 * intersect the window without a home inside it. The result maps each
 * window cell to its source cell in row order. All data passes by value. */
struct bm_fill_input { uint32_t occupied, homes, solo, horizontal; };
struct bm_fill { uint8_t source[36]; };
struct bm_fill bm_fill_panes(uint32_t x, uint32_t y, uint32_t width, uint32_t height, struct bm_fill_input panes);

int backmux_cli_main(int argc, char **argv);

/* The last pane can return to plain attach. In that case Rust sets
 * handed_back and the console writes its socket path to handback. */
int backmux_mux_run(const struct backmux_store *store, const char *chat_name, const char *first_sock,
                    unsigned char command, const unsigned char *rest, size_t rest_len, char *handback, size_t n,
                    bool *handed_back);

/* Negative results direct the loop. Other results are exit statuses. */
enum { BM_WAIT = -1, BM_DETACH = -2, BM_HANDBACK = -3 };

struct bm_pane_io {
    int slot, read_fd, write_fd; /* write_fd is -1 when no write is pending */
    bool readable, writable;
};

struct bm_wait {
    size_t fd_count, pane_count;
    /* Relative delays in milliseconds. Negative values disable a deadline. */
    int64_t refresh, scroll, link, flash, chat, hold, bus, approval, effect, motion;
    bool request_pending;
    int requested_zone; /* 1 through 9 until the primary confirms the move */
    int64_t zone_deadline;
};

/* A non-null output transfers one close obligation, including on early detach.
 * Caps give the required lengths of the two caller-owned arrays. */
int bm_console_open(struct bm_console **out, struct bm_windows *windows, size_t *fd_cap, size_t *pane_cap,
                    const struct backmux_store *store, const char *chat_name, const char *first_sock,
                    unsigned char cmd, const unsigned char *rest, size_t rest_len);
int bm_console_prepare(struct bm_console *console, struct bm_wait *wait, struct pollfd *fds,
                       struct bm_pane_io *panes, char *handback, size_t hn);
int bm_console_dispatch(struct bm_console *console, struct bm_wait *wait, struct pollfd *fds,
                        const struct bm_pane_io *panes, bool ready, int64_t now, bool probe);
void bm_console_close(struct bm_console *console, int result);

/* Zone selection is passed by value. The console retains the returned
 * decision until the next panel event. A nonzero owner requires consent.
 * owner is the terminal PID reported on the map bus, zero if unoccupied. */
struct bm_zone_choice {
    int source, target, owner, pane; /* zero-based indices, -1 for no pane */
    bool open_panel, yes, apply;
};
enum bm_zone_event { BM_ZONE_SELECT, BM_ZONE_TOGGLE, BM_ZONE_ACCEPT, BM_ZONE_YES, BM_ZONE_CANCEL };
struct bm_zone_choice bm_zone_decide(struct bm_zone_choice choice, int event, int current, int owner, bool local);
/* A through D occupy bits 0 through 3. Returns a subquad index or -1. */
int bm_free_subquad(unsigned occupied);
/* One bit per home in pane order, A through D within each pane.
 * Returns a zone-relative index, or -1 when all 36 homes are taken. */
int bm_pull_home(uint64_t free_homes, uint64_t visible);

/* Workspace requests run on the compositor thread. Rust borrows the mux
 * and request for this call. C copies the reply before returning. */
struct mux;
/* Borrow the store directory and process ID to check for a linked holder. */
bool bm_workspace_linked(const char *directory, const char *id);

/* Select all terminals (0), the current terminal (-1), or one PID.
 * Input strings and the cancellation descriptor are borrowed for the call.
 * The receiver copies each reply before returning. Return zero or an errno. */
typedef void (*bm_workspace_receive)(void *context, bool ok, const char *reply);
int bm_workspace_exchange(const char *directory, int selector, const char *request, int timeout_ms,
                          int wake, void *context, bm_workspace_receive receive);
/* Zero means the call sent a reply. A positive zone needs an assignment
 * from the primary before bm_workspace_zone_reply takes the snapshot. */
int bm_workspace_request(struct mux *m, int64_t started, const char *request);
void bm_workspace_zone_reply(struct mux *m, int64_t started, bool confirmed);
void bm_workspace_reply(struct mux *m, int status, const char *text);
/* The compositor borrows the strings through bm_workspace_apply. */
struct bm_workspace_change {
    const char *action, *target, *other, *execution;
    int zone, window, from, to, left, top, width, height, grid, divider, cell;
    bool on;
};
/* A pane attachment returns -2 if the process ended before placement. */
int bm_workspace_apply(struct mux *m, const struct bm_workspace_change *change, char *why, size_t capacity);
/* The caller releases the returned JSON with free(). */
char *bm_workspace_state(struct mux *m);

/* Rust owns the ACP changes inbox and its event-watch descriptor.
 * Returned string and span buffers are owned by the handle and remain valid
 * until the next bm_changes_* call on that handle or bm_changes_close(). */
struct bm_changes;
struct bm_changes_bar {
    size_t total_agents, total_files, unread_agents;
    bool open;
};
struct bm_changes_span {
    const char *text;
    size_t len;
    uint8_t role;
    uint16_t row;
};
struct bm_changes_frame {
    const char *title;
    const struct bm_changes_span *spans;
    size_t span_count;
};
enum {
    BM_CHANGES_NONE = 0,
    BM_CHANGES_REDRAW = 1,
    BM_CHANGES_CLOSE = 2,
    BM_CHANGES_NOTICE = 3,
    BM_CHANGES_EDIT = 4
};
struct bm_changes_outcome {
    int kind;
    const char *notice;
    const char *cwd;
    const char *name;
    const char *const *argv;
};
struct bm_changes *bm_changes_open(const char *store_base);
void bm_changes_close(struct bm_changes *changes);
int bm_changes_watch_fd(const struct bm_changes *changes);
bool bm_changes_on_watch_ready(struct bm_changes *changes);
struct bm_changes_bar bm_changes_bar(const struct bm_changes *changes);
void bm_changes_toggle(struct bm_changes *changes, const char *active_broker);
void bm_changes_toggle_tab(struct bm_changes *changes, const char *active_broker, int open_agents);
void bm_changes_hide(struct bm_changes *changes);
struct bm_changes_outcome bm_changes_key(struct bm_changes *changes, const unsigned char *key, size_t len,
                                         int body_rows, const char *home);
struct bm_changes_outcome bm_changes_mouse(struct bm_changes *changes, int button, int body_row, int body_col,
                                           bool release, int body_rows, const char *home);
struct bm_changes_frame bm_changes_render(struct bm_changes *changes, int body_rows, int body_cols);

/* Full-compositor Format 6 recording, live streaming, and input backchannel.
 * Mode 0 = Off, 1 = GUI without effects overlay, 2 = Whole compositor with
 * effects overlay (session-only; never saved across relaunches). */
struct bm_comp_capture;
void bm_comp_capture_set_session_override(int mode);
void bm_comp_capture_set_stream_path(const char *path);
struct bm_comp_capture *bm_comp_capture_open(const char *store_base, const char *home, int rows, int cols);
void bm_comp_capture_close(struct bm_comp_capture *cap);
int bm_comp_capture_mode(const struct bm_comp_capture *cap);
int bm_comp_capture_cycle(struct bm_comp_capture *cap, int rows, int cols, char *notice, size_t notice_cap);
void bm_comp_capture_frame(struct bm_comp_capture *cap, bool with_fx, int rows, int cols, const void *cells,
                           int cursor_row, int cursor_col, bool cursor_visible, int cursor_style, const char *title);
void bm_comp_capture_mouse(struct bm_comp_capture *cap, int sgr_b, int x1, int y1, bool release);
struct bm_comp_capture *bm_console_capture(struct bm_console *console);
int bm_console_inject_input(struct bm_console *console, const unsigned char *bytes, size_t len);
void bm_console_inject_resize(struct bm_console *console, int rows, int cols);

/* Run a Rust-owned CLI command (provider, models, bmux, or acp test). */
int bm_cli_operation(const char *verb, int argc, char *const *argv);
