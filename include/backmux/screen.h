#pragma once
#ifndef BACKMUX_SCREEN_H
#define BACKMUX_SCREEN_H

#include "backmux/config.h"

/* The screen layer: a headless terminal (vendored libvterm) that a PTY process's
 * broker feeds every output byte into, plus the snapshot format every viewer
 * of that screen reads. Depends on core only.
 *
 * A snapshot is plain data: grid size, cursor, terminal modes, and one cell
 * per column with its characters, resolved 24-bit colors, and attributes. It
 * serializes to a small self-describing binary blob ("HSNAP3") that travels
 * over the console socket and is written beside the log when the process ends. */

/* The most characters a cell holds: its base character and up to 30 marks
 * after it (combining marks, variation selectors, joiners), as many as the
 * Unicode Stream-Safe Text Format (UAX #15) allows in a row. Further marks
 * are dropped. A cell's text in UTF-8 takes at most BACKMUX_CELL_UTF8 bytes. */
#define BACKMUX_CELL_MAX_CHARS 31
#define BACKMUX_CELL_UTF8 (4 * BACKMUX_CELL_MAX_CHARS)

#define BACKMUX_ATTR_BOLD 0x01u
#define BACKMUX_ATTR_ITALIC 0x02u
#define BACKMUX_ATTR_UNDERLINE 0x04u
#define BACKMUX_ATTR_REVERSE 0x08u
#define BACKMUX_ATTR_STRIKE 0x10u
#define BACKMUX_ATTR_BLINK 0x20u
#define BACKMUX_ATTR_CONCEAL 0x40u
#define BACKMUX_ATTR_DIM 0x80u /* SGR 2 faint */

#define BACKMUX_CELL_FG_DEFAULT 0x01u
#define BACKMUX_CELL_BG_DEFAULT 0x02u
/* The color was chosen from the 256-color palette (its index is in fg_idx /
 * bg_idx). A display that repaints the cell on a person's terminal uses the
 * index, and so that terminal's own palette. */
#define BACKMUX_CELL_FG_INDEXED 0x04u
#define BACKMUX_CELL_BG_INDEXED 0x08u
/* Row col 0: this row soft-wrapped from the row above (live snapshots only). */
#define BACKMUX_CELL_WRAPPED 0x10u

struct backmux_cell {
    uint32_t ch;                  /* the base character; 0: blank */
    uint32_t marks;               /* the characters after it: 0, or an id for backmux_marks() */
    uint8_t width;                /* 1, 2 (wide), or 0 (right half of a wide char) */
    uint8_t attrs;                /* BACKMUX_ATTR_* */
    uint8_t flags;                /* BACKMUX_CELL_* */
    uint8_t fg[3], bg[3];         /* resolved RGB, reverse NOT applied */
    uint8_t fg_idx, bg_idx;       /* palette index, with BACKMUX_CELL_*_INDEXED */
    uint16_t link;                /* an OSC 8 link's id, 0 none: backmux_screen_link */
};

/* The characters a cell holds after its base character, ended by 0; none
 * for 0. A process stores each distinct sequence once, in a side table
 * (src/screen/marks.c), so a cell without marks carries no room for them.
 * The table keeps about four million characters of distinct sequences;
 * past that, new sequences are dropped. */
const uint32_t *backmux_marks(uint32_t id);
/* The id of n characters (n may be 0), the same id for the same characters. */
uint32_t backmux_marks_of(const uint32_t *chars, size_t n);
/* The id of `id`'s characters with `cp` after them: how a mark joins a cell. */
uint32_t backmux_marks_add(uint32_t id, uint32_t cp);
/* A cell's characters in UTF-8, base first, into `buf` of BACKMUX_CELL_UTF8
 * bytes; returns how many bytes. A blank cell writes none. */
size_t backmux_cell_utf8(const struct backmux_cell *c, char *buf);

enum backmux_mouse_mode { BACKMUX_MOUSE_NONE = 0, BACKMUX_MOUSE_CLICK, BACKMUX_MOUSE_DRAG, BACKMUX_MOUSE_MOVE };

struct backmux_screen_modes {
    bool cursor_visible;
    bool alt_screen;
    bool app_cursor_keys; /* DECCKM: arrows send ESC O x */
    bool app_keypad;      /* DECKPAM */
    bool bracketed_paste; /* mode 2004 */
    bool focus_report;    /* mode 1004 */
    uint8_t mouse;        /* enum backmux_mouse_mode */
    bool mouse_sgr;       /* mode 1006 */
};

/* Broker-side facts about the process that travel with a snapshot. */
struct backmux_screen_meta {
    uint64_t output_seq;  /* total PTY output bytes seen so far */
    uint32_t idle_ms;     /* milliseconds since the last output byte */
    bool running;
    bool has_exit_code;
    int32_t exit_code;
    bool has_mouse;       /* the last injected mouse event, for the reticle */
    uint16_t mouse_row, mouse_col;
    bool size_by_agent;   /* the current size was set by backmux resize */
};

