/* Private interface for the chat window and its input, picker, rendering and delivery adapters. */
#ifndef BACKMUX_CONSOLE_CHAT_IMPL_H
#define BACKMUX_CONSOLE_CHAT_IMPL_H

#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/app.h"
#include "backmux/store.h"
#include "backmux/screen.h"
#include "backmux/core.h"
#include "backmux/console.h"
#include "backmux/console_internal.h"
#include "backmux/platform.h"
#include "overlay.h"
#include "chat_send.h"

#define CHAT_MAX_THREADS 88
#define CHAT_MAX_MSGS 300 /* per conversation; the oldest fall off */
#define CHAT_MAX_INPUT (64 * 1024)
#define CHAT_MAX_INBOUND (256 * 1024)
#define CHAT_MIN_W 28
#define CHAT_MIN_H 6
#define CHAT_INPUT_ROWS 3
#define CHAT_ESC_MS 40        /* an Esc with nothing after it is the Esc key */
#define CHAT_NOTICE_MS 5000
#define CHAT_SEND_LIMIT_MS 90000
#define CHAT_PICK_REFRESH_MS 1000
#define CHAT_MOUSE_TAIL_MS 300 /* reports still in flight after reporting is turned off */
#define CHAT_MAX_PICK 64
/* A conversation's key (the process's id) and its title. Keep CHAT_LABEL_LEN >= 160
 * so full 129-byte linked name@machine labels (64 + '@' + 64) never truncate. */
#define CHAT_KEY_LEN BACKMUX_AT_MACHINE_MAX
#define CHAT_LABEL_LEN (BACKMUX_AT_MACHINE_MAX + 32)

/* TH_OPERATOR: an agent outside any process; its replies go to its inbox under
 * that name (store/inbox.c), not to a broker. */
enum thread_kind { TH_CALL, TH_OPERATOR, TH_OUTSIDE, TH_GROUP };
enum msg_state { MSG_IN, MSG_SENDING, MSG_QUEUED, MSG_SENT, MSG_FAILED };

struct chat_msg {
    enum msg_state state;
    time_t at;
    char *text;
    size_t len;
    uint32_t serial;
    bool with_assist; /* sent with the Assist request (the box ticked) */
    struct chat_msg *results;
    size_t nresults;
    union { char recipient[CHAT_KEY_LEN], sender[CHAT_KEY_LEN]; };
    char note[128]; /* why it failed */
    int wrap_width; /* text_lines is for this width; 0 = not counted yet */
    int text_lines;
};

struct chat_thread {
    enum thread_kind kind;
    char key[CHAT_KEY_LEN];
    char label[CHAT_LABEL_LEN];
    struct bm_audience *group;
    char *draft;
    size_t draft_len, draft_cur, draft_cap;
    bool draft_assist;
    struct chat_msg *msgs;
    int count, cap;
    int unread;
    int scroll; /* lines up from the newest */
    char agent[AGENT_NAME_MAX]; /* the harness it runs (claude, codex), "" if not known */
    int64_t active_ms;
};

struct pick_entry {
    enum thread_kind kind;
    char key[CHAT_KEY_LEN];
    char label[CHAT_LABEL_LEN];
    bool running;
    int unread;
    char agent[AGENT_NAME_MAX];
};

struct outbound {
    pid_t pid; /* 0 = free slot */
    int fd;    /* -1 once the result is in */
    struct chat_thread *thread;
    uint32_t serial;
    size_t member;
    char result[CHAT_SEND_RESULT_MAX];
    size_t len;
    int64_t started_ms;
};

enum grab { GRAB_NONE, GRAB_APP, GRAB_MOVE, GRAB_RESIZE, GRAB_PIN, GRAB_SHELVE, GRAB_CLOSE, GRAB_HELD };

struct chat {
    struct chat_host host;
    /* This process's name, as agents see it and reply to it: the label on your
     * own messages. Looked up when the window opens (the record is written
     * after the broker starts, and a rename changes it). */
    char self[CHAT_LABEL_LEN];
    struct compositor *comp;
    char *out_buf;
    size_t out_cap;
    bool attached;
    int trows, tcols; /* the attached terminal */

    bool visible, focused, placed, can_quick_focus;
    int ux, uy, uw, uh; /* the window where the person put it, in terminal cells */
    int x, y, w, h;     /* ... and as it fits on the terminal right now */
    /* Stepped aside (chat_window.c): drawn where the person did not put it,
     * off the pane they clicked; ux..uh stay theirs, for coming back. */
    bool aside;
    int ax, ay, aw, ah; /* where it stepped aside to */
    int fx, fy, fw, fh; /* where the move under way started */
    bool moving;
    int64_t move_start;

