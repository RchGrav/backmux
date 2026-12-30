#pragma once
#ifndef BACKMUX_CONSOLE_MUX_H
#define BACKMUX_CONSOLE_MUX_H
/* console/mux.h - the compositor: pane composition and floating windows,
 * shared by the mux_*.c files (each says what it holds).
 *
 * A single process uses plain attach (attach.c) until a compositor command
 * is requested. Ctrl-Space r opens the Record Manager; Ctrl-Space c opens
 * chat; Ctrl-Space ? opens keyboard help. The compositor returns to plain
 * attach when one pane remains with no floating window, zoom, or arrows
 * that select or move after the prefix.
 *
 * Panes live on a map of zones, windows and quads (mux_map.h,
 * docs/map-spec.md): each has one home quad and fills the free quads of its
 * window by the window's H or V setting. The screen shows 2 by 2 quads, or
 * more as chosen (mux_view.c), and moves inside one zone half a window at a
 * time. */
#include "backmux/config.h"
#include "mux_service.h"
#include "backmux/types.h"
#include "backmux/console.h"
#include "backmux/core.h"
#include "backmux/store.h"
#include "backmux/screen.h"
#include "backmux/term.h"
#include "backmux/console_internal.h"
#include "overlay.h"
#include "th.h"

#include "mux_map.h"
#include "mux_panel.h"
#include "mux_settings.h"
#include "mux_viewport.h"
#define MUX_PLAY_FRAME_MS 4  /* playback renders up to 250 Hz (240 Hz / 256 Hz sub-beats) */
#define MUX_FRAME_MS 16      /* output is drawn at most this often */
#define MUX_LOOK_MS 250      /* fallback chat/inbox refresh without OS dir watches */
#define MUX_STATS_MS 1000 /* how often the counts, the load and the panes' stats are read */
#define MUX_BAR_ITEMS 40

/* Ctrl-Space sends NUL; the following unmodified key selects a command. */
#define KEY_PREFIX 0x00 /* the default; --detach-keys may name another lead key */

struct pane {
    char id[ID_STR_LEN];
    char name[ALIAS_MAX_LEN + 1];
    char sock[BACKMUX_PATH_MAX];
    char machine[ALIAS_MAX_LEN + 1]; /* a linked machine's process: its name (mux_links.c); "" here */
    char back[ID_STR_LEN]; /* opened by backmux NAME in that pane: the focus goes back there when this one ends (mux_open.c) */
    int rfd, wfd;
    unsigned char *out;
    size_t out_start, out_end, out_cap;
    struct backmux_screen *scr;
    struct bm_live_rows *live_rows, *staged_live_rows;
    struct mux_scroll_cache *scroll_cache;
    bool history_cleared; /* ED3 limits later archive access to post-clear evictions */
    bool staged_clear; /* ED3 supersedes earlier displacements in the same hold */
    int row, col, rows, cols; /* where its program is drawn, on its window */
    bool ended;
    char held[96];            /* opening bytes that may be a refusal */
    size_t held_len;
    bool heard;
    int brow;                 /* its name bar's row: the line above it, or its own first row at the top */
    int64_t detach_ms;        /* the detach keys went to its broker then (0 never): its closing is the detach */
    int box_col, box_w;       /* the name box in that bar, as last drawn (a click there renames) */
    int mark_col;             /* its window's [|] or [-] in that bar, as last drawn, -1 none (a click toggles) */
    int close_col;            /* the x at that bar's right end, as last drawn, -1 none (a click ends the process) */
    /* what it runs, for its name bar and chat: its record's pid, the
     * harness it is (agents.c) or its program's name, and its load */
    pid_t pid;
    char agent[AGENT_NAME_MAX];
    char program[64];
    char view_name[ALIAS_MAX_LEN + 1]; /* process name when the title shows its broker */
    char broker[ID_STR_LEN]; /* ACP broker shown by a backmux interface pane; "" none */
    char broker_harness[AGENT_NAME_MAX]; /* Display only. Chat still addresses the broker separately. */
    bool interface;
    uint64_t cpu_prev;
    int64_t cpu_at;
    int cpu_pct;  /* -1 not known */
    int queued_msgs; /* PTY messages held while user types (console/<id>.queued) */
    uint64_t rss; /* bytes, 0 not known */
    bool visible; /* on screen in the current view */
    bool prompt_empty; /* true while no non-Enter/Ctrl-C input has been sent since prompt */
    int order;    /* its place in the base's reading order (a stable sort by name) */
    int saved;    /* its home in the layout last saved or loaded, -1 none: where it goes back to */
    unsigned char rx_hdr[CONSOLE_FRAME_HEADER_LEN], rx_size_buf[CONSOLE_SIZE_PAYLOAD_LEN];
    uint8_t rx_hdr_used, rx_size_used;
    uint16_t rx_rem, committed_rows, committed_cols, proposed_rows, proposed_cols, pan_right, pan_up;
    uint32_t size_epoch, size_rev, size_req_id, proposed_epoch;
    int64_t pan_bar_until;
    bool pane_v2, pane_v2_decided, rx_is_size, size_controller, size_fixed, pan_drag_v, pan_drag_h;
};

