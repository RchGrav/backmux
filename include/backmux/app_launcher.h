#pragma once
/* Application boundary for the floating Native Agent Launcher window
 * (`Ctrl-Space /`). Rust owns LauncherPanel, auto-MCP injection, and scratch
 * buffers lent across each bm_launcher_* call until the next call or close. */
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

struct bm_launcher;

struct bm_launcher_span {
    const char *text;
    size_t len;
    uint8_t role;
    uint16_t row;
};

struct bm_launcher_frame {
    const char *title;
    const char *title_right;
    const struct bm_launcher_span *spans;
    size_t span_count;
};

enum {
    BM_LAUNCHER_NONE = 0,
    BM_LAUNCHER_REDRAW = 1,
    BM_LAUNCHER_CLOSE = 2,
    BM_LAUNCHER_NOTICE = 3,
    BM_LAUNCHER_OPEN_PANE = 4,
    BM_LAUNCHER_INTERFACE = 5
};

struct bm_launcher_outcome {
    uint8_t kind;
    const char *notice;
    const char *proc_id;
    const char *name;
    const char *machine; /* NULL for local */
};

struct bm_launcher *bm_launcher_open(const char *store_base, const char *initial_cwd);
void bm_launcher_close(struct bm_launcher *l);
bool bm_launcher_is_open(const struct bm_launcher *l);
void bm_launcher_toggle(struct bm_launcher *l, const char *active_cwd);
void bm_launcher_show(struct bm_launcher *l, const char *active_cwd);
void bm_launcher_hide(struct bm_launcher *l);
struct bm_launcher_outcome bm_launcher_key(struct bm_launcher *l, const unsigned char *key, size_t len);
struct bm_launcher_outcome bm_launcher_mouse(struct bm_launcher *l, uint8_t button, int16_t body_row,
                                             int16_t body_col, bool release);
struct bm_launcher_frame bm_launcher_render(struct bm_launcher *l, uint16_t body_rows, uint16_t body_cols);