/* Write an 8 by 16 bitmap for each half of a glyph into caller storage.
 * Bit 0 is the left pixel. The second bitmap is empty for narrow glyphs. */
void backmux_glyph_pixels(const struct backmux_cell *cell, uint8_t ink[2][16]);

struct backmux_snapshot {
    uint16_t rows, cols;
    uint16_t cursor_row, cursor_col;
    struct backmux_screen_modes modes;
    struct backmux_screen_meta meta;
    char title[256];
    struct backmux_cell *cells; /* rows * cols, row-major */
};

struct backmux_screen;

struct backmux_screen *backmux_screen_new(int rows, int cols);
void backmux_screen_free(struct backmux_screen *s);
void backmux_screen_feed(struct backmux_screen *s, const char *bytes, size_t n);
/* True while a primary clear or DEC Mode 2026 holds the published frame. */
bool backmux_screen_sync_active(const struct backmux_screen *s);
/* Milliseconds until publication, or -1 when idle. At the 200 ms deadline
 * release the held frame and return 0 once. now_ms uses CLOCK_MONOTONIC. */
int64_t backmux_screen_sync_due(struct backmux_screen *s, int64_t now_ms);
void backmux_screen_end_sync(struct backmux_screen *s);
uint64_t backmux_screen_pub_gen(const struct backmux_screen *s);
/* Called synchronously before leaving the alternate grid. The caller keeps
 * ctx valid until the callback is replaced or the screen is freed. */
void backmux_screen_before_alt_exit(struct backmux_screen *s, void (*callback)(void *), void *ctx);
void backmux_screen_resize(struct backmux_screen *s, int rows, int cols);
void backmux_screen_size(const struct backmux_screen *s, int *rows, int *cols);
/* The address of the OSC 8 link a cell carries (src/screen/links.c); NULL
 * for 0 or an id this screen does not know. */
const char *backmux_screen_link(const struct backmux_screen *s, unsigned id);
/* Whether the published row wraps from its predecessor. */
bool backmux_screen_row_continues(const struct backmux_screen *s, int row);
/* VT callbacks run in input order. pushline gets the top row of the primary
 * screen as it scrolls off. moverows reports vertical movement within
 * column bounds. publish may also run on a deadline or explicit release. */
struct backmux_screen_move {
    int rows, cols; /* the screen's size at this moment */
    bool alternate; /* the screen the rows moved on */
    int left, right; /* inclusive column bounds */
    int dest_top, src_top, count; /* count rows from src_top to dest_top */
    uint64_t wraps; /* bit i indicates that displaced row i wraps into the next row */
    const uint64_t *more_wraps; /* rows 64 and later, borrowed during moverows */
};
struct backmux_screen_change {
    int rows, cols; /* the screen's size at this moment */
    bool alternate; /* the screen written to */
    int row, col, count;
    const struct backmux_cell *cells;
};
struct backmux_screen_hooks {
    void (*cursor)(void *ctx, int row, int col, bool visible);
    void (*clear_history)(void *ctx); /* ED3 on primary */
    void (*pushline)(void *ctx, int cols, const struct backmux_cell *cells);
    /* True: the recorder took the move, so cells does not come for the
     * rows that moved, only for the rows that opened. False: cells comes
     * for both. */
    bool (*moverows)(void *ctx, const struct backmux_screen_move *move);
    /* Cells of one row changed: `count` cells from (row, col), as they are
     * now. It comes for each write as the write happens, so a recorder
     * sees the changes in the program's order. */
    void (*cells)(void *ctx, const struct backmux_screen_change *change);
    /* Synchronous after a held frame becomes visible. The screen owner
     * publishes any staged rows itself if no hooks are currently installed. */
    void (*publish)(void *ctx);
};
void backmux_screen_set_hooks(struct backmux_screen *s, const struct backmux_screen_hooks *hooks, void *ctx);
/* Cursor of the published snapshot, including the DEC 2026 latch. No cell copy.
 * On failure return false and leave the caller's outputs unchanged. */
bool backmux_screen_display_cursor(const struct backmux_screen *s, int *row, int *col, bool *visible);
/* Live parser position, even during a synchronized update. */
void backmux_screen_cursor(const struct backmux_screen *s, int *row, int *col);
void backmux_screen_palette(const struct backmux_screen *s, uint8_t fg[3], uint8_t bg[3], uint8_t palette[256][3]);
/* Modes of the published frame, including any outstanding hold. */
void backmux_screen_modes(const struct backmux_screen *s, struct backmux_screen_modes *out);