static inline const char *mux_pane_harness(const struct pane *p) {
    return p->broker_harness[0] ? p->broker_harness : p->agent;
}

/* FL_JUMP: the panes by name. FL_MANAGER: the Record Manager, which lists
 * every process record and attaches, starts, plays, and exports them. (The
 * map panels are floating windows of their own: mux_panel.h.) */
enum floater { FL_NONE, FL_JUMP, FL_MANAGER, FL_SCENE, FL_SPEED, FL_WEATHER, FL_MENU, FL_BUTTONS, FL_SHELF, FL_PREFIX };
#define MUX_LAYOUT_MAX 32 /* layouts listed in the panel */
/* What a process record is now: a running terminal (a pane can show it), a
 * running process without a terminal (its output opens in a viewer pane),
 * or ended (it can be started again). */
enum pick_cat { PK_TTY, PK_SCROLL, PK_ENDED, PK_CATS };
#define MUX_MANAGER_LAYOUT (-2) /* a Record Manager row that is a saved layout, not a record */
#define MUX_MANAGER_REMOTE (-3) /* a Record Manager row that is a machine (mux_manager_remotes.c) */

/* The prefix forms of Alt-arrows and Ctrl-Alt-arrows, for terminals that
 * do not send those. MODE_NAV (the prefix then an arrow): arrows select the
 * adjacent pane. MODE_MOVE (the prefix then m): arrows move the active
 * pane and 1-9 send it to a window. Enter or Esc ends either one. Any other
 * key ends it too and is then handled as usual, so neither holds the
 * keyboard. */
enum mode { MODE_NONE, MODE_NAV, MODE_MOVE };

/* Profile name prompt in the active pane's footer: Enter confirms, Esc cancels. */
/* CHAT: the person's chat name, on the bar; END: a pane confirmation (mux_end.c) */
enum prompt { PROMPT_NONE, PROMPT_RENAME, PROMPT_SAVE, PROMPT_CHAT, PROMPT_END };

struct pick {
    char id[ID_STR_LEN];
    char name[ALIAS_MAX_LEN + 1];
    char sock[BACKMUX_PATH_MAX];
    char program[256];
    char args[512];
    char working[BACKMUX_PATH_MAX];
    char started[64];
    char agent[AGENT_NAME_MAX];
    bool tty, pipe, shell, acp; /* how it ran: on a PTY, on pipes (-i), a backmux shell */
    int exit_code;         /* ended: how, -1 not known */
    bool lost;             /* from an earlier boot with no exit recorded: a restart took it */
};

/* A clickable stretch of the bar, as last drawn. */
enum bar_act { BA_NONE, BA_STOP_VIEW, BA_TTY, BA_SCROLL, BA_ENDED, BA_CHAT, BA_CHANGES, BA_TODO, BA_INFO, BA_MENU, BA_LOCK,
               BA_HELP, BA_RECORDS, BA_EQUAL, BA_SLIDE, BA_MOVE, BA_WINMAP, BA_ZONEMAP, BA_WEATHER,
               BA_SHELF, BA_SHELF_ITEM, BA_PINNED_PANE, BA_SERVER, BA_VAULT };
struct bar_hit {
    int x0, x1;
    enum bar_act act;
    int payload;
};

struct mux_copy_buffer {
    char *data;
    size_t len, cap;
};