    struct chat_thread *threads[CHAT_MAX_THREADS];
    int nthreads;
    struct chat_thread *current;
    struct chat_thread *previous;
    struct chat_thread *removing; /* Group awaiting confirmation, independent of the row order. */
    struct bm_audience *selection;
    unsigned group_id;
    bool searching, naming, pick_assist;
    char channel[ALIAS_MAX_LEN + 1];

    char *input; /* the message being written, UTF-8 */
    size_t in_len, in_cap, in_cur;
    bool assist; /* the Assist box: the next message asks for help with the app on screen */

    bool picking; /* recipient picker is open */
    char filter[ALIAS_MAX_LEN + 1];
    size_t filter_len;
    int pick_sel;
    struct pick_entry picks[CHAT_MAX_PICK + CHAT_MAX_THREADS];
    int npicks;
    int pick_rows;
    int pick_first; /* the first entry the last frame listed */
    int64_t picks_ms;
    int64_t prune_ms; /* when ended conversations were last dropped */

    enum grab grab;
    int grab_dx, grab_dy;

    unsigned char pend[64]; /* an escape sequence or character still arriving */
    size_t pend_len;
    int64_t pend_ms;
    bool pasting;
    bool lead_pending; /* the lead key was pressed; the next key says what it meant */
    bool want_detach;
    int64_t input_ms;
    bool mouse_on; /* the terminal was asked to report the mouse */
    int64_t mouse_off_ms;

    char notice[160]; /* a line in the window: why something did not happen, or a tip */
    bool notice_tip;
    int64_t notice_until_ms;

    struct outbound out[CHAT_MAX_OUTBOUND];
    uint32_t serial;

    bool dirty, screen_dirty;
    void (*on_sent)(void *app, const char *label, const char *text, size_t len);
    char screen_name[ALIAS_MAX_LEN + 1]; /* the process Assist asks about (hosted: the app pane last in focus) */
    int cur_row, cur_col; /* where the chat's own cursor was last drawn */
    int badge_col;        /* the corner badge's first column, -1 = none shown */
    int body_rows;        /* of the last frame, for paging */
    int64_t now;
    struct bm_float_mgr *float_mgr;
    struct bm_chat_cache *cache;
    struct bm_chat_history *hist;
    void (*on_hist_ready)(void *app);
};

/* chat_window.c */
void chat_refit(struct chat *c);
void chat_place(struct chat *c);
void chat_move_step(struct chat *c, int64_t now);
void chat_stop_aside(struct chat *c);

struct layout {
    int body_top, body_rows;
    int rule;   /* -1 = no room */
    int input_top, input_rows;
    int footer; /* -1 = no room */
};

struct input_view {
    size_t starts[512];
    int lines;
    int cur_line, cur_col;
};

/* chat.c */
void chat_set_notice(struct chat *c, const char *fmt, ...);
void chat_key_name(unsigned char key, char out[12]);
void chat_keys(const struct chat *c, char out[24]);
int chat_total_unread(const struct chat *c, const struct chat_thread *except);
void chat_free_thread(struct chat_thread *t);
bool chat_thread_busy(const struct chat *c, const struct chat_thread *t);
struct chat_thread *chat_get_thread(struct chat *c, enum thread_kind kind, const char *key, const char *label);
struct chat_msg *chat_add_msg(struct chat_thread *t, enum msg_state state, const char *text, size_t len);
bool chat_inside(const struct chat *c, int row, int col);
void chat_hide(struct chat *c);
void chat_set_focus(struct chat *c, bool chat);
void chat_open_chat(struct chat *c);
void chat_key(struct chat *c);

/* chat_picker.c */
void chat_cache_sync(struct chat *c);
int chat_extra_poll_fds(const struct chat *c, struct pollfd *pfds, int max);
void chat_extra_poll_done(struct chat *c, const struct pollfd *pfds, int n);
void chat_refresh_picks(struct chat *c);
void chat_prune_threads(struct chat *c);
const struct pick_entry *chat_pick_at(const struct chat *c, int n);
int chat_pick_count(const struct chat *c);
void chat_show_thread(struct chat *c, struct chat_thread *t);
void chat_start_picking(struct chat *c);
void chat_pick_toggle(struct chat *c, bool copy);
void chat_pick_confirm(struct chat *c);
void chat_pick_remove(struct chat *c);

/* chat_delivery.c */
void chat_self_label(const struct chat *c, char *out, size_t n);
void chat_send_message(struct chat *c);
void chat_reap_sends(struct chat *c);

/* chat_input.c */
void chat_input_insert(struct chat *c, const char *s, size_t n);
void chat_pending_expired(struct chat *c);

/* chat_draw.c */
int chat_msg_lines(struct chat_msg *m, int width);
void chat_layout(const struct chat *c, int input_lines, struct layout *L);
void chat_view_input(const struct chat *c, int width, struct input_view *v);
void chat_draw_window(struct chat *c);
void chat_draw_badge(struct chat *c);

#endif
