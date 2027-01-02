#pragma once
#ifndef BACKMUX_CONSOLE_OVERLAY_H
#define BACKMUX_CONSOLE_OVERLAY_H

/* Display composition and chat, private to the console layer.
 *
 * Brokers maintain the authoritative program screens. The pane compositor
 * mirrors those screens and draws panes, footers, help, and chat over them.
 * Broker-hosted chat uses the same drawing primitives when enabled. Overlay
 * cells do not enter the program's screen model, output log, or input. */

#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/screen.h"

/* ---- compose.c: frames ---------------------------------------------------- */

struct compositor;

/* A cell's look in the overlay: 256-color palette indexes, -1 = the
 * terminal's default. */
struct comp_style {
    uint8_t attrs; /* BACKMUX_ATTR_* */
    int fg, bg;
};

/* What the attached terminal should be told besides its cells. */
struct comp_want {
    bool app_cursor_keys, app_keypad, bracketed_paste, focus_report;
    uint8_t mouse; /* enum backmux_mouse_mode; reports are always asked for in SGR form */
    bool cursor_visible;
    int cursor_row, cursor_col;
    int cursor_style; /* DECSCUSR number, 0 = the terminal's own */
    const char *title; /* NULL or "" = leave it */
    bool bell;
};

struct compositor *comp_new(void);
void comp_free(struct compositor *c);
/* The attached terminal's size; a change repaints everything. */
int comp_set_size(struct compositor *c, int rows, int cols);
void comp_size(const struct compositor *c, int *rows, int *cols);
void comp_set_sync_output(struct compositor *c, bool on);
bool comp_sync_output(const struct compositor *c);
/* The frame composed so far, copied out (free out->cells with free()). */
int comp_shown(const struct compositor *c, struct backmux_snapshot *out);
int comp_take_frame(const struct compositor *c, struct backmux_snapshot *out);
struct backmux_cell *comp_frame_cells(struct compositor *c);
/* Forget what the terminal shows and how it is set: the next frame clears
 * and repaints it and sends every mode (a terminal just attached). */
void comp_invalidate(struct compositor *c);
/* The terminal already shows base: the next frame paints only what differs. */
void comp_assume(struct compositor *c, const struct backmux_snapshot *base);
/* These cells may show something the compositor does not know of: the next
 * frame writes them. */
void comp_forget(struct compositor *c, int row, int col, int n);
/* Start a frame with the shell's screen as the base layer, clipped or padded
 * to the terminal. */
void comp_begin(struct compositor *c, const struct backmux_snapshot *base);
/* A pane: snap's top-left rows x cols drawn at (row, col), clipped. */
void comp_blit(struct compositor *c, const struct backmux_snapshot *snap, int row, int col, int rows, int cols);
/* Draw over the base. Cells outside the terminal are dropped; a wide
 * character cut in half by what is drawn over it becomes a blank. */
void comp_put(struct compositor *c, int row, int col, uint32_t cp, const struct comp_style *st);
void comp_fill(struct compositor *c, int row, int col, int n, const struct comp_style *st);
void comp_scroll_thumb(struct compositor *c, int row, int col);
void comp_restyle(struct compositor *c, int row, int col, int width, const struct comp_style *st, bool selected);
/* UTF-8 text clipped to max_cols; returns the columns it took. */
int comp_text(struct compositor *c, int row, int col, int max_cols, const char *text, size_t len,
              const struct comp_style *st);
/* One codepoint of UTF-8 (malformed bytes read as U+FFFD, one at a time);
 * returns the bytes it took. len must be at least 1. */
size_t comp_utf8_next(const char *s, size_t len, uint32_t *cp);
typedef int (*comp_writer)(void *, const void *, size_t);
void comp_set_overlay(struct compositor *c, bool overlay);
const bool *comp_chrome(const struct compositor *c);
void comp_clear_chrome_rect(struct compositor *c, int row, int col, int rows, int cols);
void comp_sanitize_title(const char *in, char *out, size_t n);
/* End the frame: append to *buf the bytes that take the terminal from what
 * it shows to this frame. -1 on allocation failure. */
int comp_flush(struct compositor *c, const struct comp_want *want, char **buf, size_t *len, size_t *cap);
int comp_write(struct compositor *c, const struct comp_want *want, int fd);

/* ---- chat.c: the chat window, its conversations, the terminal's input ----- */

struct chat;

/* What chat needs of the broker it lives in. */
struct chat_host {
    struct backmux_screen *screen;     /* the shell's screen */
    int master;                     /* the PTY: where the shell's input goes */
    const struct backmux_store *store; /* where this process and its peers are recorded */
    const char *run_id;             /* this process */
    /* The keys chat reads for itself, out of what the terminal sends: the
     * lead key, then the detach key or the chat key (0 = the defaults). */
    unsigned char lead, detach_key, key;
    /* Any program in user mode, not a shell: the hints name the program
     * ("backmux", "typing in the program") instead of the shell. */
    bool program;
    /* Hosted by the compositor (mux.c) instead of one process's broker: chat
     * belongs to the person, and floats over whatever panes are on screen.
     * person: their chat name - what they send goes out from it (as backmux
     * msg from outside any process does) and replies come to its inbox.
     * to_app: keys that are not chat's (the focused pane's). app_pointer: a
     * pointer report (SGR b;x;y, release) outside the window, for the
     * compositor to route. screen (above) is the focused pane's, for
     * Ctrl-S. */
    const char *person;
    void *app;
    void (*to_app)(void *app, const unsigned char *bytes, size_t n);
    void (*app_pointer)(void *app, int b, int x, int y, bool release);
};

