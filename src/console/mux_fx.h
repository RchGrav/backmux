#pragma once
#ifndef BACKMUX_CONSOLE_MUX_FX_H
#define BACKMUX_CONSOLE_MUX_FX_H

/* console/mux_fx.h - console visual effects, local weather,
 * prefix + p animation speed slider, and prefix + e Effects menu. */

#include "backmux/types.h"
#include "fx.h"
#include "mux_map.h"

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

struct mux;
struct pane;
struct comp_want;

#define MUX_FX_SLOTS (MUX_VIEW_CELLS + 1) /* one per quad plus a closing pane */
#define MUX_FX_PREVIEW_SLOT MUX_FX_SLOTS
/* The preview and persistent screen layers span all visible panes. */
#define MUX_FX_WORLD_SLOT (MUX_FX_PREVIEW_SLOT + 1)
#define MUX_FX_SCENE_SLOT (MUX_FX_WORLD_SLOT + 1)
#define MUX_FX_TOTAL (MUX_FX_SCENE_SLOT + 1)

enum mux_fx_role {
    MUX_FX_NONE,
    MUX_FX_ATTACH,
    MUX_FX_DETACH,
    MUX_FX_CLOSE,
    MUX_FX_TUI,
    MUX_FX_SCENE,
    MUX_FX_PREVIEW,
    MUX_FX_POOL, /* Existing water and airborne drops after precipitation stops. */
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
    struct backmux_snapshot snap_from;
};

struct mux_fx_pre_feed {
    bool has_snap;
    bool alt_before;
    struct backmux_snapshot snap;
};

struct mux_fx_zone {
    struct mux_fx_slot slots[MUX_FX_TOTAL];
};

struct mux_fx {
    /* Persisted preferences (loaded from ~/.config/backmux/config). */
    bool fx_enabled; /* fx: on|off (default off) */
    bool fx_attach;  /* fx-attach: on|off (default on when fx is on) */
    bool fx_detach;  /* fx-detach: on|off (default on when fx is on) */
    bool fx_tui;     /* fx-tui: on|off (default on when fx is on) */
    bool fx_weather; /* fx-weather: on|off (default on when fx is on) */
    bool fx_life;    /* fx-life: on|off (default on) */
    int fx_rain;    /* Storm intensity for this zone. */
    int fx_flow;     /* fx-flow: BM_FLOW_ZONE|BM_FLOW_PANE|BM_FLOW_POROUS */
    int fx_drain;    /* fx-drain: enum bm_drain_mode */
    int drain_at;    /* fx-drain-at: the column DRAIN was dragged to, or -1 */
    int drain_grab;  /* while DRAIN is held: the pointer's column within it */
    bool drain_held, drain_moved;

    int zone;
    struct mux_fx_zone zones[MUX_ZONES];
    struct mux_fx_slot *slots, *world, *scene; /* borrowed from the active zone */
    struct mux_fx_slot screen;
    struct backmux_cell *scratch[4]; /* reusable frame/crop buffers for mux_fx_draw.c */
    size_t scratch_cap[4];

    /* Hold the terminal only during final detach. */
    bool detach_ready;
    bool close_hold;

    char location[64], draft[64];
    size_t location_cursor;
    bool editing, location_error, monitoring;
    struct bm_weather_details details;
    struct bm_sky sky;
    int64_t sky_at;

    /* The terminal's default colors (mux_fx_colors.c): from its answer to
     * OSC 10 and 11, or fx-bg; until then a guess. */
    bool term_asked, term_known, term_bg_set; /* term_bg_set: from fx-bg */
    uint8_t term_fg[3], term_bg[3];

    /* Effects menu (prefix + e) UI state. */
    int menu_sel;
    bool preview_pressed, speed_drag, rain_mode;
    int preview_idx;
};

/* Automatic weather owns the sky and its single snow simulation. */
static inline bool mux_fx_shared_sun(const struct mux_fx *f) {
    return f->world->fx && f->world->role == MUX_FX_WEATHER && (f->scene->kind == FX_SUN || f->scene->kind == FX_SNOW);
}

/* Manual snow uses the weather surface when it is present. */
static inline struct fx *mux_fx_snow(const struct mux *m) {
    struct mux_fx *f = m->fx;
    if (!f || !f->fx_enabled) return NULL;
    if (f->scene->fx && f->scene->kind == FX_SNOW)
        return mux_fx_shared_sun(f) ? f->world->fx : f->scene->fx;
    if (!f->sky.snow) return NULL;
    if (f->world->role == MUX_FX_WEATHER) return f->world->fx;
    return f->scene->kind == FX_SUN ? f->scene->fx : NULL;
}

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
void mux_fx_on_pane_gone(struct mux *m, const char *pane_id);
void mux_fx_on_resize(struct mux *m);
void mux_fx_on_key(struct mux *m, const unsigned char *k, size_t n);
void mux_fx_skip_on_input(struct mux *m);

/* Output and alternate-screen hooks, and the weather's tick once a second
 * (mux_fx_weather.c). mux_fx_weather_due is when the next tick is due, or
 * -1 while the weather is off. */
void mux_fx_before_feed(struct mux *m, struct pane *p, const char *buf, size_t len, struct mux_fx_pre_feed *pre);
void mux_fx_after_feed(struct mux *m, struct pane *p, struct mux_fx_pre_feed *pre);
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
int64_t mux_fx_virt_now(const struct mux_fx_slot *s, int64_t real_now);
void mux_fx_set_speed(struct mux *m, int percent, bool save);
void mux_fx_set_flow(struct mux *m, int flow_mode, bool save);
void mux_fx_set_drain_mode(struct mux *m, int drain_mode, bool save);
bool mux_fx_has_water_scene(const struct mux *m);
bool mux_fx_drain(struct mux *m, int left, bool toggle);
void mux_fx_drain_cells(struct mux *m, struct backmux_cell cells[BM_DRAIN_WIDTH]);
void mux_fx_start_scene(struct mux *m, int kind);
void mux_fx_start_preview(struct mux *m, enum fx_kind kind);
void mux_fx_stop_all(struct mux *m);
void mux_fx_save_key(struct mux *m, const char *key, const char *val);
void mux_fx_sync_zone(struct mux *m);
int mux_fx_scene_kind(const struct mux *m);

/* Effects menu (prefix + e) and speed slider (prefix + p) in mux_fx_menu.c. */
void mux_fx_menu_open(struct mux *m, bool speed);
void mux_fx_menu_draw(struct mux *m);
void mux_weather_open(struct mux *m);
void mux_weather_draw(struct mux *m, struct comp_want *want);
void mux_weather_key(struct mux *m, const unsigned char *seq, size_t n);
void mux_weather_mouse(struct mux *m, int col, int row);
void mux_fx_menu_mouse(struct mux *m, int button, int col, int row, bool release);
void mux_fx_menu_key(struct mux *m, const unsigned char *seq, size_t n);

#endif /* BACKMUX_CONSOLE_MUX_FX_H */
