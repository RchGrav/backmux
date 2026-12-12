#pragma once
#ifndef BACKMUX_CONSOLE_MUX_FX_H
#define BACKMUX_CONSOLE_MUX_FX_H

/* console/mux_fx.h - console visual effects, living weather ecosystem,
 * prefix + p pane animation speed OSD, and prefix + e Effects menu. */

#include "backmux/types.h"
#include "fx.h"
#include "mux_fx_sky.h"
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

struct mux;
struct pane;
struct comp_want;

#define MUX_FX_SLOTS 8
#define MUX_FX_OSD_MS 1500

enum mux_fx_role {
    MUX_FX_NONE,
    MUX_FX_ATTACH,
    MUX_FX_DETACH,
    MUX_FX_CLOSE,
    MUX_FX_TUI,
    MUX_FX_PANE,
    MUX_FX_PREVIEW,
    MUX_FX_WEATHER, /* the weather's rain, lightning and puddles (mux_fx_weather.c) */
};

struct mux_fx_slot {
    struct fx *fx;
    enum fx_kind kind;
    enum mux_fx_role role;
    char pane_id[ID_STR_LEN]; /* pane targeted, or "" for closed-pane rect / screen */
    bool fixed_rect;          /* true: use rect_* (closed pane) rather than live pane geometry */
    int rect_row, rect_col, rect_rows, rect_cols;
    int64_t real_anchor;
    int64_t virt_anchor;
    int64_t stop_at_ms; /* > 0: auto-stop storm at this real timestamp */
    struct backmux_snapshot snap_from;
};

struct mux_fx_pre_feed {
    bool has_snap;
    bool alt_before;
    struct backmux_snapshot snap;
};

struct mux_fx {
    /* Persisted preferences (loaded from ~/.config/backmux/config). */
    int speed;       /* fx-speed: 0 = slow (1200ms), 1 = medium (600ms), 2 = fast (300ms) */
    bool fx_enabled; /* fx: on|off (default off) */
    bool fx_attach;  /* fx-attach: on|off (default on when fx is on) */
    bool fx_detach;  /* fx-detach: on|off (default on when fx is on) */
    bool fx_kill;    /* fx-kill: on|off (default on when fx is on) */
    bool fx_tui;     /* fx-tui: on|off (default on when fx is on) */
    bool fx_weather; /* fx-weather: on|off (default on when fx is on) */

    /* Active effects: up to MUX_FX_SLOTS concurrent pane effects + 1 full-screen slot. */
    struct mux_fx_slot panes[MUX_FX_SLOTS];
    struct mux_fx_slot screen;

    /* Visual hold flags (never delay end/kill delivery). */
    bool detach_ready;
    bool close_hold;

    /* The weather (mux_fx_weather.c): one sky entry a pane, by its id. */
    struct sky sky;
    char sky_id[SKY_PANES][ID_STR_LEN];
    uint64_t sky_bytes[SKY_PANES]; /* the pane's output since the last tick */
    int64_t sky_at;                /* the last tick; 0 while the weather is off */

    /* The terminal's default colors (mux_fx_colors.c): from its answer to
     * OSC 10 and 11, or fx-bg; until then a guess. */
    bool term_asked, term_known, term_bg_set; /* term_bg_set: from fx-bg */
    uint8_t term_fg[3], term_bg[3];

    /* prefix + p speed OSD (event-driven 1500 ms deadline; 0 when inactive). */
    int64_t speed_osd_until;

    /* Effects menu (prefix + e) UI state. */
    int menu_sel;
    int menu_left, menu_top, menu_width, menu_rows, menu_first, menu_value;
    bool preview_pressed;
    int preview_idx;
};

struct mux_fx *mux_fx_new(struct mux *m);
void mux_fx_free(struct mux_fx *f);
void mux_fx_load_prefs_from(struct mux_fx *f, const char *home);

/* Lifecycle hooks called from mux.c, mux_draw.c, mux_keys.c, mux_input.c, mux_end.c. */
void mux_fx_on_attach(struct mux *m, bool remote);
/* Whether the full-screen attach effect is playing: it plays under chat
 * and the panels (mux_finish_frame). */
