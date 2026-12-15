/* console/record_internal.h - what record.c (the recorder, and screens)
 * and record_text.c (lines of text) share. Nobody else includes it. */
#pragma once
#ifndef BACKMUX_RECORD_INTERNAL_H
#define BACKMUX_RECORD_INTERNAL_H

#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/core.h"
#include "backmux/screen.h"
#include "backmux/console_internal.h"
#include "backmux/output.h"
#include "th.h"
#include "vterm.h"

struct text_glyph {
    th_style style;
    uint8_t len, width;
    char utf8[4];
};

struct text_rec {
    VTerm *parser;
    bool active, failed, alternate, spatial;
    th_line_source source;
    uint32_t theme;
    struct backmux_recorder *recorder;
    th_writer *writer;
    th_style style;
    struct text_glyph *glyphs;
    th_glyph *edit;
    size_t len, cap, cursor, stored, dirty;
    size_t written_lo, written_hi; /* the glyphs written since the last version; none when lo >= hi */
    uint64_t line, now, stored_cursor;
    uint32_t utf8;
    unsigned utf8_left, utf8_len;
};

struct backmux_recorder {
    char log_path[BACKMUX_PATH_MAX];
    uint64_t archive_through, moves_through;
    int fd;                 /* the archive, NAME.thst; -1 for a call log (backmux_recorder_open_spool) */
    th_writer *w;
    int (*calls_append)(void *ctx, const void *data, size_t len); /* where a call log's frames go */
    void *calls_ctx;
    struct backmux_screen *screen;
    bool pty, split_output;
    th_state *state;        /* an empty screen of the terminal's size: what a screen span in the archive starts from */
    int rows, cols;
    struct th_rec *moves;   /* record_moves.c: the screen as terminal moves, in NAME.th5; NULL when it failed */
    int moves_rows, moves_cols;
    bool moves_alternate, agent, scoped;
    pid_t foreground;
    int inherited_rows;
    uint64_t moves_held_until_ns, held_start_ns;
    bool moves_update_held;       /* the hold is a synchronized update: it ends when the program ends the update */
    uint64_t moves_output_ns;     /* when the program last wrote: a hold for a clear ends when it pauses */
    bool moves_held_drawn;        /* a hold for a clear: the program has drawn since the clear */
    bool moves_read_staged;       /* an un-held spatial read stages disjoint cell writes into one change */
    uint64_t moves_read_ns;       /* timestamp of the current un-held read batch */
    uint64_t *moves_read_written; /* bitset of cells already written in the current un-held read batch */
    size_t moves_read_words;      /* allocated uint64_t word count of moves_read_written */
    int moves_read_rows, moves_read_cols;
    uint64_t base_ns;       /* the wall clock when this run's recording began */
    uint64_t steady0_ns;    /* the steady clock at that moment */
    uint64_t last_ns;       /* the last time told to libth: its time never goes back */
    uint64_t settle_until_ns;
    uint64_t idle_marker_interval_ns, next_idle_marker_ns;
    struct {
        unsigned state, len;
        char args[48];
    } wire;
    struct text_rec text, stderr_text;
    uint64_t dirty_since;
    uint64_t lines_ns; /* while lines are recorded: the last time given to the archive (screen_start in record.c) */
    unsigned lines_since_commit;
};

th_style record_style_of(const struct backmux_cell *c);
uint64_t record_now(struct backmux_recorder *r);

/* record_moves.c */
/* The screens go to th5; spooled for another machine (SPEC.md A21 in libth). */
void record_moves_open(struct backmux_recorder *r, const char *th5, uint64_t now, bool spool);
void record_moves_cursor(void *context, int row, int col, bool visible);
void record_moves_cells(void *context, const struct backmux_screen_change *change);
bool record_moves_rows(void *context, const struct backmux_screen_move *move);
void record_moves_sync(struct backmux_recorder *r, const struct backmux_screen *screen, uint64_t now);
void record_moves_open_span(struct backmux_recorder *r, const struct backmux_screen *screen, uint64_t now);
uint64_t record_moves_beat_start(struct backmux_recorder *r, uint64_t now);
void record_moves_leave(struct backmux_recorder *r);
void record_moves_end_read(struct backmux_recorder *r);
void record_moves_settle(struct backmux_recorder *r, const struct backmux_screen *screen, uint64_t now);
/* A synchronized update (DEC mode 2026) begins or ends. */
void record_moves_hold(struct backmux_recorder *r, uint64_t now, bool held);
void record_moves_discard(struct backmux_recorder *r);
void record_moves_reset_inherited(struct backmux_recorder *r);
void record_moves_clear(struct backmux_recorder *r);
int64_t record_moves_tick(struct backmux_recorder *r, uint64_t now, int64_t timeout_ms);
void record_moves_close(struct backmux_recorder *r, uint64_t now, bool finish);
void record_moves_input(struct backmux_recorder *r, const struct backmux_screen *screen,
                        const unsigned char *buf, size_t len);
void backmux_recorder_feed(struct backmux_recorder **rp, unsigned channel, const char *buf, size_t len);

/* record_text.c */
int record_change_mode(struct backmux_recorder *r, bool spatial, uint64_t now);
int text_start(struct backmux_recorder *r, uint64_t now);
int text_feed(struct backmux_recorder *r, unsigned channel, uint64_t now, const char *data, size_t len);
int text_stop(struct backmux_recorder *r, uint64_t now, th_line_ending ending);
void record_sgr(th_style *style, const long args[], int count);
int64_t text_tick(struct backmux_recorder *r, uint64_t now, int64_t timeout_ms);
void text_free(struct text_rec *t);

#endif
