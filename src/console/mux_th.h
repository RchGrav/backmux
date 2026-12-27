/* console/mux_th.h - a pane's recording, as playback (mux_play.c) and the
 * scrollback (mux_scroll.c) read it (mux_th.c): from its file here, or for
 * a linked machine's process, from that machine (link_files.h). */
#pragma once
#include "mux.h"
#include "backmux/recording.h"

struct link_files;
/* Where the recording is read from: the archive's file (fd), or a stream
 * to the machine (link, read through io). The caller keeps it while the
 * reader lives, and lets go of it with mux_th_close. */
struct mux_th_src {
    int fd;
    struct link_files *link;
    struct backmux_recording_io io;
};
/* A wait the reader is in: for the stream to connect (connecting), or for
 * the broker to commit what it holds (size and committed_end, as they were
 * when the commit was asked for). */
struct mux_history_pending {
    off_t size;
    uint64_t committed_end;
    int64_t deadline, asked;
    bool connecting;
};
/* The archive, read-only. NULL with pending->deadline set: the stream is
 * connecting, and mux_th_open is called again once mux_th_waiting is
 * false. With a reader and pending->deadline set, a commit was asked for. */
th_reader *mux_th_open(const struct mux *m, struct pane *p, struct mux_th_src *src, struct mux_history_pending *pending);
/* True while the wait goes on; at its end, the deadline is cleared. */
bool mux_th_waiting(struct mux_history_pending *pending, struct mux_th_src *src, th_reader *r, int64_t now);
/* The screens (terminal moves) beside the archive. */
void mux_th_moves(const struct mux *m, const struct pane *p, struct mux_th_src *src, struct backmux_moves *moves);
/* Reads what was written since; moves may be NULL. A stream copies the bytes
 * that no longer change. */
bool mux_th_refresh(struct mux_th_src *src, th_reader *r, struct backmux_moves *moves);
bool mux_th_linked(const struct mux_th_src *src);
struct mux_th_wait {
    struct backmux_event_watch watch;
    bool watching, waited_beat;
    char runs_path[BACKMUX_PATH_MAX];
};
/* Arm kernel watches on <id>.runs, <id>.pinot, the latest <origin> dir, and
 * the latest chunk file so readers wake passively when a natural beat lands.
 * Callers must close an already-armed watch only when their watching flag is true. */
void mux_th_watch(struct backmux_event_watch *w, const char *runs_path);
void mux_th_wait_arm(struct mux_th_wait *wt, const struct mux *m, const struct pane *p);
void mux_th_wait_rearm(struct mux_th_wait *wt);
bool mux_th_wait_begin(struct mux_th_wait *wt, struct mux_history_pending *pending,
                       bool ended, bool linked, bool unsupported);
void mux_th_wait_close(struct mux_th_wait *wt, struct mux_history_pending *pending);
int64_t mux_th_local_due(const struct mux_history_pending *pending, const struct backmux_event_watch *w, int64_t now);
void mux_th_close(struct mux_th_src *src);