/* Bytes the terminal wants written to the PTY: replies to the program's
 * queries (cursor position, device attributes) and encoded input from the
 * send helpers below. Returns the count moved into buf. */
size_t backmux_screen_take_output(struct backmux_screen *s, char *buf, size_t cap);
/* Drop pending output (query replies a real attached terminal will answer). */
void backmux_screen_discard_output(struct backmux_screen *s);

/* Input encoding, honoring the program's current modes (application cursor
 * keys, bracketed paste, mouse protocol). The bytes land in the output buffer.
 * backmux_screen_send_key: a tmux-style key name such as "Enter", "Up", "F5",
 * "C-c", "M-x", "S-Tab", "C-Left"; returns -1 for an unknown name.
 * backmux_screen_send_mouse: action is "press", "release", "click" (press then
 * release), "move", "drag", "scroll-up" or "scroll-down"; button 1-3; row and
 * col zero-indexed. Returns 1 if the program has mouse reporting off (nothing
 * was encoded), 2 if the program's legacy encoding could not express the
 * position (clamped to cell 222), 0 on success, -1 on a bad action. */
int backmux_screen_send_key(struct backmux_screen *s, const char *name);
void backmux_screen_send_paste(struct backmux_screen *s, const char *text, size_t n);
int backmux_screen_send_mouse(struct backmux_screen *s, const char *action, int button, int row, int col);

/* One mouse event from a terminal a person is using, passed on to the
 * program: encoded in the program's own protocol, and only as far as its
 * mouse mode asks (a program with reporting off receives nothing). button is
 * 1-3; mods is BACKMUX_MOD_* bits; row and col are zero-indexed and clamped. */
enum backmux_mouse_event { BACKMUX_MOUSE_PRESS, BACKMUX_MOUSE_RELEASE, BACKMUX_MOUSE_MOTION, BACKMUX_MOUSE_WHEEL_UP, BACKMUX_MOUSE_WHEEL_DOWN };
#define BACKMUX_MOD_SHIFT 0x01
#define BACKMUX_MOD_ALT 0x02
#define BACKMUX_MOD_CTRL 0x04
void backmux_screen_mouse_event(struct backmux_screen *s, enum backmux_mouse_event ev, int button, int row, int col, int mods);

/* What a display mirroring this screen also needs: the window title, the
 * cursor style the program chose (a DECSCUSR number 1-6, or 0 if it never
 * chose one), and how many times it rang the bell since the last call. */
const char *backmux_screen_title(const struct backmux_screen *s);
int backmux_screen_cursor_style(const struct backmux_screen *s);
unsigned backmux_screen_take_bells(struct backmux_screen *s);
/* Latest OSC 52 clipboard text emitted by the program (*out is malloc'd). */
bool backmux_screen_take_clipboard(struct backmux_screen *s, char **out, size_t *len);
/* Columns a character takes on a terminal: 0 (combining), 1, or 2. */
int backmux_char_width(uint32_t cp);

/* Latest cache delta, borrowed until the next view/resize/free. A NULL
 * result or mismatched base generation requires a full source publication. */
struct backmux_row_damage { uint16_t first, end; };
const struct backmux_row_damage *backmux_screen_delta(const struct backmux_screen *s, uint64_t *base);
/* Translation within that incremental delta. Half-open screen rows, negative
 * up, positive down. Zero offset for ambiguous moves or no surviving rows. */
struct backmux_row_shift { int top, end, offset; };
struct backmux_row_shift backmux_screen_row_shift(const struct backmux_screen *s);
/* Borrow on the owning thread until the next mutation, view refresh or free.
 * The identity follows the screen across layout changes and never names a slot. */
uint64_t backmux_screen_surface_id(const struct backmux_screen *s);
const struct backmux_snapshot *backmux_screen_view(struct backmux_screen *s, uint64_t *id);
/* Snapshot the current screen (allocates cells; free with backmux_snapshot_free). */
int backmux_screen_snapshot(const struct backmux_screen *s, struct backmux_snapshot *out);
void backmux_snapshot_free(struct backmux_snapshot *snap);

/* HSNAP3 encoding (src/screen/snapshot_format.c). serialize allocates *out (free()); parse fills snap and
 * returns -1 (errno EINVAL) on a malformed or truncated blob. */
int backmux_snapshot_serialize(const struct backmux_snapshot *snap, unsigned char **out, size_t *out_len);
int backmux_snapshot_parse(const unsigned char *buf, size_t len, struct backmux_snapshot *snap);

/* The visible screen as plain UTF-8, one line per row (trailing blanks
 * trimmed; wide-character right halves skipped). With ruler, a two-line
 * column ruler is printed first and each row is prefixed with its number. */
