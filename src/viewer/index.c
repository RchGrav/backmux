/* Look up log timing metadata by byte offset in a caller-supplied index. */
#include "backmux/config.h"
#include "backmux/log_viewer.h"

void backmux_logidx_map_free(struct backmux_logidx_map *m) {
    if (!m) return;
    free(m->records);
    memset(m, 0, sizeof(*m));
}

const struct backmux_logidx_record *backmux_logidx_map_find(const struct backmux_logidx_map *m, off_t offset) {
    if (!m) return NULL;
    size_t lo = 0, hi = m->count;
    while (lo < hi) {
        size_t mid = lo + (hi - lo) / 2;
        if (m->records[mid].offset == offset) return &m->records[mid];
        if (m->records[mid].offset < offset) {
            lo = mid + 1;
        } else {
            hi = mid;
        }
    }
    return NULL;
}

enum backmux_log_stream backmux_logidx_record_stream(uint16_t meta) {
    if (meta & BACKMUX_LOGIDX_META_STREAM_STDIN) return BACKMUX_LOG_STREAM_STDIN;
    if (meta & BACKMUX_LOGIDX_META_STREAM_PTY) return BACKMUX_LOG_STREAM_PTY;
    if (meta & BACKMUX_LOGIDX_META_STREAM_STDERR) return BACKMUX_LOG_STREAM_STDERR;
    return BACKMUX_LOG_STREAM_STDOUT;
}

size_t backmux_logidx_format_time(uint64_t ts_us, enum backmux_ts_mode mode, bool utc, char *out, size_t n) {
    if (!out || n == 0) return 0;
    out[0] = '\0';
    if (mode == BACKMUX_TS_NONE) return 0;
    time_t secs = (time_t)(ts_us / 1000000ULL);
    struct tm tm;
    memset(&tm, 0, sizeof(tm));
    if (utc ? !gmtime_r(&secs, &tm) : !localtime_r(&secs, &tm)) return 0;
    const char *fmt;
    if (mode == BACKMUX_TS_DATE) {
        fmt = utc ? "%Y-%m-%d %H:%M:%SZ " : "%Y-%m-%d %H:%M:%S ";
    } else {
        fmt = utc ? "%H:%M:%SZ " : "%H:%M:%S ";
    }
    return strftime(out, n, fmt, &tm);
}
