#pragma once
#ifndef BACKMUX_CONSOLE_MUX_H
#define BACKMUX_CONSOLE_MUX_H
/* console/mux.h - the compositor: pane composition and floating windows,
 * shared by the mux_*.c files (each says what it holds).
 *
 * A single process uses plain attach (attach.c) until a compositor command
 * is requested. Ctrl-Space p a opens the attach picker; Ctrl-Space c opens
 * chat; Ctrl-Space ? opens keyboard help. The compositor returns to plain
 * attach when one pane remains with no floating window or active mode.
 *
 * Each pane attaches to one broker. The broker owns the authoritative
 * screen and answers terminal queries for NO_TERMINAL clients. This layer
 * mirrors each process's output and composes the panes and overlays, then
 * writes only changed cells (compose.c).
 *
 * Panes live on a map of places (mux_shape.c, docs/map-spec.md): each has
 * one home place and holds a rectangle of up to 2 by 2 places from it. The
 * screen shows 2 by 2 places and moves over the map one place at a time.
 *
 * The bar along the bottom (prefix f hides it) is the mouse's way to
 * everything the keys do: counters that open the process launcher, the
 * person's chat, Info, the windows, toggles, and the machine's load. Info
 * (prefix i) gives each pane a name bar - its name in a box in the middle,
 * what it runs and its load at the right - drawn on the line above the pane
 * (the split line, where there is one), so it costs a row only at the top
 * of the screen. Both show while the screen is the compositor's for good -
 * backmux shell, or more than one pane - never for a moment's chat over one
 * program, whose size would change twice for nothing. */
#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/console.h"
#include "backmux/core.h"
#include "backmux/store.h"
#include "backmux/screen.h"
#include "backmux/term.h"
#include "backmux/console_internal.h"
#include "overlay.h"
#include "th.h"

/* The map: 3 zones of 3 windows of 2 places, each way. A place's index is
 * y * MUX_MAP + x, counted from the top left (as screenshot rulers and
 * mouse clicks count). */
#define MUX_MAP 18
#define MUX_ZONE 6                    /* places across a zone */
#define MUX_SLOTS (MUX_MAP * MUX_MAP) /* places */
#define MUX_VIEW_MAX (MUX_MAP - 2)    /* the furthest the view's top-left place goes */
#define MUX_MAX_WINDOWS 9             /* windows in a zone, numbered 1-9 in reading order */
#define MUX_MAX_PANES 36              /* panes on one terminal (the limit before the map: unchanged) */
/* The view's arrangement: the base as it is, spread over every window, or
 * packed four to a window from the first. */
enum arrangement { ARR_BASE, ARR_SPREAD, ARR_PACK };
#define MUX_FRAME_MS 16      /* output is drawn at most this often */
#define MUX_LOOK_MS 250      /* how often chat looks at the inbox and its owner */
/* How often a FIFO pane is read without poll saying so. Why: macOS's poll
 * never reports a FIFO's writer closing (Linux says POLLHUP), so a pane whose
 * process ended would stay on screen; a read returning 0 is the only sign.
 * The same interval as the attach client's probe. */
#define MUX_FIFO_PROBE_MS 250
#define MUX_PICK_MAX 64
#define MUX_STATS_MS 1000 /* how often the counts, the load and the panes' stats are read */
#define MUX_BAR_ITEMS 40

/* Ctrl-Space sends NUL; the following unmodified key selects a command. */
#define KEY_PREFIX 0x00 /* the default; --detach-keys may name another lead key */
#define MUX_RESIZE_STEP 5 /* percentage points per resize keypress */
#define MUX_PCT_MIN 10    /* no pane narrower or shorter than this share */
#define MUX_PCT_MAX 90