/* Preserve every display column. Positions follow the last row when requested. */
int backmux_snapshot_write_grid(const struct backmux_snapshot *snap, FILE *f, bool positions);
int backmux_snapshot_write_text(const struct backmux_snapshot *snap, FILE *f, bool ruler);
/* Escape sequences that repaint a terminal of the same size to this screen:
 * clear, every cell with its colors and attributes, the program's input modes,
 * and the cursor. Appends to *buf (realloc'd); returns -1 on allocation failure. */
int backmux_snapshot_repaint(const struct backmux_snapshot *snap, char **buf, size_t *len, size_t *cap);
/* One row as it looked: text with colors and styles, trailing blanks
 * dropped, ending in a reset; no cursor movement. */
int backmux_snapshot_row_ansi(const struct backmux_snapshot *snap, int row, char **buf, size_t *len, size_t *cap);
/* One row's plain text into out (NUL-terminated, truncated to n). */
void backmux_snapshot_row_text(const struct backmux_snapshot *snap, int row, char *out, size_t n);
/* Join wrapped rows for screen conditions. The caller frees the returned text. */
char *backmux_snapshot_search_text(const struct backmux_snapshot *snap);

/* Default dark blue-grey terminal background shared by PNG/MP4 and HTML exports. */
#define BACKMUX_THEME_BG_R 0x16u
#define BACKMUX_THEME_BG_G 0x18u
#define BACKMUX_THEME_BG_B 0x1du

/* PNG rendering (src/screen/render.c). Cells are 8x16 pixels times scale,
 * drawn with an embedded GNU Unifont subset; box drawing, blocks, shades and
 * Braille are drawn procedurally. The ruler adds labeled column/row margins
 * with the cursor's column and row marked in red; the cursor ring circles the
 * cursor cell; the mouse marker shows the last injected mouse event; the
 * footer, one blank cell row below the viewport, spells out the cursor
 * position and grid size. */
struct backmux_render_options {
    bool ruler;        /* default true */
    bool cursor_ring;  /* default false */
    bool mouse_marker; /* default true (drawn only if a mouse event happened) */
    bool footer;       /* default true: "CURSOR: col C, row R   SIZE: COLSxROWS" */
    uint8_t cursor_shape; /* 0 block, 1 underline, 2 bar */
    int scale;         /* 1-4; 0 (default) = 2 up to 100 columns, else 1 */
};
void backmux_render_options_init(struct backmux_render_options *o);
int backmux_snapshot_write_png(const struct backmux_snapshot *snap, const struct backmux_render_options *o, FILE *f);
/* Render snap to a tight row-major RGB24 buffer (*rgb_out, freed by caller). */
int backmux_snapshot_render_rgb(const struct backmux_snapshot *snap, const struct backmux_render_options *o,
                                uint8_t **rgb_out, int *w_out, int *h_out);

/* UTF-8 encode one codepoint; returns bytes written (1-4), 0 if n too small. */
size_t backmux_utf8_encode(uint32_t cp, char *out, size_t n);

/* Box-drawing lines on a grid of w by h cells (src/screen/lines.c). Each
 * cell keeps a weight per arm - up, down, left, right - and is drawn as the
 * one piece with those arms, so lines join where they meet and a heavier
 * arm wins. cells holds w * h bytes, given by the caller. A line or box
 * may run past the grid: its cells there are skipped. */
enum { BACKMUX_LINE_NONE, BACKMUX_LINE_LIGHT, BACKMUX_LINE_HEAVY };     /* an arm's weight */
enum { BACKMUX_LINE_RIGHT = 1, BACKMUX_LINE_LEFT = 2, BACKMUX_LINE_DOWN = 4, BACKMUX_LINE_UP = 8 }; /* an arm */
struct backmux_lines {
    int w, h;
    uint8_t *cell;
};
void backmux_lines_init(struct backmux_lines *l, uint8_t *cells, int w, int h);
void backmux_lines_hline(struct backmux_lines *l, int y, int x0, int x1, int weight);
void backmux_lines_vline(struct backmux_lines *l, int x, int y0, int y1, int weight);
void backmux_lines_rect(struct backmux_lines *l, int x, int y, int w, int h, int weight); /* the outline of w by h cells */
/* Lay a box over the lines: in the w by h cells at (x, y), keep only the
 * arms that lead out of them. A box then drawn there joins the lines that
 * reach its edge and hides the rest. */
void backmux_lines_cut(struct backmux_lines *l, int x, int y, int w, int h);
int backmux_lines_arm(const struct backmux_lines *l, int x, int y, unsigned dir);
int backmux_lines_weight(const struct backmux_lines *l, int x, int y); /* its heaviest arm */
uint32_t backmux_lines_piece(const struct backmux_lines *l, int x, int y); /* 0 when it has no line */
uint32_t backmux_line_piece(int up, int down, int left, int right);       /* by arm weights; 0 for none */

#endif /* BACKMUX_SCREEN_H */
