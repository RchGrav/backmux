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
    uint64_t base_ns;       /* the wall clock when this run's recording began */
    uint64_t steady0_ns;    /* the steady clock at that moment */
    uint64_t last_ns;       /* the last time told to libth: its time never goes back */
};

#endif
