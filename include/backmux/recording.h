#pragma once
#include "backmux/screen.h"
#include "th.h"

/* A recording read through calls in place of its files: one on a linked
 * machine (console/link_files.h). File BACKMUX_RECORDING_RUNS is NAME.runs
 * and BACKMUX_RECORDING_PINOT is NAME.pinot. size: 0 with the file's size,
 * or -1 when it is not there; read_at: 0 with all len bytes at offset, or -1. */
enum { BACKMUX_RECORDING_RUNS = 0, BACKMUX_RECORDING_PINOT = 1 };
struct backmux_recording_io {
    void *ctx;
    int (*size)(void *ctx, int file, uint64_t *size_out);
    int (*read_at)(void *ctx, int file, uint64_t offset, void *data, size_t len);
};
/* The archive read through io, which must outlive the reader
 * (src/viewer/archive.c). */
th_reader *backmux_archive_open_io(const struct backmux_recording_io *io);

/* The screens of a recording: the Pinot v8 chunk directory NAME.pinot, beside the
 * run directory NAME.runs (src/viewer/archive_moves.c), or read through io. */
struct backmux_moves {
    struct th_play *play; /* NULL: the recording holds no screens */
    th_state *state;      /* the screen of the last moment asked for */
    bool spatial;
    bool unsupported;     /* true when an older/unsupported recording format was rejected */
    int error;            /* errno describing why play failed to open, or 0 */
    uint64_t history_rows, history_up;
};
void backmux_moves_open(struct backmux_moves *moves, const char *archive_path);
void backmux_moves_open_io(struct backmux_moves *moves, const struct backmux_recording_io *io);
bool backmux_moves_wheel(struct backmux_moves *moves, th_reader *reader, int row, int col, bool up);
void backmux_moves_close(struct backmux_moves *moves);
/* Reads the file again: a recording still being made has grown. */
void backmux_moves_refresh(struct backmux_moves *moves);
/* Latest timestamp recorded in NAME.pinot, or 0 if none. */
uint64_t backmux_moves_end(struct backmux_moves *moves);
/* The screen at a moment, or NULL. Good until the next call on `moves`.
 * spread: of the moment's beat, the moves the moment has reached, as a
 * playing player shows them; false: all of the beat's (th_play_seek). */
const th_state *backmux_moves_state(struct backmux_moves *moves, uint64_t time_ns, bool spread, unsigned rows, unsigned cols);

struct backmux_recording {
    int fd;                         /* the archive; -1 when read through io */
    struct backmux_recording_io io; /* when fd is -1 */
    th_reader *reader;
    struct backmux_moves moves;
};

int backmux_recording_open(struct backmux_recording *recording, const char *path);
int backmux_recording_open_io(struct backmux_recording *recording, const struct backmux_recording_io *io);
void backmux_recording_close(struct backmux_recording *recording);
/* Reads only NAME.runs to return the committed run count, never opening or
 * decompressing NAME.pinot. Returns 0 on success, or -1 with errno. */
int backmux_recording_run_count(const char *runs_path, uint64_t *count_out);
/* The frame a player shows at the playhead `time_ns`, on libth's beat
 * schedule (th_reader_beat_time). spread: playing, each beat's changes are
 * shown across the beat in the order they were made; false: paused, all
 * of the beat's. */
int backmux_recording_frame(struct backmux_recording *recording, uint64_t time_ns, bool spread, unsigned cols,
                            unsigned rows, struct backmux_snapshot *out, th_cursor *cursor);
/* Write rows*cols backmux_cell values to borrowed storage. Safe for a
 * worker with exclusive ownership of the state and destination. */
bool backmux_recording_cells(const th_state *state, bool continued, uint32_t rows, uint32_t cols, void *out);
bool backmux_recording_snapshot(const th_state *state, struct backmux_snapshot *out);
int backmux_recording_copy(const struct backmux_recording *recording, FILE *out);
/* Visible HTML player control bits (matches TH_HTML_CTRL_* in th_rec.h). */
#define BACKMUX_HTML_CTRL_PLAYBACK  (1u << 0)
#define BACKMUX_HTML_CTRL_SCRUB     (1u << 1)
#define BACKMUX_HTML_CTRL_SPEED     (1u << 2)
#define BACKMUX_HTML_CTRL_JOG       (1u << 3)
#define BACKMUX_HTML_CTRL_FONT_SIZE (1u << 4)
#define BACKMUX_HTML_CTRL_TIME      (1u << 5)
#define BACKMUX_HTML_CTRL_CRT       (1u << 6)
#define BACKMUX_HTML_CTRL_ALL       0x7fu

struct backmux_html_export_opts {
    double initial_speed;           /* default 1.0, range [-100, 100] */
    uint16_t initial_font;          /* 0 = Fit, else 8..128 */
    uint16_t cols;                  /* fallback terminal width in columns, or 0 */
    uint32_t views;                 /* TH_VIEW_* from libth, or zero for defaults */
    uint32_t controls;              /* bitmask of BACKMUX_HTML_CTRL_* */
    bool crt;                       /* open with CRT view enabled */
    bool autoplay;                  /* start playback automatically */
    bool loop;                      /* loop playback when reaching start/end */
    bool agent_harness;             /* data-agent-harness="yes"|"no" */
    bool mouse_reporting;           /* data-mouse-reporting="on"|"off" */
    const char *crt_profile;        /* optional CRT profile id, or NULL */
    const char *crt_params_json;    /* optional JSON overrides, or NULL */
    const char *control_visibility; /* optional: always|button|on-complete|hidden */
    const char *presentation_json;  /* optional JSON presentation timeline */
    const char *aspect_ratio;       /* optional: 4:3|16:9|fit-browser */
    size_t chapter_index, chapter_count;
    const char *chapter_name;
    bool no_filter;                 /* true to omit the embedded log filter */
};

int backmux_recording_export_html(struct backmux_recording *recording, uint64_t start, uint64_t end,
                                  const struct backmux_html_export_opts *opts, FILE *out, FILE *progress);
int backmux_recording_export_video(struct backmux_recording *recording, uint64_t start, uint64_t end, bool crt,
                                   const char *path, FILE *progress);
