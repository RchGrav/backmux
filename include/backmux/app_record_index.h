#pragma once
/* Application boundary for the event-driven RecordIndexActor (crates/backmux-app).
 * Rust owns the background DirWatcher actor, bounded command channel, wake pipe,
 * and immutable snapshot view. Returned string pointers are borrowed from the
 * handle's pinned snapshot view and remain valid until the next
 * bm_record_index_on_ready(), bm_record_index_sync_now(), or
 * bm_record_index_close() call on that handle. */
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

struct bm_record_index;

struct bm_record_stats {
    uint64_t generation;
    uint64_t records_digest;
    uint64_t recording_bytes;
    int32_t n_tty;
    int32_t n_scroll;
    int32_t n_ended;
    bool need_reconcile;
    bool has_links;
};

struct bm_record_row {
    const char *id;
    const char *name;
    const char *command;
    const char *sock;
    const char *program;
    const char *args;
    const char *working;
    const char *started;
    const char *agent;
    const char *held_machine;
    const char *held_addr;
    int64_t created_ns;
    uint64_t log_bytes;
    uint64_t recording_bytes;
    uint64_t run_count;
    uint64_t log_end;
    uint64_t run_ns;
    uint64_t screen_ns;
    int32_t kind;
    int32_t pid;
    int32_t exit_code;
    bool has_record;
    bool saved;
    bool keep_running;
    bool lost;
    bool log;
    bool recording;
    bool log_protected;
    bool recording_protected;
    bool log_gap;
    bool run_gap;
    bool screen_gap;
    bool tty;
    bool pipe;
    bool shell;
    bool acp;
    bool runs_known;
    bool held;
    bool held_waiting;
};

struct bm_record_layout_row {
    const char *name;
    const char *came_from;
    int32_t autoload_zone;
};

struct bm_remote_row {
    const char *name;
    const char *command;
    const char *state;
    const char *said;
    int32_t color;
    bool linked;
    bool has_entry;
};

/* Spawns RecordIndexActor after registering OS directory watches before the
 * initial scan. NULL optional strings (home_dir, boot_id, self_id) are allowed. */
struct bm_record_index *bm_record_index_open(const char *store_base, const char *record_dir,
                                             const char *log_dir, const char *console_dir,
                                             const char *home_dir, const char *boot_id,
                                             const char *self_id, uint64_t pid_ns);
/* Signals shutdown, joins the actor thread, and releases all handles and fds. */
void bm_record_index_close(struct bm_record_index *idx);
/* Non-blocking wake pipe fd for poll() in bm_console_prepare(), or -1. */
int bm_record_index_fd(const struct bm_record_index *idx);
/* Drains the wake pipe and latches the latest published snapshot. Never blocks
 * on disk I/O. Returns true when a newer snapshot generation was latched. */
bool bm_record_index_on_ready(struct bm_record_index *idx);
/* Requests an asynchronous incremental refresh on the actor thread. */
void bm_record_index_request_refresh(struct bm_record_index *idx);
/* Runs one incremental scan on the actor thread and latches its snapshot. Use
 * only on explicit user mutations or initial Record Manager open. */
bool bm_record_index_sync_now(struct bm_record_index *idx);
/* Latched snapshot generation (0 until initial scan completes). */
uint64_t bm_record_index_generation(const struct bm_record_index *idx);
/* Copies O(1) bar counters from the latched snapshot. False before gen 1. */
bool bm_record_index_stats(const struct bm_record_index *idx, struct bm_record_stats *out);

size_t bm_record_index_record_count(const struct bm_record_index *idx);
bool bm_record_index_record_at(const struct bm_record_index *idx, size_t index, struct bm_record_row *out);

size_t bm_record_index_layout_count(const struct bm_record_index *idx);
bool bm_record_index_layout_at(const struct bm_record_index *idx, size_t index, struct bm_record_layout_row *out);
const char *bm_record_index_autoload(const struct bm_record_index *idx, int zone_1_to_9);
const char *bm_record_index_layout_from(const struct bm_record_index *idx, const char *name);

size_t bm_record_index_remote_count(const struct bm_record_index *idx);
bool bm_record_index_remote_at(const struct bm_record_index *idx, size_t index, struct bm_remote_row *out);
bool bm_record_index_remote_find(const struct bm_record_index *idx, const char *name, struct bm_remote_row *out);

/* C console helpers implemented in src/console/mux_procs.c. */
struct mux;
void mux_record_index_open(struct mux *m);
void mux_record_index_close(struct mux *m);
int mux_record_index_fd(const struct mux *m);
bool mux_record_index_on_ready(struct mux *m);
struct bm_record_index *mux_record_index_get(const struct mux *m);
/* Applies latched snapshot counters and runs bounded one-shot prior-boot
 * reconciliation per record_dir digest. Sets *store_changed when generation
 * advanced since the previous pane-identify pass. Returns false if no actor. */
bool mux_record_index_apply_stats(struct mux *m, bool *store_changed);
/* Live command query for a running process using OS process tables only
 * (zero store disk reads). Leaves out untouched if unavailable. */
void mux_proc_live_command(int32_t pid, int kind, char *out, size_t n);