struct pane {
    char id[ID_STR_LEN];
    char name[ALIAS_MAX_LEN + 1];
    char sock[BACKMUX_PATH_MAX];
    int rfd, wfd;
    unsigned char *out;
    size_t out_start, out_end, out_cap;
    struct backmux_screen *scr;
    int row, col, rows, cols; /* where its program is drawn, on its window */
    bool ended;
    char held[96];            /* opening bytes that may be a refusal */
    size_t held_len;
    bool heard;
    int brow;                 /* its name bar's row: the line above it, or its own first row at the top */
    int64_t detach_ms;        /* the detach keys went to its broker then (0 never): its closing is the detach */
    int box_col, box_w;       /* the name box in that bar, as last drawn (a click there renames) */
    /* what it runs, for its name bar and chat: its record's pid, the
     * harness it is (agents.c) or its program's name, and its load */
    pid_t pid;
    char agent[AGENT_NAME_MAX];
    char program[64];
    uint64_t cpu_prev;
    int64_t cpu_at;
    int cpu_pct;  /* -1 not known */
    uint64_t rss; /* bytes, 0 not known */
    bool visible; /* on screen in the current view */
    int order;    /* its place in the base's reading order (a stable sort by name) */
    int saved;    /* its home in the layout last saved or loaded, -1 none: where it goes back to */
};

/* FL_PROCS: the process launcher - running terminals to attach as panes,
 * consoles that scroll to open in a viewer pane, ended processes to start
 * again. FL_JUMP: the panes by name. */
enum floater { FL_NONE, FL_PROCS, FL_JUMP, FL_LAYOUTS, FL_MANAGER };
#define MUX_LAYOUT_MAX 32 /* layouts listed in the panel */
enum pick_cat { PK_TTY, PK_SCROLL, PK_ENDED, PK_CATS };

/* A mode keeps the keyboard until Esc or Enter, so moving around takes no
 * prefix before every press. ? in a mode shows that mode's keys. Navigate
 * mode is entered by the prefix then an arrow: its arrows go from pane to
 * pane, and after Space they move the active pane instead (m->moving). Why
 * one mode for both: they are the same arrows, and the mode is the prefix
 * form of Alt-arrows and Ctrl-Alt-arrows for terminals that do not send
 * those (docs/workspace-design.md, section 4). */
enum mode { MODE_NONE, MODE_NAV, MODE_TAB, MODE_RESIZE };

/* Profile name prompt in the active pane's footer: Enter confirms, Esc cancels. */
enum prompt { PROMPT_NONE, PROMPT_RENAME, PROMPT_SAVE };

struct pick {
    char id[ID_STR_LEN];
    char name[ALIAS_MAX_LEN + 1];
    char sock[BACKMUX_PATH_MAX];
    char program[256];
    char args[512];
    char working[BACKMUX_PATH_MAX];
    char started[64];
    char agent[AGENT_NAME_MAX];
    bool tty, pipe, shell; /* how it ran: on a PTY, on pipes (-i), a backmux shell */
    int exit_code;         /* ended: how, -1 not known */
    bool lost;             /* from an earlier boot with no exit recorded: a restart took it */
};

/* A clickable stretch of the bar, as last drawn. */
enum bar_act { BA_NONE, BA_TTY, BA_SCROLL, BA_ENDED, BA_CHAT, BA_INFO, BA_WINDOW, BA_ZOOM, BA_LOCK, BA_HELP,
               BA_SORT, BA_SPREAD, BA_QUADRANTS, BA_LAYOUT, BA_SLIDE, BA_NAV, BA_DIR };
struct bar_hit {
    int x0, x1;
    enum bar_act act;
    int arg;
};

struct mux_copy_point {
    uint64_t line, glyph;
};

struct mux_copy_buffer {
    char *data;
    size_t len, cap;
};

