/* Shared location editor and the weather report above the bottom bar. */
#include "mux.h"
#include "mux_fx.h"
#include "mux_field.h"
#include <math.h>

struct weather_box { int x, y, w, h; };

static struct weather_box layout(const struct mux *m) {
    int w = m->tcols < 66 ? m->tcols : 66;
    int h = m->arows < 15 ? m->arows : 15;
    return (struct weather_box){(m->tcols - w) / 2, (m->arows - h) / 2, w, h};
}

void mux_weather_open(struct mux *m) {
    if (!m->fx || m->tcols < 24 || m->arows < 9) {
        mux_notice(m, "Weather needs 24 columns and 9 rows above the bar.");
        return;
    }
    m->fx->editing = m->fx->location_error = false;
    m->fx->sky_at = 0;
    mux_open_floater(m, FL_WEATHER);
    m->dirty = true;
}

static const char *location(const struct mux_fx *f) {
    return f->location[0] ? f->location : "auto";
}

void mux_weather_draw(struct mux *m, struct comp_want *want) {
    struct mux_fx *f = m->fx;
    struct bm_weather_details *d = &f->details;
    struct weather_box b = layout(m);
    int x = b.x + 2, y = b.y, w = b.w - 4;
    want->cursor_visible = false;
    if (b.h < 9 || w < 20) {
        m->fl = FL_NONE;
        return;
    }
    const char *keys = f->editing ? "Enter Save  Esc Cancel" :
                       w < 38 ? "L Edit  Esc Close" : "L Location   E Effects   Esc Close";
    mux_draw_frame(m, y, b.x, b.h, b.w, "Local weather", keys);
    char line[200];
    if (f->editing) {
        mux_field_draw(m, want, y + 1, x, w, f->draft, f->location_cursor, &ST_NB_EDIT);
        mux_put(m, y + 2, x, w, f->location_error ? "Cannot save location" : "US city, ZIP, coordinates, auto or off", &ST_KEY);
        mux_put(m, y + 3, x, w, "Examples   Cambridge, MA    02139    40,-75", &ST_BOX);
        mux_put(m, y + 4, x, w, "City and ZIP searches use Open-Meteo and GeoNames.", &ST_BOX);
        mux_put(m, y + 5, x, w, "Auto estimates location from your public IP address.", &ST_BOX);
        mux_put(m, y + 6, x, w, "Off stops weather and alert requests.", &ST_BOX);
        if (b.h >= 10) mux_put(m, y + 7, x, w, "A saved location applies to all zones.", &ST_BOX);
        if (b.h >= 11) mux_put(m, y + 8, x, w, "Alerts continue when visual effects are off.", &ST_BOX);
        return;
    }
    snprintf(line, sizeof(line), "L  Location    %s", location(f));
    mux_put(m, y + 1, x, w, line, &ST_KEY);
    mux_put(m, y + 2, x, w, d->place[0] ? d->place : f->monitoring ? "Location unavailable" : "Local clock", &ST_BOX);
    static const char *const source[] = {
        "Clock only", "Loading weather", "Weather unavailable", "NWS observation",
        "NWS hourly forecast", "Expired NWS report"
    };
    mux_put(m, y + 3, x, w, source[f->sky.source], &ST_HEAD);
    mux_put(m, y + 4, x, w, d->conditions[0] ? d->conditions : "No current report", &ST_BOX);
    const char *summary = d->count ? d->alert : !f->monitoring ? "Alert checks off" :
                          d->available ? "No active NWS alerts" : "Alerts unavailable";
    mux_put(m, y + 5, x, w, summary, d->emergency ? &ST_BAD : &ST_HEAD);
    if (d->unread) mux_put(m, y + 6, x, w, "A  Acknowledge alert", &ST_KEY);
    else if (d->emergency) mux_put(m, y + 6, x, w, "Acknowledged", &ST_BOX);
    if (b.h >= 10 && d->count) {
        time_t end = d->until;
        struct tm tm;
        if (gmtime_r(&end, &tm)) {
            snprintf(line, sizeof(line), "Until %02d:%02d UTC   %u active%s", tm.tm_hour, tm.tm_min, d->count,
                     d->available ? "" : "   Cached alert");
            mux_put(m, y + 7, x, w, line, &ST_BOX);
        }
    }
    if (b.h >= 11) mux_put(m, y + 8, x, w, d->unread ? "A stops the pulse. Esc leaves the alert unread." :
                              "Visit weather.gov for official alerts and instructions.", &ST_BOX);
    if (b.h >= 13) {
        const char *phase = f->sky.daylight < 0.5f ? "Night" : f->sky.arc < 0.08f ? "Dawn" :
                            f->sky.arc > 0.92f ? "Dusk" : "Day";
        snprintf(line, sizeof(line), "%s    Moon %.0f%% lit    Weather effects %s", phase,
                 50 * (1 - cos(6.283185307 * f->sky.moon)), f->fx_enabled && f->fx_weather ? "on" : "off");
        mux_put(m, y + 10, x, w, line, &ST_HEAD);
    }
    if (b.h >= 14) mux_put(m, y + 11, x, w, "E  Effects and water settings", &ST_KEY);
    if (b.h >= 15) mux_put(m, y + 13, x, w, "Location search by Open-Meteo and GeoNames", &ST_BOX_DIM);
}

void mux_weather_key(struct mux *m, const unsigned char *seq, size_t n) {
    struct mux_fx *f = m->fx;
    int key = n == 1 ? seq[0] : 0;
    m->dirty = true;
    if (f->editing) {
        if (key == 27) f->editing = false;
        else if (key == '\r' || key == '\n') {
            char value[sizeof(f->location)];
            const char *home = backmux_console_home();
            if (!bm_weather_location(f->draft, value, sizeof(value)) || !home ||
                backmux_settings_put(home, "fx-location", value) != 0) {
                f->location_error = true;
                return;
            }
            strcpy(f->location, value);
            f->details = (struct bm_weather_details){0};
            f->monitoring = strcmp(value, "off") != 0;
            f->editing = false;
            f->sky_at = 0;
        } else {
            f->location_error = false;
            mux_field_key(f->draft, sizeof(f->draft) - 1, &f->location_cursor, seq, n, NULL);
        }
    } else if (key == 'l' || key == 'L') {
        f->editing = true;
        f->location_error = false;
        strcpy(f->draft, location(f));
        f->location_cursor = strlen(f->draft);
    } else if ((key == 'a' || key == 'A') && f->details.unread) {
        bm_weather_ack(f->details.id);
        f->sky_at = 0;
    } else if (key == 'e' || key == 'E') mux_fx_menu_open(m, false);
    else if (key == 27 || key == 'q') m->fl = FL_NONE;
}

void mux_weather_mouse(struct mux *m, int col, int row) {
    struct weather_box b = layout(m);
    int r = row - b.y;
    if (col < b.x || col >= b.x + b.w || r < 0 || r >= b.h) {
        m->fl = FL_NONE;
        m->dirty = true;
    } else if (!m->fx->editing) {
        unsigned char key = r == 1 ? 'l' : r == 6 ? 'a' : r == 11 && b.h >= 14 ? 'e' : 0;
        if (key) mux_weather_key(m, &key, 1);
    }
}
