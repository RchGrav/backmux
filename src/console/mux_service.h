#pragma once
#include "backmux_weather.h"

struct mux;
struct comp_want;
struct mux_scene {
    int mode, percent, row, choice;
    uint8_t water_flow, drainage;
    bool inhabitants, drain_open, clear, snowman, grabbed, hidden;
    bool behavior_attached, session_speed, smooth_scroll;
};

struct mux_weather {
    char location[64], draft[64];
    size_t location_cursor;
    bool editing, location_error, monitoring;
    struct bm_weather_details details;
    struct bm_sky sky;
    int64_t sky_at;
};

void mux_weather_init(struct mux *m);
int64_t mux_weather_due(const struct mux *m);
void mux_weather_tick(struct mux *m);
void mux_motion_load(struct mux *m);
void mux_motion_save(struct mux *m, const char *key, const char *val);
void mux_scene_prepare(struct mux *m);
void mux_scene_presented(struct mux *m);
void mux_scene_drain_behavior(struct mux *m);
/* Exists only for a locally opened, compatible behavioral track. */
struct mux_behavior_player {
    void *engine;
    uint64_t origin_ns, checkpoint_ns;
    size_t suffix_count;
    uint8_t digest[32];
};
struct mux_behavior_player *mux_play_open_behavior(const char *log_dir, const char *pane_id);
void mux_play_close_behavior(struct mux_behavior_player *player);
void mux_scene_draw(struct mux *m);
void mux_scene_key(struct mux *m, const unsigned char *seq, size_t n);
void mux_scene_mouse(struct mux *m, int b, int col, int row, bool release);
void mux_speed_track(struct mux *m, int x, int y, int end, bool selected);
void mux_speed_step(struct mux *m, int dir);
void mux_speed_drag(struct mux *m, int pos, int end, bool release);
void mux_speed_draw(struct mux *m);
void mux_speed_key(struct mux *m, const unsigned char *seq, size_t n);
void mux_speed_mouse(struct mux *m, int b, int col, int row, bool release);
void mux_weather_open(struct mux *m);
void mux_weather_draw(struct mux *m, struct comp_want *want);
void mux_weather_key(struct mux *m, const unsigned char *seq, size_t n);
void mux_weather_mouse(struct mux *m, int col, int row);
void mux_motion_tick(struct mux *m);
void mux_motion_cancel(struct mux *m);
int mux_present_plain(struct mux *m, const struct comp_want *want);
int mux_present(struct mux *m, const struct comp_want *want);
void mux_finish_frame(struct mux *m, struct comp_want *want);