bool mux_fx_attaching(const struct mux *m);
/* The terminal's colors (mux_fx_colors.c). load reads fx-bg; give passes
 * what is known, or the guess, to an effect. */
void mux_fx_load_colors(struct mux_fx *f, const char *home);
void mux_fx_give_colors(const struct mux_fx *f, struct fx *fx);
/* Ask the terminal for its default colors, once, while effects are on. */
void mux_fx_ask_colors(struct mux *m);
/* An OSC sequence the terminal sent (ESC ] ... BEL or ST): true when it
 * was the answer to mux_fx_ask_colors, which is then taken. */
bool mux_fx_on_osc(struct mux *m, const unsigned char *s, size_t n);
void mux_fx_on_pane_attach(struct mux *m, struct pane *p);
bool mux_fx_begin_detach(struct mux *m);
void mux_fx_on_last_detach(struct mux *m);
void mux_fx_on_pane_detach(struct mux *m, struct pane *p);
bool mux_fx_detach_ready(const struct mux *m);
bool mux_fx_close_holding(const struct mux *m);
bool mux_fx_exiting(const struct mux *m);
void mux_fx_on_close(struct mux *m, struct pane *p);
void mux_fx_on_pane_gone(struct mux *m, const char *pane_id);
void mux_fx_on_resize(struct mux *m);
void mux_fx_on_key(struct mux *m, const unsigned char *k, size_t n);
void mux_fx_skip_on_input(struct mux *m);

/* Output and alternate-screen hooks, and the weather's tick once a second
 * (mux_fx_weather.c). mux_fx_weather_due is when the next tick is due, or
 * -1 while the weather is off. */
void mux_fx_before_feed(struct mux *m, struct pane *p, const char *buf, size_t len, struct mux_fx_pre_feed *pre);
void mux_fx_after_feed(struct mux *m, struct pane *p, size_t len, struct mux_fx_pre_feed *pre);
void mux_fx_weather_tick(struct mux *m);
int64_t mux_fx_weather_due(const struct mux *m);

/* Compositor loop and rendering hooks. */
bool mux_fx_keeps_mux(const struct mux *m);
bool mux_fx_needs_frame(const struct mux *m);
int64_t mux_fx_due_in(const struct mux *m);
void mux_fx_apply_pane(struct mux *m, struct comp_want *want);
void mux_fx_apply_screen(struct mux *m, struct comp_want *want);
bool mux_fx_capture_rect(struct mux *m, bool scoped, int r0, int c0, int rows, int cols,
                         struct backmux_snapshot *out);

/* Internal slot helpers shared with mux_fx_weather.c and mux_fx_menu.c. */
void mux_fx_slot_clear(struct mux_fx_slot *s);
struct mux_fx_slot *mux_fx_slot_for_pane(struct mux_fx *f, const char *pane_id);
struct mux_fx_slot *mux_fx_slot_alloc(struct mux_fx *f, const char *pane_id);
bool mux_fx_slot_start(struct mux *m, struct mux_fx_slot *s, enum fx_kind kind, enum mux_fx_role role);
int64_t mux_fx_virt_now(const struct mux_fx *f, const struct mux_fx_slot *s, int64_t real_now);
void mux_fx_set_speed(struct mux_fx *f, int speed, int64_t now);
void mux_fx_cycle_speed(struct mux *m);
void mux_fx_start_pane_effect(struct mux *m, int kind);
void mux_fx_start_preview(struct mux *m, enum fx_kind kind);
void mux_fx_stop_all(struct mux *m);
void mux_fx_save_key(const char *key, const char *val);
int mux_fx_active_pane_kind(const struct mux *m);

/* Effects menu (prefix + e) and speed OSD (prefix + p) in mux_fx_menu.c. */
void mux_fx_menu_open(struct mux *m);
void mux_fx_menu_draw(struct mux *m);
void mux_fx_menu_mouse(struct mux *m, int button, int col, int row, bool release);
void mux_fx_menu_key(struct mux *m, const unsigned char *seq, size_t n);
void mux_fx_osd_draw(struct mux *m);

#endif /* BACKMUX_CONSOLE_MUX_FX_H */
