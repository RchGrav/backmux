/* screen/screen_impl.h - the live terminal's insides, shared by the files
 * of the screen layer and by no one else (include/backmux/screen.h is the
 * interface). */
#pragma once
#ifndef BACKMUX_SCREEN_IMPL_H
#define BACKMUX_SCREEN_IMPL_H

#include "backmux/config.h"
#include "backmux/screen.h"
#include "vterm.h"

struct backmux_screen {
    VTerm *vt;
    VTermScreen *vs;
    VTermState *state;
    char *out;      /* pending bytes for the PTY */
    size_t out_len, out_cap;
    char title[256];
    size_t title_len;
    bool title_open;
    bool live;         /* past the initial reset: what follows is the program's doing */
    int cursor_shape;  /* VTERM_PROP_CURSORSHAPE_*; 0 until the program picks one */
    bool cursor_blink;
    unsigned bells;
    void (*before_alt_exit)(void *);
    void *alt_ctx;
    char sel_scratch[256];
    char *clip, *clip_ready;
    size_t clip_len, clip_cap, clip_ready_len;
    bool clip_bad;
    const struct backmux_screen_hooks *hooks; /* screen_hooks.c; NULL when nobody follows the rows */
    VTermScreenCallbacks hooks_callbacks;
    void *hooks_ctx;
    struct backmux_cell *pushrow; /* the row scrolling off, for the hook: kept, as rows go by thousands a second */
    int pushcap, pushed_rows;
    bool row_continues;
    struct backmux_links *links; /* OSC 8 addresses by id (links.c) */
    bool sync_active;            /* DEC mode 2026 currently open */
    int64_t sync_since_ms;
    bool sync_snap_valid;        /* sync_snap holds pre-?2026h committed view */
    struct backmux_snapshot sync_snap;
    struct backmux_snapshot display;
    uint64_t display_gen, surface_id, delta_base;
    struct backmux_row_damage *pending, *delta;
    bool repaint, incremental;
    int move_top, move_end, move_delta; /* source = destination + delta in this band */
    uint64_t pub_gen;            /* incremented when externally visible frame changes */
    unsigned char sync_csi_state; /* ECMA-48 CSI ? parameter scanner state */
    unsigned sync_csi_num;
    bool sync_csi_has_2026;
};

/* libvterm's cell as backmux's. */
void backmux_screen_cell_of(const struct backmux_screen *s, const VTermScreenCell *vc, struct backmux_cell *hc);
int backmux_live_header(const struct backmux_screen *, struct backmux_snapshot *);
int backmux_screen_capture_live(const struct backmux_screen *s, struct backmux_snapshot *out);
void backmux_screen_feed_synced(struct backmux_screen *s, const char *bytes, size_t n);
void backmux_screen_clear_sync(struct backmux_screen *s);
void backmux_screen_resize_sync(struct backmux_screen *s, int rows, int cols);
/* libvterm's callbacks for every screen (screen.c); screen_hooks.c adds the
 * two for rows that move and leave, only to a screen that has hooks. */
extern const VTermScreenCallbacks backmux_screen_callbacks;
void backmux_screen_init_selection(struct backmux_screen *s);
void backmux_screen_init_links(struct backmux_screen *s);
void backmux_screen_free_links(struct backmux_screen *s);

#endif