struct mux {
    struct bm_image *image; /* mux_image.c */
    struct mux_image_job { bool event, here; char where[ALIAS_MAX_LEN + 1]; } image_job;
    struct mux_manager *manager;
    struct bm_changes *changes;
    struct float_win changes_win;
    struct bm_todo *todo;
    struct float_win todo_win;
    struct bm_web *web;
    struct float_win web_win, records_win;
    bool records_background; /* Retain the list while shelved or the pane has focus. */
    struct bm_launcher *launcher;
    struct float_win launcher_win;
    bool todo_top, todo_saved_valid;
    int todo_saved_x, todo_saved_y, todo_saved_w, todo_saved_h;
    int64_t workspace_started;
    struct mux_export_job *export_job;
    const struct backmux_store *store;
    char me[ALIAS_MAX_LEN + 1];
    /* The base layout: where panes really are, the pane whose home is the
     * place (x, y) at base[y * MUX_MAP + x]. Only attach, swap, move
     * and a pane leaving change it (mux_shape.c). */
    struct pane *base[MUX_SLOTS];
    char layout_result[4096];
    bool layout_partial;
    /* each zone's layout, last loaded or saved there ("" none), and a print
     * of the zone as it was then (mux_layout_changed) */
    char zone_layout[MUX_ZONES][BACKMUX_AT_MACHINE_MAX]; /* NAME, or NAME@MACHINE for a linked machine's */
    uint64_t zone_print[MUX_ZONES];
    /* the Layouts tab (mux_layouts.c): the saved layouts, and the one each
     * zone autoloads ("" none) */
    char lay_names[MUX_LAYOUT_MAX][ALIAS_MAX_LEN + 1];
    char lay_autoload[MUX_ZONES][ALIAS_MAX_LEN + 1];
    int nlay;
    struct pane *active;   /* the pane keys go to */
    struct mux_play *play; /* a pane showing its recording (mux_play.c); NULL when every pane is live */
    struct { struct pane *pane; int row, col, end_row, end_col; struct backmux_snapshot snap;
             struct bm_live_rows *rows; uint8_t *wraps; bool replaced; } copying;
    struct mux_scroll *scroll; /* a pane showing its scrollback (mux_scroll.c); NULL when none is */
    /* the pane being moved a place at a time, and the pane it last pushed
     * off its saved home: that one goes back when the mover moves on */
    struct pane *mover, *displaced;
    struct bm_zoom_peek *zoom_peek; /* Rust-owned non-destructive zoom/peek, bar pins, Window Panel menu */
    struct bm_zoom_motion *zoom_motion; /* Rust-owned Hermite zoom pose & Keep/Fit policy (RC2 §5) */
    struct bm_float_mgr *floats;    /* Rust-owned float geometry, Pin, dodge, Shelf (N) */
    struct bm_bar *bar;             /* Rust-owned bottom bar layout, Menu, Button Manager */
    /* each window's H or V setting (zone * 9 + window): with H a free quad
     * goes to the pane beside it (full-width rows), with V to the pane above
     * or below it (full-height columns). A window with no panes is V. */
    bool wide[MUX_WINDOWS]; /* each window's H ([-]) or V ([|]) */
    /* the view (mux_view.c): vw by vh quads (vw_want, vh_want as chosen;
     * fewer where the terminal has no room), its top-left place (vx, vy)
     * always in one zone: even = on a window, odd = between two */
    int vw, vh, vw_want, vh_want, vx, vy;
    /* the screen as laid out last (mux_band.c): the pane on each quad in
     * view (row * vw + column), the screen's parts and its dividers */
    struct pane *cell[MUX_VIEW_CELLS];
    struct mux_part part[MUX_VIEW_CELLS];
    struct mux_divider div[MUX_VIEW_CELLS];
    int nparts, ndiv;
    /* each zone's adjusted views and their ratios (mux_split.c); grid: the
     * screen shows the pure grid for now (the prefix then =); the dividers
     * dragged, a column line in the low byte and a row line in the next,
     * each its index + 1 (mux_adjust.c) */
    struct mux_splits splits[MUX_ZONES];
    bool grid;
    int adj_drag, adj_last;
    int adj_ratio[2][MUX_ZONE];
    int64_t adj_press_ms;
    /* the slide (mux_slide.c): the frame before the view moved, the one
     * after, how far it moved (quadrants) and since when */
    struct backmux_lines borders;
    struct backmux_snapshot slide_from, slide_to;
    struct {
        struct mux_part from[MUX_VIEW_CELLS], to[MUX_VIEW_CELLS];
        struct mux_part shown[MUX_VIEW_CELLS];
        int count;
        int64_t start;
        double duration;
    } edges;
    struct {
        struct mux_part from[2 * MUX_VIEW_CELLS], to[2 * MUX_VIEW_CELLS], shown[2 * MUX_VIEW_CELLS];
        int count, rows, cols;
        bool ready;
    } travel;
    bool slide_pending; /* the frame after is still to be composed */
    int slide_dx, slide_dy;
    int64_t slide_start;
    /* Start and destination in map coordinates. */
    bool cam;
    int cam_fx, cam_fy, cam_tx, cam_ty;
    bool dry; /* laying a window out to draw it only: nothing is resized or told */
    struct pane *glide;
    int glide_row, glide_col;
    int zooming; /* the pane in glide is zooming: 1 to the whole screen, -1 back to its place */
    enum mode mode;
    bool help, confirm_end, actions_popup;
    struct mux_help_ui help_ui;
    struct mux_settings_ui settings_ui;
    bool sync_probed;  /* sent DECRQM ?2026$p once on attach/start */
    bool dismiss_press; /* the press that closed help or the Record Manager is held: its motion and release are dropped */
    enum prompt prompt;
    struct pane *prompt_pane;
    char end_programs[256];
    int end_row, cancel_x, terminate_x;
    bool end_paste;
    char in[ALIAS_MAX_LEN + 1];
    size_t in_cur; /* where typing goes in in (mux_field.h) */
    bool assumed;          /* the frame on the terminal was assumed (inline) */
    struct compositor *comp;
    void *presenter;
    struct { int mode, percent; bool living, clear, snowman, grabbed, hidden, behavior_attached; } scene;
    bool output_failed;
    int trows, tcols;
    struct bm_feedback *feedback;
    struct bm_watermarks *watermarks;
    bool speed_drag;
    int motion_zone;
    char view_session[13];
    bool local_grab; /* Distinguish the local controller from the shared broker. */
    struct backmux_event_watch requests;
    bool dirty, output_only_dirty, chat_dirty;
    int64_t now, last_render_ms;
    bool lead;
    /* the keys in force (--detach-keys, else Ctrl-Space then q): plain attach
     * and the compositor read the same ones, so a prefix given there is the
     * prefix here too */
    unsigned char prefix, detach_key;
    bool advertise; /* the panes changed: rewrite chat/mux.<pid> for backmux swap */
    /* the floating window that is not chat */
    enum floater fl;
    int pick_sel; /* the selected row of the pane list (FL_JUMP) */
    struct bm_windows *windows; /* borrowed from the Rust compositor */
    struct mux_panels pn; /* the map panels (mux_panel.h) */
    bool panel;   /* the Record Manager alone on a terminal (backmux manager): no panes to attach to */
    /* backmux shell: the compositor from the start, for good (never handed
     * back to plain attach), with the bar and chat */
    bool resident;
    bool last_pane_closed; /* Distinguish closing a shell from visiting an empty shared zone. */
    int arows; /* the rows the panes share: the terminal's, less the bar's */
    /* the bar: its counters, the machine's load, and where its buttons are */
    int n_tty, n_scroll, n_ended;
    uint64_t sys_busy, sys_total;
    int sys_cpu;                 /* percent, -1 not known */
    uint64_t mem_total, mem_used; /* bytes, 0 not known */
    uint64_t recording_bytes;
    int64_t next_recording_size;
    int64_t next_stats;
    struct bar_hit hits[MUX_BAR_ITEMS];
    int nhits;
    bool in_fresh; /* the name prompt shows the name as it is: the first key typed replaces it */
    struct pane *app; /* the pane Assist asks about: the last one in focus that is not an agent */
    char notice[160];
    int64_t notice_until;
    bool link_click; /* a Ctrl-click opened a link: its release is not the program's */
    /* The user's chat window, floating over the panes. */
    struct chat *chat;
    struct bus *bus; /* the machine's bus (bus.h); NULL without one */
    struct mux_share *share; /* the machine's one map, kept over the bus (mux_share.c) */
    struct mux_approvals *approvals; /* bar-anchored sign-in approval popups (mux_approval.c) */
    struct mux_weather weather;
    struct bm_comp_capture *comp_cap; /* Format 6 compositor recorder/streamer (crates/backmux-app) */
    struct bm_chat_history *chat_hist; /* linked-machine chat cursor & dedup (crates/backmux-app) */
    struct mux_link_waits *link_waits; /* attaches waiting for a linked machine's stream (mux_link_wait.c) */
    off_t inbox_off;
    struct { char name[ALIAS_MAX_LEN + 1]; off_t off; } was[4]; /* chat names renamed from: read until restart */
    int64_t next_look;
    /* An escape sequence or UTF-8 input character split across reads. */
    unsigned char esc[64];
    size_t esc_len;
    unsigned char out[4096]; /* keys for the focused pane, sent at the end of a read */
    size_t out_len;
};