#define CHAT_MAX_OUTBOUND 64

struct chat *chat_new(const struct chat_host *host);
void chat_free(struct chat *c);
/* A terminal attached (rows x cols as far as known) or went away. */
void chat_attached(struct chat *c, int rows, int cols, int64_t now);
void chat_detached(struct chat *c);
/* The attached terminal's window changed size. */
void chat_terminal_resized(struct chat *c, int rows, int cols);
/* Bytes typed (or reported) by the attached terminal: to the shell, or to
 * chat, by who has the keyboard and where the pointer is. */
void chat_input(struct chat *c, const unsigned char *buf, size_t n, int64_t now);
/* Did that input ask to detach (the lead key, then the detach key)? Reported
 * once: the broker lets go of the attach client, or of one nested in it. */
bool chat_take_detach(struct chat *c);
/* A message backmux msg delivered to this process: from the process sender_id
 * (label its name now), or, with sender_id NULL, from outside any process. */
void chat_inbound(struct chat *c, const char *sender_id, const char *label, bool operator, const char *text, size_t len);
/* Timers (a lone Esc, the corner hint, a send in flight) and the descriptors
 * of sends in flight. */
int64_t chat_due_in(const struct chat *c, int64_t now);
void chat_tick(struct chat *c, int64_t now);
int chat_poll_fds(const struct chat *c, struct pollfd *pfds, int max);
void chat_poll_done(struct chat *c, const struct pollfd *pfds, int n, int64_t now);
/* The shell's screen changed (output, or a resize of its PTY). */
void chat_screen_changed(struct chat *c);
bool chat_wants_frame(const struct chat *c);
/* Compose a frame for the attached terminal; bytes are appended to *buf. */
int chat_render(struct chat *c, int64_t now, void *context, comp_writer emit);

/* ---- hosted by the compositor ---------------------------------------------
 * The compositor composes the panes into comp, then chat draws its window
 * (or its corner badge) over them; want gets the cursor and modes chat
 * needs while it has the keyboard. */
void chat_draw(struct chat *c, struct compositor *comp, int64_t now, struct comp_want *want);
/* The terminal is ready for chat to draw on (rows x cols), with no tip. */
void chat_ready(struct chat *c, int rows, int cols, int64_t now);
/* The focused pane changed: its screen is what Ctrl-S sends. */
void chat_set_screen(struct chat *c, struct backmux_screen *screen, const char *name);
/* The chat key (the prefix then c): open chat, or hand the keyboard between
 * chat and the program. chat_open_on: open it on a process's conversation,
 * by its ID here or name@machine on a linked machine. */
void chat_toggle(struct chat *c);
void chat_open_on(struct chat *c, const char *call_id, const char *label);
void chat_put_away(struct chat *c);
/* The unsent message, for chat moving to another terminal (section 12,
 * rule 6 of docs/linked-workspaces.md): its length, with up to cap bytes
 * copied to text, and the process conversation it is in, as chat_open_on
 * takes it (call_id and label "" for another). set replaces it. */
size_t chat_draft(const struct chat *c, char *text, size_t cap, char *call_id, size_t idn, char *label, size_t ln);
void chat_set_draft(struct chat *c, const char *text, size_t len);
bool chat_visible(const struct chat *c);
void chat_set_can_quick_focus(struct chat *c, bool yes);
void chat_set_lead(struct chat *c, unsigned char lead);
struct bm_float_mgr;
void chat_set_float_mgr(struct chat *c, struct bm_float_mgr *mgr);
/* How many messages are unread, across every conversation. */
int chat_unread(const struct chat *c);
bool chat_on_screen(const struct chat *c, int64_t now);
/* The person moved to a process's pane: its conversation on show, if chat is
 * up, without taking the keyboard. */
void chat_show_call(struct chat *c, const char *call_id, const char *label);
/* What the compositor routes by: chat has the keyboard; (row, col) is over
 * the window; a drag that started on the window is under way. */
bool chat_has_keyboard(const struct chat *c);
bool chat_covers(const struct chat *c, int row, int col);
/* O(1) cached lookup of a process ID by sender name (event-driven cache). */
bool chat_lookup_call_id(struct chat *c, const char *name, char *id_out, size_t cap);
/* Attach the async chat history loader's wake pipe to chat_poll_fds. */
struct bm_chat_history;
void chat_bind_history(struct chat *c, struct bm_chat_history *hist, void (*on_ready)(void *app));
/* The window off the pane a click went to, and back (chat_window.c). */
void chat_rect(const struct chat *c, int *x, int *y, int *w, int *h);
void chat_start_place(const struct chat *c, int *x, int *y, int *w, int *h);
void chat_step_aside(struct chat *c, int x, int y, int w, int h, int64_t now);
void chat_come_back(struct chat *c, int64_t now);
bool chat_is_aside(const struct chat *c);
bool chat_moving(const struct chat *c);
bool chat_dragging(const struct chat *c);
/* A message sent from this chat, as it went out: for the conversation log. */
void chat_set_on_sent(struct chat *c, void (*fn)(void *app, const char *label, const char *text, size_t len));
/* History from the conversation log, as if it had just happened. */
void chat_replay(struct chat *c, bool mine, const char *key, const char *label, bool operator, time_t at,
                 const char *text, size_t len);

#endif /* BACKMUX_CONSOLE_OVERLAY_H */
