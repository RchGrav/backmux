/* Inert stubs for retired Local Weather UI. */
#include "mux.h"

void mux_weather_open(struct mux *m) {
    m->fl = FL_NONE;
    mux_notice(m, "Weather effects have been retired.");
}

void mux_weather_draw(struct mux *m, struct comp_want *want) {
    (void)want;
    m->fl = FL_NONE;
}

void mux_weather_key(struct mux *m, const unsigned char *seq, size_t n) {
    (void)seq; (void)n;
    m->fl = FL_NONE;
    m->dirty = true;
}

void mux_weather_mouse(struct mux *m, int col, int row) {
    (void)col; (void)row;
    m->fl = FL_NONE;
    m->dirty = true;
}