/* ---- what outlives one run of the compositor ----------------------------
 * Plain attach hands the terminal to the compositor and takes it back as
 * panes come and go, in one process; these belong to the person's terminal,
 * not to one run, so they live here. */
extern bool g_bar;
extern bool g_info;
extern bool g_slide; /* pane slides and movements (config slide; the bar's Slide) */
extern char g_locked[MUX_MAX_PANES][ID_STR_LEN];

/* ---- drawing ----------------------------------------------------------- */

static const struct comp_style ST_SEP = {0, 244, -1};
/* floating windows: a framed panel, keys in amber, headings in blue */
static const struct comp_style ST_BOX = {0, 252, 236};
static const struct comp_style ST_BOX_DIM = {0, 245, 236};
static const struct comp_style ST_FRAME = {0, 67, 236};
static const struct comp_style ST_FRAME_TITLE = {BACKMUX_ATTR_BOLD, 231, 236};
static const struct comp_style ST_KEY = {BACKMUX_ATTR_BOLD, 179, 236};
static const struct comp_style ST_HEAD = {BACKMUX_ATTR_BOLD, 110, 236};
static const struct comp_style ST_SEL = {BACKMUX_ATTR_BOLD, 16, 150};
static const struct comp_style ST_BAD = {BACKMUX_ATTR_BOLD, 203, 236};
static const struct comp_style ST_LETTER = {BACKMUX_ATTR_BOLD, 16, 220};
/* the map panels: light lines, the heavy lines of where the screen is,
 * and the quad a drop would land in */
