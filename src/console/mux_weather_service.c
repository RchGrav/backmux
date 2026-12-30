#include "mux.h"

void mux_weather_init(struct mux *m) {
    struct mux_weather *f = &m->weather;
    f->sky = (struct bm_sky){.arc = 0.5f, .daylight = 1};
    const char *home = backmux_console_home();
    if (home) (void)backmux_settings_get(home, "fx-location", f->location, sizeof(f->location));
    /* Keep NWS alert polling active even when weather screen effects are off,
     * unless fx-location is explicitly "off" (or unset inside hermetic tests). */
    f->monitoring = strcmp(f->location, "off") != 0 &&
                    (f->location[0] != '\0' || getenv("BACKMUX_TEST_SYSTEM_STATE_DIR") == NULL);
}

int64_t mux_weather_due(const struct mux *m) {
    const struct mux_weather *f = &m->weather;
    if (!f->monitoring && m->fl != FL_WEATHER) return -1;
    if (!f->sky_at) return 0;
    int64_t interval = m->fl == FL_WEATHER || f->details.unread ? 1000 : 60000;
    int64_t d = f->sky_at + interval - m->now;
    return d < 0 ? 0 : d;
}

void mux_weather_tick(struct mux *m) {
    if (mux_weather_due(m) != 0) return;
    struct mux_weather *f = &m->weather;
    struct bm_weather_details old = f->details;
    f->sky_at = m->now;
    f->sky = bm_local_sky(f->monitoring ? f->location : "off", &f->details);
    if (m->scene.mode || m->fl == FL_SCENE || m->fl == FL_WEATHER || f->details.unread || memcmp(&old, &f->details, sizeof(old)))
        m->dirty = true;
}
