/* screen/screen_impl.h - the live terminal's insides, shared by the files
 * of the screen layer and by no one else (include/backmux/screen.h is the
 * interface). */
#pragma once
#ifndef BACKMUX_SCREEN_IMPL_H
#define BACKMUX_SCREEN_IMPL_H

#include "backmux/config.h"
#include "backmux/screen.h"
#include "vterm.h"

struct backmux_screen;

/* Optional VT engine vtable: installed by screen_blood.c (`blood/vt` + `blood/screen`)
 * in `backmux` and `backmux-test`; NULL in `backmux-shim` / standalone `screen-test`. */
struct backmux_vt_ops {
    bool (*init)(struct backmux_screen *s, int rows, int cols);
    void (*free_screen)(struct backmux_screen *s);
    void (*feed)(struct backmux_screen *s, const char *bytes, size_t n);
    void (*resize)(struct backmux_screen *s, int rows, int cols);
    void (*size)(const struct backmux_screen *s, int *rows, int *cols);
    bool (*row_continues)(const struct backmux_screen *s, int row);
    void (*modes)(const struct backmux_screen *s, struct backmux_screen_modes *out);
    size_t (*take_output)(struct backmux_screen *s, char *buf, size_t cap);
    void (*discard_output)(struct backmux_screen *s);
    const char *(*title)(const struct backmux_screen *s);
    int (*cursor_style)(const struct backmux_screen *s);
    unsigned (*take_bells)(struct backmux_screen *s);
    bool (*take_clipboard)(struct backmux_screen *s, char **out, size_t *len);
    int (*char_width)(uint32_t cp);
    int (*send_key)(struct backmux_screen *s, const char *name);
    void (*send_paste)(struct backmux_screen *s, const char *text, size_t n);
    int (*send_mouse)(struct backmux_screen *s, const char *action, int button, int row, int col);
    void (*mouse_event)(struct backmux_screen *s, enum backmux_mouse_event ev, int button, int row, int col, int mods);
    bool (*display_cursor)(const struct backmux_screen *s, int *row, int *col, bool *visible);
    void (*cursor)(const struct backmux_screen *s, int *row, int *col);
    void (*palette)(const struct backmux_screen *s, uint8_t fg[3], uint8_t bg[3], uint8_t palette[256][3]);
    uint64_t (*pub_gen)(const struct backmux_screen *s);
    int (*snapshot)(const struct backmux_screen *s, struct backmux_snapshot *out);
    const struct backmux_snapshot *(*view)(struct backmux_screen *s, uint64_t *id);
    bool (*sync_active)(const struct backmux_screen *s);
    int64_t (*sync_due)(struct backmux_screen *s, int64_t now_ms);
    void (*end_sync)(struct backmux_screen *s);
    const char *(*link)(const struct backmux_screen *s, unsigned id);
};

void backmux_screen_install_vt_ops(const struct backmux_vt_ops *ops);
const struct backmux_vt_ops *backmux_vt_ops_get(void);

struct backmux_screen {
    uint64_t blood_vt; /* non-zero when backed by Blood `HostVtScreen` (s->vt is NULL) */
    VTerm *vt;
    VTermScreen *vs;
    VTermState *state;
    char *out;      /* pending bytes for the PTY */
    size_t out_len, out_cap;
    char title[256];
    size_t title_len;
    bool title_open;
    char *link_scratch;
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
    bool sync_active, sync_explicit; /* published frame held, DEC mode 2026 */
    bool sync_ed3, sync_displaced, sync_prelude;
    bool sync_top_continues, paint_seen, publish_pending;
    int sync_cursor_style;
    int64_t sync_since_ms, refill_since_ms;
    struct backmux_snapshot sync_snap;
    struct backmux_snapshot display;
    uint64_t display_gen, surface_id, delta_base;
    struct backmux_row_damage *pending, *delta;
    bool repaint, incremental;
    int move_top, move_end, move_delta; /* source = destination + delta in this band */
    struct backmux_row_shift published_shift;
    uint64_t pub_gen;            /* incremented when externally visible frame changes */
    const VTermParserCallbacks *parser;
    VTermParserCallbacks observer;
};

/* libvterm's cell as backmux's. */
void backmux_screen_cell_of(const struct backmux_screen *s, const VTermScreenCell *vc, struct backmux_cell *hc);
int backmux_live_header(const struct backmux_screen *, struct backmux_snapshot *);
int backmux_screen_capture_live(const struct backmux_screen *s, struct backmux_snapshot *out);
bool backmux_screen_live_continues(const struct backmux_screen *s, int row);
void backmux_screen_init_sync(struct backmux_screen *s);
void backmux_screen_clear_sync(struct backmux_screen *s);
void backmux_screen_resize_sync(struct backmux_screen *s, int rows, int cols);
extern const VTermScreenCallbacks backmux_screen_callbacks;
void backmux_screen_init_selection(struct backmux_screen *s);
void backmux_screen_init_links(struct backmux_screen *s);
void backmux_screen_free_links(struct backmux_screen *s);

#endif
