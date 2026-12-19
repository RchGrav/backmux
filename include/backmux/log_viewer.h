#pragma once
#ifndef BACKMUX_LOG_VIEWER_H
#define BACKMUX_LOG_VIEWER_H

/* The log filter engine's interface (src/viewer/filter.c, which says where
 * it came from and why it is here). */
#include "backmux/config.h"

#define BACKMUX_LOG_VIEWER_MAX_EXAMPLES 8

/* The filter engine reports each line's start offset. The viewer uses that
 * offset to look up the line's timing metadata. */
enum backmux_log_stream {
    BACKMUX_LOG_STREAM_STDOUT = 0,
    BACKMUX_LOG_STREAM_STDERR = 1,
    BACKMUX_LOG_STREAM_STDIN = 2,
    BACKMUX_LOG_STREAM_PTY = 3
};

/* The stream bits of a record's meta field. */
#define BACKMUX_LOGIDX_META_STREAM_STDERR 0x0001u
#define BACKMUX_LOGIDX_META_STREAM_PTY 0x0004u
#define BACKMUX_LOGIDX_META_STREAM_STDIN 0x0010u

enum backmux_ts_mode {
    BACKMUX_TS_NONE = 0,
    BACKMUX_TS_TIME = 1,
    BACKMUX_TS_DATE = 2
};

struct backmux_logidx_record {
    off_t offset;    /* raw log byte offset of the record start */
    uint32_t len;    /* record length in bytes */
    uint64_t ts_us;  /* absolute capture time, Unix microseconds */
    uint16_t meta;   /* raw stream/state bits */
};

struct backmux_logidx_map {
    struct backmux_logidx_record *records; /* ascending by offset */
    size_t count;
    uint64_t base_unix_us;
    /* Timing provenance (the honesty rule): synthetic timing was made up
     * where none was recorded; recovered timing was rebuilt after damage.
     * Either must be labeled on screen, never shown as recorded truth. */
    bool synthetic;
    bool recovered;
};

void backmux_logidx_map_free(struct backmux_logidx_map *m);
const struct backmux_logidx_record *backmux_logidx_map_find(const struct backmux_logidx_map *m, off_t offset);
enum backmux_log_stream backmux_logidx_record_stream(uint16_t meta);
/* Formats a presentation timestamp prefix (with trailing space) into out and
 * returns the number of characters written; BACKMUX_TS_NONE writes nothing. */
size_t backmux_logidx_format_time(uint64_t ts_us, enum backmux_ts_mode mode, bool utc, char *out, size_t n);

/* Source visibility bits. A mask of 0 means "all sources visible", so
 * zero-initialised options keep every record. */
#define BACKMUX_LOG_SRC_STDOUT 0x1u
#define BACKMUX_LOG_SRC_STDERR 0x2u
#define BACKMUX_LOG_SRC_STDIN 0x4u
#define BACKMUX_LOG_SRC_PTY 0x8u
#define BACKMUX_LOG_SRC_ALL 0u

struct backmux_log_filter_options {
    const char *literal;
    const char *similar_examples[BACKMUX_LOG_VIEWER_MAX_EXAMPLES];
    size_t similar_example_count;
    const char *exclude_examples[BACKMUX_LOG_VIEWER_MAX_EXAMPLES];
    size_t exclude_example_count;
    double similar_threshold;
    size_t visible_capacity;
    size_t match_ring_capacity;
    size_t max_results;
    size_t scan_byte_budget;
    /* Optional filtering by source. When source_mask is nonzero, records
     * whose stream bit is clear are skipped, using idx_map looked up by byte
     * offset; records with no index entry are kept. */
    const struct backmux_logidx_map *idx_map;
    unsigned source_mask;
};

struct backmux_log_filter_result {
    char **lines;
    off_t *line_offsets;
    off_t *match_offsets;
    size_t line_count;
    size_t match_count;
    size_t match_ring_count;
    size_t match_ring_start;
    size_t bytes_read;
    size_t lines_scanned;
    off_t prev_offset;
    off_t next_offset;
    bool reached_eof;
    bool scan_limited;
};