static const struct comp_style ST_MAP_LINE = {0, 250, 236};
static const struct comp_style ST_MAP_DROP = {BACKMUX_ATTR_BOLD, 16, 220};
/* Name fields, labels, controls and state flags. */
static const struct comp_style ST_NB_EDIT = {BACKMUX_ATTR_UNDERLINE, 231, 24};
static const struct comp_style ST_NB_FRESH = {BACKMUX_ATTR_BOLD, 16, 152};
static const struct comp_style ST_NB_LETTER = {0, 250, 238};
static const struct comp_style ST_NB_FLAG = {BACKMUX_ATTR_BOLD, 16, 179};
static const struct comp_style ST_NB_STAT = {0, 245, -1};
/* the bar: dark, its counters in green, blue and red, its toggles in two states */
static const struct comp_style ST_BAR = {0, 250, 235};
static const struct comp_style ST_BAR_DIM = {0, 242, 235};
static const struct comp_style ST_CNT_TTY = {BACKMUX_ATTR_BOLD, 114, 235};
static const struct comp_style ST_CNT_SCROLL = {BACKMUX_ATTR_BOLD, 75, 235};
static const struct comp_style ST_CNT_ENDED = {BACKMUX_ATTR_BOLD, 203, 235};
static const struct comp_style ST_BTN_OFF = {0, 248, 238};
static const struct comp_style ST_BTN_CHAT = {BACKMUX_ATTR_BOLD, 231, 25};
static const struct comp_style ST_BTN_INFO = {BACKMUX_ATTR_BOLD, 231, 29};
static const struct comp_style ST_BTN_ON = {BACKMUX_ATTR_BOLD, 16, 179};
static const struct comp_style ST_BTN_ZOOM = {BACKMUX_ATTR_BOLD, 16, 77};  /* zoom: green */
static const struct comp_style ST_BTN_UNREAD = {BACKMUX_ATTR_BOLD | BACKMUX_ATTR_BLINK, 231, 124};
static const struct comp_style ST_WIN = {0, 250, 237};
static const struct comp_style ST_WIN_CUR = {BACKMUX_ATTR_BOLD, 16, 150};
static const struct comp_style ST_MODE = {BACKMUX_ATTR_BOLD, 16, 220};
static const struct comp_style ST_NOTE = {BACKMUX_ATTR_BOLD, 230, 235};


/* ---- the compositor's functions, by file ---------------------------- */
/* mux_pane.c */
bool mux_pane_locked(const struct pane *p);
void mux_set_locked(const struct pane *p, bool on);
int64_t mux_mono_ms(void);
void mux_notice(struct mux *m, const char *fmt, ...);
/* mux_url.c: the web address at a pane's screen cell; Ctrl-click opens it */
bool mux_url_at(const struct pane *p, int row, int col, char *out, size_t n);
bool mux_open_link(struct mux *m, struct pane *p, int row, int col);

/* Playback (mux_play.c): the active pane shows its own recording. enter is
 * the prefix then `,`. key is offered every key while a pane plays and says
 * whether it took it. tick moves the playhead by the time that passed. blit
 * draws the pane from its recording, false when the pane is live. */
