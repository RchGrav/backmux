#pragma once
#include <stdbool.h>
#include <stdint.h>
#include <stddef.h>

enum bm_air { BM_NORMAL, BM_FOG, BM_HAZE, BM_SMOKE, BM_DUST_AIR, BM_HEAT, BM_COLD, BM_BLIZZARD,
              BM_ICE, BM_SLEET, BM_TORNADO, BM_HURRICANE, BM_TROPICAL, BM_WIND };

/* Names and labels are static. The parser borrows a non-null C string. */
enum { BM_RAIN_BANDS, BM_RAIN_REPORT, BM_RAIN_DRIZZLE, BM_RAIN_LIGHT, BM_RAIN_MODERATE, BM_RAIN_HEAVY, BM_RAIN_TORRENT };
struct bm_rain { const char *name, *label; float level; };
int bm_rain_index(const char *name);
int bm_rain_count(void);
struct bm_rain bm_rain_option(int index);

struct bm_sky {
    float arc, daylight, cloud, wind, rain, latitude, sidereal, moon;
    float celsius; /* NaN when unavailable */
    uint8_t snow_severity, snow, thunder, source, air;
};
struct bm_weather_details {
    char place[96], conditions[96], alert[128], id[256];
    int64_t until;
    uint32_t count;
    uint8_t available, emergency, unread;
};
/* The caller owns all strings and output storage. Borrows last one call.
 * The weather worker owns the notification socket for the process lifetime. */
bool bm_weather_location(const char *input, char *out, size_t capacity);
struct bm_sky bm_local_sky(const char *location, struct bm_weather_details *out);
enum bm_weather_button_state { BM_WX_HIDDEN, BM_WX_WEATHER, BM_WX_ALERT, BM_WX_PULSE, BM_WX_ACK };
enum bm_weather_button_state bm_weather_button(const struct bm_weather_details *, bool weather, int64_t now_ms);
int bm_weather_fd(void);
void bm_weather_received(void);
void bm_weather_ack(const char *id);
