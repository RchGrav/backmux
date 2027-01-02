/* Inert stubs for retired background weather service (zero timers/network). */
#include "mux.h"

void mux_weather_init(struct mux *m) {
    m->weather.monitoring = false;
    m->weather.sky = (struct bm_sky){.arc = 0.5f, .daylight = 1};
}

int64_t mux_weather_due(const struct mux *m) {
    (void)m;
    return -1;
}

void mux_weather_tick(struct mux *m) {
    (void)m;
}