struct mux_play;
void mux_play_enter(struct mux *m);
void mux_play_find(struct mux *m);
int mux_play_watch_fd(struct mux *m);
int mux_manager_watch_fd(struct mux *m);
void mux_manager_growth(struct mux *m);
void mux_play_growth(struct mux *m);
int64_t mux_play_due(const struct mux *m);
void mux_play_leave(struct mux *m);
void mux_play_scroll(struct mux *m, int delta);
bool mux_play_mouse(struct mux *m, int b, int row, int col, bool release);
int mux_play_search_fd(struct mux *m);
int mux_manager_search_fd(struct mux *m);
bool mux_play_key(struct mux *m, const unsigned char *k, size_t n);
void mux_play_tick(struct mux *m);
bool mux_play_blit(struct mux *m, const struct pane *p);
bool mux_play_on(const struct mux *m, const struct pane *p);
void mux_play_cursor(const struct mux *m, const struct pane *p, struct comp_want *want);
bool mux_play_moving(const struct mux *m);
/* The scrollback (mux_scroll.c): the active pane's text, reflowed to the
 * pane, scrolled by the prefix then PgUp, Shift-PgUp, or the wheel. key and
 * wheel say whether they took the input; due is how long until its bar
 * hides, -1 when nothing is waiting, and drops the scrollback of a closed
 * pane. */
int64_t mux_scroll_sync_due(struct mux *m, struct pane *p, int64_t now_ms);
void mux_scroll_feed(struct mux *m, struct pane *p, const char *bytes, size_t len);
void mux_scroll_enter(struct mux *m, int rows_up);
void mux_scroll_leave(struct mux *m);
bool mux_scroll_mouse(struct mux *m, int b, int row, int col, bool release);
void mux_image_start(struct mux *m, bool event); /* mux_image.c: event, an empty paste */
bool mux_image_event(struct mux *m, bool *key);
void mux_image_done(struct mux *m, bool cancel);
void mux_copy_draw(struct mux *m);
void mux_copy_cancel(struct mux *m);
bool mux_copy_blit(struct mux *m, const struct pane *p);
bool mux_copy_mouse(struct mux *m, struct pane *p, int b, int row, int col, bool release);
void mux_pane_take_clipboard(struct mux *m, struct pane *p);
bool mux_pane_drain(struct mux *m, struct pane *p);
bool mux_scroll_key(struct mux *m, const unsigned char *k, size_t n);
bool mux_scroll_wheel(struct mux *m, struct pane *p, bool up);
bool mux_scroll_blit(struct mux *m, const struct pane *p);
bool mux_scroll_on(const struct mux *m, const struct pane *p);
bool mux_scroll_dragging(const struct mux *m);
static inline bool mux_selecting(const struct mux *m) {
    return m && (m->copying.pane != NULL || mux_scroll_dragging(m));
}
int64_t mux_scroll_due(struct mux *m);
int mux_scroll_watch_fd(const struct mux *m);
void mux_scroll_growth(struct mux *m);
int mux_pane_frame(struct pane *p, unsigned char type, const void *payload, uint16_t len);
bool mux_pane_writing(const struct pane *p);
void mux_pane_flush(struct pane *p);
int mux_pane_send(struct pane *p, const void *bytes, size_t n);
void mux_pane_fit(struct pane *p, int rows, int cols);
void mux_open_size(const struct mux *m, const char *id, int *rows, int *cols);
void mux_pane_free(struct pane *p);
void mux_pane_forget(struct mux *m, struct pane *p);
void mux_identify_first_sock(const char *record_dir, const char *first_sock,
                             char *id_out, size_t id_cap,
                             char *name_out, size_t name_cap);
struct pane *mux_pane_open(const char *id, const char *name, const char *sock, int rows, int cols, const char **why);
/* The pane over a console connection that is open already (fd to read, w
 * to write): the attach handshake, then up to refusal_ms for a refusal.
 * NULL with why, and the connection closed; *busy when another client
 * holds the console. */
struct pane *mux_pane_over(const char *id, const char *name, const char *sock, int fd, int w, int rows, int cols,
                           int refusal_ms, const char **why, bool *busy);