/* --- The viewer (src/viewer/tty.c and the files beside it). */
typedef bool (*backmux_log_viewer_running_fn)(void *userdata);

/* Fills *code_out with the exit status of a process that has finished;
 * returns false while it is still running or the status is unknown. */
typedef bool (*backmux_log_viewer_exit_code_fn)(void *userdata, int *code_out);

/* Fills *out with the index as it stands now (the caller frees it with
 * backmux_logidx_map_free). Returns nonzero when there is none. Called again as
 * a followed log grows. */
typedef int (*backmux_log_viewer_index_fn)(void *userdata, struct backmux_logidx_map *out);

struct backmux_log_viewer_follow {
    bool enabled;
    backmux_log_viewer_running_fn is_running;
    backmux_log_viewer_exit_code_fn exit_code;
    void *userdata;
    /* Time travel from an attached console: the broker keeps sending the
     * live stream to the attach socket while the viewer owns the terminal.
     * Those bytes are already in the log the viewer renders from, so the
     * socket copy is read and discarded each idle tick, to keep the session
     * that was never released from backing up. EOF on the drain fd means the
     * console ended. */
    bool drain_enabled;
    int drain_fd;
};

struct backmux_log_viewer_context {
    const char *run_id;
    const char *name;    /* the process's name: the header's preferred label */
    const char *command;
    const char *log_path;
    bool active;         /* process running when the viewer opened */
    bool has_exit_code;
    int exit_code;
    bool replay;         /* open in playback mode, from the start of time */
    bool attached;       /* entered from an attached console by the Ctrl-P
                            double-tap: another double-tap returns to it */
    /* Where the timing index comes from; NULL for none. */
    backmux_log_viewer_index_fn load_index;
    void *index_userdata;
};

/* Runs the full-screen viewer on a log open at fd until the person leaves.
 * Needs a terminal on stdin and stdout. */
int backmux_log_viewer_tty_fd(int fd,
                             const char *title,
                             const struct backmux_log_filter_options *opts,
                             const struct backmux_log_viewer_follow *follow,
                             const struct backmux_log_viewer_context *context,
                             bool debug_stats);

struct backmux_view_events {
    void *context;
    int (*watch)(void *, int fd, const char *path);
    void (*drain)(void *);
    int (*play)(const char *, uint64_t, uint64_t, const char *);
};
/* 1 means no logical recording is available and the caller can use the log. */
int backmux_log_archive_tty(const char *path, const char *title, bool follow, bool plain_output,
                            const struct backmux_view_events *events);

/* Repaints a screen recording as of byte `end` of its log, by replaying the
 * raw bytes from the last screen clear before it (looked for within 256 KiB).
 * Switches to the alternate screen and full resets inside what is replayed
 * are turned into plain clears, so a recording cannot take the caller's
 * terminal out of its own screen. With no clear in reach: from_start replays
 * the whole log and returns 0; otherwise nothing is emitted and 1 is
 * returned. -1 on I/O failure. */
int backmux_log_screen_repaint(int log_fd, off_t end, bool from_start, int out_fd);

void backmux_log_filter_options_init(struct backmux_log_filter_options *opts);
void backmux_log_filter_result_free(struct backmux_log_filter_result *result);
/* Scan forward from the fd's position: one screen of matches, then stop.
 * The fd is left at result->next_offset, where the next scan starts. */
int backmux_log_filter_fd(int fd,
                         const struct backmux_log_filter_options *opts,
                         struct backmux_log_filter_result *result);
/* Scan backward from anchor_offset within byte_budget: the newest matches
 * without reading the whole log. To go further back, scan again from
 * result->prev_offset, which is always the start of a line. */
int backmux_log_filter_backward_fd(int fd,
                                  const struct backmux_log_filter_options *opts,
                                  off_t anchor_offset,
                                  size_t byte_budget,
                                  struct backmux_log_filter_result *result);

#endif /* BACKMUX_LOG_VIEWER_H */