struct mux {
    struct mux_manager *manager;
    struct mux_export_job *export_job;
    const struct backmux_store *store;
    char me[ALIAS_MAX_LEN + 1];
    /* The base layout: where panes really are, the pane whose home is the
     * place (x, y) at base[y * MUX_MAP + x]. Only attach, split, swap, move
     * and a pane leaving change it (mux_shape.c). shown is the base through
     * the view. */
    struct pane *base[MUX_SLOTS];
    struct pane *shown[MUX_SLOTS];
    bool sort;             /* the view: by name (prefix a) */
    enum arrangement arr;  /* base, Spread (prefix w), or Quadrants (prefix q) */
    bool layout_dirty;     /* the screen differs from the slot: what backmux will open with next time */
    char layout_result[4096];
    bool layout_partial;
    char layout_name[ALIAS_MAX_LEN + 1]; /* the layout last loaded or saved, "" none */
    /* the Layouts panel (mux_layouts.c) */
    char lay_names[MUX_LAYOUT_MAX][ALIAS_MAX_LEN + 1];
    char lay_default[ALIAS_MAX_LEN + 1];
    int nlay, lay_sel;
    bool lay_naming; /* typing a name for "save as" (into in) */
    struct pane *active;   /* the pane keys go to */
    struct mux_play *play; /* a pane showing its recording (mux_play.c); NULL when every pane is live */
    struct mux_copy_buffer clipboard;
    struct { struct pane *pane; int row, col, end_row, end_col; } copying;
    struct mux_scroll *scroll; /* a pane showing its scrollback (mux_scroll.c); NULL when none is */
    struct pane *prev;     /* the pane that was active before a zone step onto empty ground: coming back selects it */
    /* the pane being moved a place at a time, and the pane it last pushed
     * off its saved home: that one goes back when the mover moves on */
    struct pane *mover, *displaced;
    struct pane *full;     /* the pane toggled full screen, NULL none */
    /* the view's top-left place on the map (0..MUX_VIEW_MAX each): even =
     * on a window, odd = between two */
    int vx, vy;
    bool roam; /* a zone step landed on an empty view: nothing pulls it back to a pane */
    /* the screen as laid out last: the pane owning each quarter (top-left,
     * top-right, bottom-left, bottom-right) and where the lines are */
    struct pane *cell[4];
    int gx, gyl, gyr;
    /* the slide (mux_slide.c): the frame before the view moved, the one
     * after, how far it moved (quadrants) and since when */
    struct backmux_snapshot slide_from, slide_to;
    bool slide_pending; /* the frame after is still to be composed */
    int slide_dx, slide_dy;
    int64_t slide_start;
    /* a pane moved while the view stayed: it glides from where it was */
    struct pane *glide;
    int glide_row, glide_col;
    enum mode mode;
    bool moving; /* Navigate mode: the arrows move the active pane (Space switches) */
    bool help;   /* keyboard help for the active mode or prefix commands */
    enum prompt prompt;
    struct pane *prompt_pane;
    char in[ALIAS_MAX_LEN + 1];
    size_t in_len;
    /* where the screen's two lines are, in percent, 0 the middle: the line
     * between left and right and the line between top and bottom (resize
     * mode moves them). Why the screen's and not a window's: a pane can lie
     * across windows, so no window owns a line. */
    int colpct, rowpct;
    int64_t fifo_probe_at; /* the next read of FIFO panes poll said nothing of */
    bool assumed;          /* the frame on the terminal was assumed (inline) */
    struct compositor *comp;
    int trows, tcols;
    bool dirty;
    int64_t now;
    bool lead;
    /* the keys in force (--detach-keys, else Ctrl-Space then q): plain attach
     * and the compositor read the same ones, so a prefix given there is the
     * prefix here too */
    unsigned char prefix, detach_key;
    int64_t window_note_until;
    int64_t names_until;
    bool advertise; /* the panes changed: rewrite chat/mux.<pid> for backmux swap */
    /* the launcher's list, as last drawn (a click picks a row, or a category) */
    int pick_x, pick_w, pick_top, pick_first, pick_rows, pick_tabs_row;
    int pick_tab_x[PK_CATS + 1];
    /* the floating window that is not chat */
    enum floater fl;
    enum pick_cat pick_cat;
    struct pick picks[MUX_PICK_MAX];
    int npicks, pick_sel;
    /* backmux shell: the compositor from the start, for good (never handed
     * back to plain attach), with the bar and chat */
    bool resident;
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
    /* The user's chat window, floating over the panes. */
    struct chat *chat;
    bool chat_loaded; /* the conversation log is replayed into it */
    off_t inbox_off;
    int64_t next_look;
    /* input not yet whole: an escape sequence split across reads */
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
extern bool g_slide; /* the view slides when it moves (config slide; the bar's Slide) */
/* The way a pane grows when it cannot have all four quadrants: taller (V on
 * the bar, the default) or wider (H). Why a setting: when a pane can grow
 * only one way, both ways are valid, and which reads better depends on the
 * screen and the work, so the person chooses once and every pane follows. */
extern bool g_wide;
extern char g_locked[MUX_MAX_PANES][ID_STR_LEN];

/* ---- drawing ----------------------------------------------------------- */

/* Plain gray, not dim: a dim line all but disappears on many terminals.
 * The stretch beside the focused pane is green, to say where keys go. */
static const struct comp_style ST_SEP = {0, 244, -1};
static const struct comp_style ST_SEP_FOCUS = {BACKMUX_ATTR_BOLD, 2, -1};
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
/* name bars: the line, the boxed name (green when focused), flags, stats */
static const struct comp_style ST_NB_LINE = {0, 240, -1};
static const struct comp_style ST_NB_NAME = {BACKMUX_ATTR_BOLD, 252, 237};
static const struct comp_style ST_NB_NAME_F = {BACKMUX_ATTR_BOLD, 231, 22};
static const struct comp_style ST_NB_EDIT = {BACKMUX_ATTR_UNDERLINE, 231, 24};
static const struct comp_style ST_NB_FRESH = {BACKMUX_ATTR_BOLD, 16, 152};
static const struct comp_style ST_NB_LETTER = {0, 250, 238};
static const struct comp_style ST_NB_FLAG = {BACKMUX_ATTR_BOLD, 16, 179};
static const struct comp_style ST_NB_STAT = {0, 245, -1};
static const struct comp_style ST_NB_AGENT = {0, 179, -1};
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

/* Playback (mux_play.c): the active pane shows its own recording. enter is
 * the prefix then `,`. key is offered every key while a pane plays and says
 * whether it took it. tick moves the playhead by the time that passed. blit
 * draws the pane from its recording, false when the pane is live. */
struct mux_play;
void mux_play_enter(struct mux *m);
void mux_play_leave(struct mux *m);
bool mux_play_mouse(struct mux *m, int b, int row, int col, bool release);
bool mux_play_key(struct mux *m, const unsigned char *k, size_t n);
void mux_play_tick(struct mux *m);
bool mux_play_blit(struct mux *m, const struct pane *p);
bool mux_play_on(const struct mux *m, const struct pane *p);
void mux_play_cursor(const struct mux *m, const struct pane *p, struct comp_want *want);
bool mux_play_moving(const struct mux *m);
/* A pane's recording (mux_th.c): opened read-only (*fd is the file, kept by
 * the caller while the reader lives), and libth's screen as a frame to blit
 * (out->cells is replaced). */
struct mux_history_pending { off_t size; uint64_t committed_end; int64_t deadline; };
th_reader *mux_th_open(const struct mux *m, struct pane *p, int *fd,
                       struct mux_history_pending *pending);
bool mux_th_waiting(struct mux_history_pending *pending, int fd, th_reader *r, int64_t now);
/* The scrollback (mux_scroll.c): the active pane's text, reflowed to the
 * pane, scrolled by the prefix then PgUp, Shift-PgUp, or the wheel. key and
 * wheel say whether they took the input; due is how long until its bar
 * hides, -1 when nothing is waiting, and drops the scrollback of a closed
 * pane. */
struct mux_scroll;
void mux_scroll_enter(struct mux *m, int rows_up);
void mux_scroll_leave(struct mux *m);
bool mux_scroll_mouse(struct mux *m, int b, int row, int col, bool release);
bool mux_copy_before(struct mux_copy_point a, struct mux_copy_point b);
bool mux_copy_selection(struct mux *m, th_reader *reader, struct mux_copy_point a, struct mux_copy_point b);
bool mux_copy_mouse(struct mux *m, struct pane *p, int b, int row, int col, bool release);
void mux_copy_highlight(const struct mux *m, const struct pane *p, struct backmux_snapshot *snap);
void mux_paste(struct mux *m);
bool mux_scroll_key(struct mux *m, const unsigned char *k, size_t n);
bool mux_scroll_wheel(struct mux *m, struct pane *p, bool up);
bool mux_scroll_blit(struct mux *m, const struct pane *p);
bool mux_scroll_on(const struct mux *m, const struct pane *p);
int64_t mux_scroll_due(struct mux *m);
int mux_pane_frame(struct pane *p, unsigned char type, const void *payload, uint16_t len);
bool mux_pane_writing(const struct pane *p);
void mux_pane_flush(struct pane *p);
int mux_pane_send(struct pane *p, const void *bytes, size_t n);
void mux_pane_resize(struct pane *p, int rows, int cols);
void mux_pane_free(struct pane *p);
void mux_pane_forget(struct mux *m, struct pane *p);
struct pane *mux_pane_open(const char *id, const char *name, const char *sock, int rows, int cols, const char **why);
void mux_pane_identify(struct mux *m, struct pane *p);
void mux_pane_load(struct pane *p, int64_t now);
int mux_run_self(char *const args[], char *err, size_t en, char *out, size_t on);
int mux_run_self_in(const char *cwd, char *const args[], char *err, size_t en, char *out, size_t on);
int mux_run_self_input(const char *cwd, int input, char *const args[], char *err, size_t en, char *out, size_t on);
/* mux_shape.c */
void mux_pane_rect(struct pane *const *g, int x, int y, int *w, int *h);
struct pane *mux_place_owner(struct pane *const *g, int x, int y);
int mux_slot_rank(int s);
int mux_rank_slot(int r);
void mux_place_address(int s, char out[4]);
int mux_window_count(const struct mux *m, int w);
int mux_base_slot(const struct mux *m, const struct pane *p);
int mux_shown_slot(const struct mux *m, const struct pane *p);
void mux_position_label(const struct mux *m, const struct pane *p, char out[4]);
int mux_parse_position(const struct mux *m, const char *w);
bool mux_base_add(struct mux *m, struct pane *p);
void mux_base_remove(struct mux *m, struct pane *p);
const char *mux_base_send(struct mux *m, struct pane *p, int to);
const char *mux_base_step(struct mux *m, struct pane *p, int dx, int dy);
bool mux_can_split(const struct mux *m, char dir);
bool mux_base_split(struct mux *m, struct pane *np, char dir);
const char *mux_base_to_window(struct mux *m, struct pane *p, int w);
void mux_view_compute(struct mux *m);
int mux_pane_total(const struct mux *m);
/* mux_layout.c */
int mux_view_window(const struct mux *m);
int mux_view_zone(const struct mux *m);
bool mux_view_aligned(const struct mux *m);
int mux_window_key(int w);
void mux_go_alt(struct mux *m);
bool mux_decorated(const struct mux *m);
bool mux_bar_on(const struct mux *m);
bool mux_info_on(const struct mux *m);
void mux_relayout(struct mux *m);
void mux_set_focus(struct mux *m, struct pane *p);
void mux_align(struct mux *m, int w);
void mux_view_show(struct mux *m, int slot);
void mux_settle(struct mux *m);
void mux_focus_in_view(struct mux *m);
int mux_add_pane(struct mux *m, struct pane *p);
struct pane *mux_pane_at(const struct mux *m, int row, int col);
struct pane *mux_neighbor(const struct mux *m, char dir);
bool mux_shift(struct mux *m, char dir);
bool mux_zone_step(struct mux *m, char dir);
bool mux_move_pane(struct mux *m, char dir, bool zone);
int mux_window_step(const struct mux *m, int w, int step);
void mux_cycle(struct mux *m, int step);
bool mux_resize_toward(struct mux *m, char dir, bool grow);
/* mux_find.c */
struct pane *mux_find(const struct mux *m, const char *word, int *slot, const char **why);
/* mux_slide.c */
/* mux_layouts.c */
bool mux_layout_save(struct mux *m, const char *name, const char **why);
bool mux_slot_save(struct mux *m, const char **why);
bool mux_slot_load(struct mux *m, struct pane *keep, const char **why);
void mux_manager_open(struct mux *m);
bool mux_manager_open_player(struct mux *m, const char *path, uint64_t run);
void mux_manager_close(struct mux *m);
bool mux_manager_moving(const struct mux *m);
void mux_manager_draw(struct mux *m, struct comp_want *want);
void mux_manager_key(struct mux *m, const unsigned char *key, size_t len);
void mux_manager_mouse(struct mux *m, int b, int col, int row, bool release);
bool mux_layout_load(struct mux *m, const char *name, struct pane *keep, const char **why);
void mux_layouts_open(struct mux *m);
void mux_draw_layouts(struct mux *m);
void mux_layouts_key(struct mux *m, const unsigned char *k, size_t n);
void mux_serve_requests(struct mux *m);
void mux_slide_begin(struct mux *m, int nx, int ny);
void mux_glide_begin(struct mux *m, struct pane *p);
bool mux_slide_frame(struct mux *m, struct comp_want *want);
bool mux_sliding(const struct mux *m);
void mux_slide_stop(struct mux *m);
/* mux_procs.c */
void mux_load_picks(struct mux *m);
void mux_refresh_stats(struct mux *m);
void mux_draw_procs(struct mux *m);
void mux_launch_pick(struct mux *m, const struct pick *p);
void mux_new_terminal(struct mux *m, char split);
struct pane *mux_open_id(struct mux *m, const char *id, const char *fallback_name);
bool mux_start_again(struct mux *m, const char *id, const char *name, bool tty, bool pipe);
struct pane *mux_layout_launch(struct mux *m, const char *recipe, const char **why);
struct pane *mux_layout_open_session(struct mux *m, const struct backmux_run_record *record, const char *name,
                                    int slot, int *relocated, int *relaunched, int *attached, const char **why);
/* mux_chat.c */
bool mux_write_small(const char *path, const char *text, size_t len); /* false: not written */
size_t mux_read_small(const char *path, char *out, size_t cap);
void mux_on_sent(void *app, const char *label, const char *text, size_t len);
void mux_chat_look(struct mux *m);
void mux_chat_to_app(void *app, const unsigned char *bytes, size_t n);
void mux_chat_pointer(void *app, int b, int x, int y, bool release);
void mux_chat_key_pressed(struct mux *m);
void mux_advertise(struct mux *m);
/* mux_draw.c */
int mux_put(struct mux *m, int row, int col, int max, const char *text, const struct comp_style *st);
int mux_text_cols(const char *s);
void mux_draw_frame(struct mux *m, int y, int x, int h, int w, const char *title, const char *hint);
void mux_key_label(unsigned char k, char out[16]);
void mux_human_bytes(uint64_t b, char *out, size_t n);
void mux_render(struct mux *m);
void mux_compose_panes(struct mux *m, struct comp_want *want);
void mux_finish_frame(struct mux *m, struct comp_want *want);
/* mux_help.c */
void mux_draw_help(struct mux *m);
/* mux_bar.c */
void mux_draw_bar(struct mux *m);
void mux_bar_click(struct mux *m, enum bar_act act, int arg);
/* mux_keys.c */
void mux_prompt_open(struct mux *m, enum prompt kind);
void mux_prompt_key(struct mux *m, const unsigned char *k, size_t n);
char mux_arrow_of(const unsigned char *k, size_t n, int *mod, bool letters);
void mux_mode_key(struct mux *m, const unsigned char *k, size_t n);
void mux_floater_key(struct mux *m, const unsigned char *seq, size_t n);
void mux_open_floater(struct mux *m, enum floater f);
void mux_toggle_quadrants(struct mux *m);
int mux_command(struct mux *m, unsigned char key);
/* mux_input.c */
void mux_handle_mouse(struct mux *m, int b, int x, int y, bool release);
void mux_to_pane(struct mux *m, const unsigned char *b, size_t n);
int mux_handle_input(struct mux *m, const unsigned char *buf, size_t n);
/* mux.c */

#endif
