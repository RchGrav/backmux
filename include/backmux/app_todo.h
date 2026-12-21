#pragma once
/* Application boundary for the floating, movable, resizable Backmux Todo window.
 * Rust owns all tracker state, zero-polling DirWatcher descriptors, drafts,
 * and scratch buffers lent across each bm_todo_* call until the next call or
 * bm_todo_close. */
#include <poll.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

struct bm_todo;

struct bm_todo_bar {
    size_t attention_count;
    size_t proposal_count;
    size_t active_count;
    bool supervisor_active;
    bool open;
};

struct bm_todo_span {
    const char *text;
    size_t len;
    uint8_t role;
    uint16_t row;
};

struct bm_todo_frame {
    const char *title;
    const char *title_right;
    const struct bm_todo_span *spans;
    size_t span_count;
    int16_t cursor_row;
    int16_t cursor_col;
    bool cursor_visible;
};

enum {
    BM_TODO_NONE = 0,
    BM_TODO_REDRAW = 1,
    BM_TODO_CLOSE = 2,
    BM_TODO_NOTICE = 3,
    BM_TODO_GEOM = 4,
    BM_TODO_OPEN_WEB = 5
};

enum {
    BM_TODO_GEOM_NONE = 0,
    BM_TODO_GEOM_EXPAND_TOGGLE = 1,
    BM_TODO_GEOM_COMPACT_TOGGLE = 2,
    BM_TODO_GEOM_NUDGE = 3
};

struct bm_todo_outcome {
    int kind;
    int geom_op;
    int dx;
    int dy;
    int dw;
    int dh;
    const char *notice;
};

struct bm_todo *bm_todo_open(const char *store_base, const char *initial_cwd);
void bm_todo_close(struct bm_todo *todo);
size_t bm_todo_poll_fds(const struct bm_todo *todo, struct pollfd *fds, size_t cap);
bool bm_todo_on_ready(struct bm_todo *todo, int64_t now_ms);
int64_t bm_todo_due_ms(const struct bm_todo *todo);
struct bm_todo_bar bm_todo_bar(const struct bm_todo *todo);
size_t bm_todo_take_notice(struct bm_todo *todo, char *out, size_t cap);
bool bm_todo_is_compact(const struct bm_todo *todo);
bool bm_todo_is_expanded(const struct bm_todo *todo);
void bm_todo_set_compact(struct bm_todo *todo, bool compact);
void bm_todo_set_expanded(struct bm_todo *todo, bool expanded);
void bm_todo_toggle(struct bm_todo *todo, const char *active_cwd, const char *active_broker);
void bm_todo_open_review(struct bm_todo *todo, const char *active_cwd, const char *active_broker);
void bm_todo_hide(struct bm_todo *todo);
struct bm_todo_outcome bm_todo_key(struct bm_todo *todo, const unsigned char *key, size_t len,
                                   int body_rows, int body_cols, const char *home);
struct bm_todo_outcome bm_todo_mouse(struct bm_todo *todo, int button, int body_row, int body_col,
                                     bool release, int body_rows, int body_cols);
struct bm_todo_frame bm_todo_render(struct bm_todo *todo, int body_rows, int body_cols);
