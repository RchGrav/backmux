#include "backmux/config.h"
#include "indexed_log.h"

#define NS_PER_SECOND UINT64_C(1000000000)

uint64_t backmux_log_now(void) {
    struct timespec now;
    return clock_gettime(CLOCK_REALTIME, &now) == 0 ?
           (uint64_t)now.tv_sec * NS_PER_SECOND + (uint64_t)now.tv_nsec : 0;
}

static bool fraction(const char **text, uint64_t *ns) {
    *ns = 0;
    if (**text != '.') return true;
    const char *p = *text + 1;
    if (!isdigit((unsigned char)*p)) return false;
    for (uint64_t scale = NS_PER_SECOND / 10; isdigit((unsigned char)*p); p++, scale /= 10)
        *ns += scale * (unsigned)(*p - '0');
    *text = p;
    return true;
}

static bool iso_time(const char *text, uint64_t *time) {
    struct tm parsed = {0};
    const char *end = strptime(text, "%Y-%m-%dT%H:%M:%S", &parsed);
    uint64_t ns = 0;
    long bias = 0;
    if (end) {
        if (!fraction(&end, &ns)) return false;
        if (*end == '+' || *end == '-') {
            if (strlen(end) != 6 || end[3] != ':' ||
                !isdigit((unsigned char)end[1]) || !isdigit((unsigned char)end[2]) ||
                !isdigit((unsigned char)end[4]) || !isdigit((unsigned char)end[5]))
                return false;
            int h = 10 * (end[1] - '0') + end[2] - '0';
            int m = 10 * (end[4] - '0') + end[5] - '0';
            if (h > 23 || m > 59) return false;
            bias = (h * 3600L + m * 60L) * (*end == '+' ? 1 : -1);
            end += 6;
        } else if (*end == 'Z') end++;
        else return false;
    } else {
        end = strptime(text, "%Y-%m-%d", &parsed);
    }
    if (!end || *end) return false;
    struct tm wanted = parsed;
    time_t epoch = timegm(&parsed);
    if (wanted.tm_mday != parsed.tm_mday || wanted.tm_mon != parsed.tm_mon ||
        wanted.tm_hour != parsed.tm_hour || wanted.tm_min != parsed.tm_min || wanted.tm_sec != parsed.tm_sec)
        return false;
    int64_t seconds = (int64_t)epoch - bias;
    if (seconds < 0 || (uint64_t)seconds > (UINT64_MAX - ns) / NS_PER_SECOND) return false;
    *time = (uint64_t)seconds * NS_PER_SECOND + ns;
    return true;
}

static bool duration(const char *text, uint64_t now, uint64_t *time) {
    static const struct { const char *unit; uint64_t scale; } units[] = {
        {"ns", 1}, {"us", 1000}, {"ms", 1000000}, {"s", NS_PER_SECOND},
        {"m", 60 * NS_PER_SECOND}, {"h", 3600 * NS_PER_SECOND},
    };
    uint64_t total = 0;
    while (*text) {
        if (!isdigit((unsigned char)*text)) return false;
        char *end;
        errno = 0;
        double n = strtod(text, &end);
        if (errno || end == text) return false;
        bool unit = false;
        for (size_t i = 0; i < sizeof(units) / sizeof(units[0]); i++) {
            size_t size = strlen(units[i].unit);
            if (strncmp(end, units[i].unit, size) != 0) continue;
            double part = n * (double)units[i].scale;
            if (part >= (double)UINT64_MAX) return false;
            uint64_t value = (uint64_t)part;
            if (value > UINT64_MAX - total) return false;
            total += value;
            text = end + size;
            unit = true;
            break;
        }
        if (!unit) return false;
    }
    *time = total < now ? now - total : 1;
    return true;
}

bool backmux_log_time(const char *text, uint64_t now, uint64_t *time) {
    if (!text || !isdigit((unsigned char)*text)) return false;
    if (strchr(text, '-')) return iso_time(text, time);
    char *number_end;
    errno = 0;
    uint64_t seconds = strtoull(text, &number_end, 10), ns;
    if (errno) return false;
    const char *end = number_end;
    if (!fraction(&end, &ns)) return false;
    if (*end) return duration(text, now, time);
    if (seconds > (UINT64_MAX - ns) / NS_PER_SECOND) return false;
    *time = seconds * NS_PER_SECOND + ns;
    return true;
}
