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

struct backmux_recorder {
    char log_path[BACKMUX_PATH_MAX];
    uint64_t archive_through, moves_through;
    int fd;                 /* the archive, NAME.runs; -1 for a call log (backmux_recorder_open_spool) */
    th_writer *w;
    int (*calls_append)(void *ctx, const void *data, size_t len); /* where a call log's frames go */
    void *calls_ctx;
    struct backmux_screen *screen;
    bool pty;
    struct th_rec *moves;   /* record_moves.c: the screen as terminal moves, in NAME.th6; NULL when it failed */
    int moves_rows, moves_cols;
    bool moves_alternate, agent, scoped, hybrid, foreground_job;
    bool home, fixed, displaced;
    pid_t foreground;
    int inherited_rows;
    uint64_t moves_held_until_ns, held_start_ns;
    bool sync_deltas; /* DEC 2026 update with continuous cell tracking on the same grid */
    bool moves_update_held;       /* the hold is a synchronized update: it ends when the program ends the update */
    uint64_t moves_output_ns;     /* when the program last wrote: a hold for a clear ends when it pauses */
    bool moves_held_drawn;        /* a hold for a clear: the program has drawn since the clear */
    uint64_t moves_origin_ns; /* start of the first screen beat in this run */
    uint64_t moves_until_ns;  /* deadline for publishing ordered writes */
    uint64_t base_ns;       /* the wall clock when this run's recording began */
    uint64_t steady0_ns;    /* the steady clock at that moment */
    uint64_t last_ns;       /* the last time told to libth: its time never goes back */
    struct {
        unsigned state, len;
        char args[48];
    } wire;
};

uint64_t record_now(struct backmux_recorder *r);

/* record_moves.c */
/* Remote capture spools the terminal moves for the relay. */
void record_moves_open(struct backmux_recorder *r, const char *th6, uint64_t now, bool spool);
void record_moves_publish(struct backmux_recorder *r);
void record_moves_cursor(void *context, int row, int col, bool visible);
void record_moves_cells(void *context, const struct backmux_screen_change *change);
bool record_moves_rows(void *context, const struct backmux_screen_move *move);
void record_moves_sync(struct backmux_recorder *r, const struct backmux_screen *screen, uint64_t now);
void record_moves_open_span(struct backmux_recorder *r, const struct backmux_screen *screen, uint64_t now);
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

#endif