void mux_pane_identify(struct mux *m, struct pane *p);
struct pane *mux_pane_for_record(const struct mux *m, const char *id);
void mux_pane_load(struct pane *p, int64_t now);
int mux_run_self(char *const args[], char *err, size_t en, char *out, size_t on);
struct bm_terminal;
bool mux_start_terminal(const struct bm_terminal *request, bool system, char *id, size_t cap, char *err, size_t en);
int mux_run_self_in(const char *cwd, char *const args[], char *err, size_t en, char *out, size_t on);
FILE *mux_tmpfile(void); /* tmpfile(), closed on exec: processes the terminal starts do not inherit it */
/* mux_layout.c: the screen's decorations (the map functions: mux_map.h) */
void mux_go_alt(struct mux *m);
bool mux_decorated(const struct mux *m);
bool mux_bar_on(const struct mux *m);
bool mux_info_on(const struct mux *m);
/* mux_find.c */
struct pane *mux_find(const struct mux *m, const char *word, int *slot, const char **why);
/* mux_slide.c */
/* mux_layouts.c: a layout is one zone's panes. save keeps the zone in
 * view; load replaces zone z (-1: the zone in view), and keep, the
 * terminal's own shell, joins it. autoload loads each zone's marked layout
 * (backmux layout default) when the machine's first terminal starts. */
bool mux_layout_save_zone(struct mux *m, const char *name, int zone, const char **why);
bool mux_layout_save(struct mux *m, const char *name, const char **why);
bool mux_layout_load(struct mux *m, const char *machine, const char *name, int z, struct pane *keep, const char **why);
void mux_layout_autoload(struct mux *m, struct pane *first);
bool mux_layout_changed(const struct mux *m, int z); /* zone z differs from its layout */
int mux_layout_autoload_zone(const struct mux *m, const char *name); /* the zone that loads it at start, 1-9; 0 none */
static inline bool mux_is_zoomed(const struct mux *m) { return m && bm_zoom_active(m->zoom_peek); }
void mux_zoom_pane(struct mux *m, struct pane *p);
void mux_zoom_exit(struct mux *m);
void mux_manager_open(struct mux *m, const struct pane *here);
void mux_manager_open_slot(struct mux *m, int slot);
void mux_manager_select_kind(struct mux *m, int kind);
void mux_manager_look(struct mux *m);
bool mux_manager_open_player(struct mux *m, const char *path, uint64_t run);
void mux_manager_close(struct mux *m);
bool mux_manager_moving(const struct mux *m);
void mux_manager_draw(struct mux *m, struct comp_want *want);
void mux_manager_key(struct mux *m, const unsigned char *key, size_t len);
bool mux_records_pointer(struct mux *m, int b, int row, int col, bool release);
void mux_manager_mouse(struct mux *m, int b, int col, int row, bool release);
void mux_manager_export_active(struct mux *m);
void mux_panes_fit(struct mux *m);
void mux_layouts_read(struct mux *m);
void mux_manager_name_layout(struct mux *m);
void mux_serve_requests(struct mux *m, int *requested_zone);
void mux_place_parts(struct mux *m);
void mux_animate_layout(struct mux *m, const struct mux_part *old, int n);
struct mux_part mux_translate(struct mux_part from, struct mux_part to, double e);
void mux_change_edges(struct mux *m, int window);
bool mux_edge_frame(struct mux *m, struct comp_want *want);
void mux_travel_begin(struct mux *m);
bool mux_travel_frame(struct mux *m, double progress, struct comp_want *want);
void mux_draw_travel(struct mux *m, struct mux_part *parts, int count, struct comp_want *want);
void mux_travel_finish(struct mux *m);
void mux_slide_begin(struct mux *m, int nx, int ny);
void mux_move_layout(struct mux *m);
void mux_zoom_begin(struct mux *m);
bool mux_slide_frame(struct mux *m, struct comp_want *want);
bool mux_sliding(const struct mux *m);
void mux_slide_stop(struct mux *m);
/* mux_procs.c */
void mux_refresh_stats(struct mux *m);
/* What the record `id` is now (enum pick_cat), -1 when it has no record.
 * *p, when given, is filled for mux_launch_pick. */
int mux_record_pick(const struct mux *m, const char *id, struct pick *p);
int mux_open_request(struct mux *m, const char *id, const char *from, bool local_only, const char *machine,
                     const char *name, char *why, size_t wn);
struct pane *mux_back_of(const struct mux *m, const struct pane *p);
/* The same, and what its process runs now into command (the Record
 * Manager's Command column): a hosting shell's foreground workload, else
 * the terminal's program; for an ended process, its launch command. */
int mux_record_look(const struct mux *m, const char *id, char *command, size_t n);
int mux_record_look_meta(const struct mux *m, const char *id, char *command, size_t n, bool *acp_out,
                         char *view_broker, size_t vb_n);
