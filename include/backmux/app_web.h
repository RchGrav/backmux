#pragma once
/* Application boundary for the floating Backmux Web & ACME Server window.
 * Rust owns WebPanel, its DirWatcher fd, persisted config/status, and scratch
 * buffers lent across each bm_web_* call until the next call or bm_web_close. */
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

struct bm_web;

struct bm_web_span {
    const char *text;
    size_t len;
    uint8_t role;
    uint16_t row;
};

struct bm_web_frame {
    const char *title;
    const char *title_right;
    const struct bm_web_span *spans;
    size_t span_count;
    int16_t cursor_row;
    int16_t cursor_col;
    bool cursor_visible;
};

enum {
    BM_WEB_NONE = 0,
    BM_WEB_REDRAW = 1,
    BM_WEB_CLOSE = 2,
    BM_WEB_NOTICE = 3
};

struct bm_web_outcome {
    uint8_t kind;
    const char *notice;
};

struct bm_web *bm_web_open(const char *store_base, const char *initial_cwd);
void bm_web_close(struct bm_web *web);
int bm_web_watch_fd(const struct bm_web *web);
bool bm_web_on_ready(struct bm_web *web);
bool bm_web_is_open(const struct bm_web *web);
bool bm_web_is_running(const struct bm_web *web);
void bm_web_toggle(struct bm_web *web, const char *active_cwd);
void bm_web_show(struct bm_web *web, const char *active_cwd);
void bm_web_hide(struct bm_web *web);
struct bm_web_outcome bm_web_key(struct bm_web *web, const unsigned char *key, size_t len);
struct bm_web_outcome bm_web_mouse(struct bm_web *web, uint8_t button, int16_t body_row,
                                 int16_t body_col, bool release);
struct bm_web_frame bm_web_render(struct bm_web *web, uint16_t body_rows, uint16_t body_cols);
struct bm_web_frame bm_web_help_card(struct bm_web *web, uint16_t max_rows, uint16_t max_cols);
void bm_web_close_help_card(struct bm_web *web);