/* Attach a running terminal as a pane, open a process without a terminal
 * in a viewer pane, or start an ended process again. New panes use
 * free subquads. A failed launch returns false with a notice. */
bool mux_launch_pick(struct mux *m, const struct pick *p, int cat, struct pane *replace);
bool mux_launch_pick_at(struct mux *m, const struct pick *p, int cat, struct pane *replace, int target_slot);
void mux_active_cwd(const struct mux *m, char *cwd, size_t n);
void mux_new_terminal(struct mux *m, int at); /* at: a free place, -1 where a new pane goes */
struct pane *mux_open_id(struct mux *m, const char *id, const char *fallback_name);
bool mux_open_pane_id(struct mux *m, const char *id, const char *fallback_name, int at);
bool mux_launch_record(struct mux *m, const char *id, const char *cwd, bool launch,
                       char started[ID_STR_LEN], char *error, size_t size);
bool mux_start_again(struct mux *m, const char *id, const char *name);
/* mux_layout_member.c: one pane of a layout - its process by its saved
 * ID, else by its name; on machine (NULL: here) its running terminal. */
struct mux_lay_pane {
    char name[ALIAS_MAX_LEN + 1];
    char id[ID_STR_LEN]; /* "" for a pane by name (mux_layouts.c) */
};
enum { LAY_TAKEN, LAY_ATTACHED, LAY_STARTED, LAY_NEW };
struct pane *mux_layout_member(struct mux *m, const char *machine, const char *layout, int z, const struct mux_lay_pane *lp,
                               const char *cwd, int *how, const char **why);
/* mux_chat.c */
bool mux_write_small(const char *path, const char *text, size_t len); /* false: not written */
size_t mux_read_small(const char *path, char *out, size_t cap);
void mux_on_sent(void *app, const char *label, const char *text, size_t len);
void mux_chat_look(struct mux *m);
void mux_arm_requests(struct mux *m);
void mux_chat_release(struct mux *m); /* at the end: the old chat names kept go */
void mux_chat_to_app(void *app, const unsigned char *bytes, size_t n);
void mux_chat_pointer(void *app, int b, int x, int y, bool release);
void mux_chat_key_pressed(struct mux *m);
void mux_chat_click(struct mux *m, int row, int col);
bool mux_chat_quick_keys(struct mux *m);
void mux_chat_avoid(struct mux *m, struct pane *p, bool always); /* chat off p: if it covers it, or always */
void mux_advertise(struct mux *m);
/* mux_draw.c */
int mux_put(struct mux *m, int row, int col, int max, const char *text, const struct comp_style *st);
int mux_text_cols(const char *s);
void mux_draw_frame(struct mux *m, int y, int x, int h, int w, const char *title, const char *hint);
void mux_key_label(unsigned char k, char out[16]);
void mux_human_bytes(uint64_t b, char *out, size_t n);
void mux_pane_activity(struct mux *m, const char *notice);
void mux_answer(struct mux *m, int ok, const char *why);
int mux_control(struct mux *m, const char *id, const char *action, char *why, size_t n);
void mux_render(struct mux *m);
void mux_compose_panes(struct mux *m, struct comp_want *want);
void mux_end_describe(struct mux *m, struct pane *p);
void mux_end_draw(struct mux *m, struct comp_want *want);
void mux_end_click(struct mux *m, int row, int col);
/* mux_help.c */
void mux_draw_help(struct mux *m);
bool mux_help_key(struct mux *m, const unsigned char *k, size_t n);
/* mux_bar.c */
void mux_draw_bar(struct mux *m);
void mux_bar_click(struct mux *m, enum bar_act act, int payload);
#include "mux_bar_menus.h"
/* mux_keys.c */
int mux_edit_pane(const struct mux *m, const struct pane *p, char *name, char *message, size_t size);
void mux_prompt_open(struct mux *m, enum prompt kind);
void mux_prompt_key(struct mux *m, const unsigned char *k, size_t n);
char mux_arrow_of(const unsigned char *k, size_t n, int *mod, bool letters);
bool mux_mode_key(struct mux *m, const unsigned char *k, size_t n);
void mux_floater_key(struct mux *m, const unsigned char *seq, size_t n);
void mux_open_floater(struct mux *m, enum floater f);
int mux_command(struct mux *m, unsigned char key);
/* mux_input.c */
void mux_handle_mouse(struct mux *m, int b, int x, int y, bool release);
void mux_to_pane(struct mux *m, const unsigned char *b, size_t n);
int mux_handle_input(struct mux *m, const unsigned char *buf, size_t n);
#include "mux_launcher.h"
#endif
