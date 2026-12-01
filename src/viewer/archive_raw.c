/* Index newline-delimited output from processes without a line archive.
 * Search workers share line offsets. Each worker owns only a read buffer. */
#include "backmux/config.h"
#include "backmux/core.h"
#include "archive.h"

static int add_line(struct archive_raw *raw, off_t offset) {
    if (raw->count == raw->cap) {
        if (raw->cap > SIZE_MAX / (2 * sizeof(*raw->starts))) return -1;
        size_t cap = raw->cap ? raw->cap * 2 : 4096;
        off_t *starts = realloc(raw->starts, cap * sizeof(*starts));
        if (!starts) return -1;
        raw->starts = starts;
        raw->cap = cap;
    }
    raw->starts[raw->count++] = offset;
    return 0;
}

int archive_raw_open(struct archive_raw *raw, const char *path) {
    *raw = (struct archive_raw){.fd = backmux_open_owned_file_no_symlink(path, NULL)};
    return raw->fd < 0 ? -1 : 0;
}

void archive_raw_close(struct archive_raw *raw) {
    if (raw->fd >= 0) close(raw->fd);
    free(raw->starts);
}

int archive_raw_refresh(struct archive_raw *raw, uint64_t *first, uint64_t *last) {
    struct stat st;
    if (fstat(raw->fd, &st) != 0) return -1;
    if (st.st_size < raw->through) raw->through = 0, raw->count = 0;
    if (!raw->count && add_line(raw, 0) != 0) return -1;
    char buf[32768];
    while (raw->through < st.st_size) {
        off_t remain = st.st_size - raw->through;
        size_t want = remain < (off_t)sizeof(buf) ? (size_t)remain : sizeof(buf);
        ssize_t n = pread(raw->fd, buf, want, raw->through);
        if (n < 0 && errno == EINTR) continue;
        if (n <= 0) return -1;
        const char *end = buf + n;
        for (const char *p = buf; p < end;) {
            const char *nl = memchr(p, '\n', (size_t)(end - p));
            if (!nl) break;
            p = nl + 1;
            if (add_line(raw, raw->through + (off_t)(p - buf)) != 0) {
                raw->count = 0, raw->through = 0;
                return -1;
            }
        }
        raw->through += n;
    }
    *last = raw->starts[raw->count - 1] == raw->through ? raw->count - 1 : raw->count;
    *first = *last ? 1 : 0;
    return 0;
}

static bool line_bounds(const struct archive_raw *raw, uint64_t ref, off_t *start, off_t *end) {
    if (!ref || ref > raw->count) return false;
    size_t i = (size_t)ref - 1;
    *start = raw->starts[i];
    *end = ref == raw->count ? raw->through : raw->starts[i + 1] - 1;
    return *end >= *start;
}

static int read_exact(int fd, char *buf, size_t size, off_t off) {
    while (size) {
        ssize_t n = pread(fd, buf, size, off);
        if (n < 0 && errno == EINTR) continue;
        if (n <= 0) return -1;
        buf += n;
        size -= (size_t)n;
        off += n;
    }
    return 0;
}

int archive_raw_line(const struct archive_raw *raw, uint64_t ref, char *buffer, size_t cap, size_t *len) {
    off_t off, end;
    if (!line_bounds(raw, ref, &off, &end)) return -1;
    size_t size = (uintmax_t)(end - off) < cap ? (size_t)(end - off) : cap;
    if (read_exact(raw->fd, buffer, size, off) != 0) return -1;
    if (size && buffer[size - 1] == '\r') size--;
    *len = size;
    return 0;
}

int archive_raw_match(const struct archive_raw *raw, uint64_t ref, const char *query,
                      const atomic_bool *stop, bool *matched) {
    off_t off, end;
    *matched = false;
    if (!line_bounds(raw, ref, &off, &end)) return -1;
    char buf[8192];
    size_t length = strlen(query), have = 0;
    if (!length || length > sizeof(buf)) return -1;
    while (off < end && !atomic_load_explicit(stop, memory_order_relaxed)) {
        size_t want = sizeof(buf) - have;
        if (end - off < (off_t)want) want = (size_t)(end - off);
        if (read_exact(raw->fd, buf + have, want, off) != 0) return -1;
        off += (off_t)want;
        have += want;
        for (size_t i = 0; i + length <= have; i++) {
            if (!strncasecmp(buf + i, query, length)) {
                *matched = true;
                return 0;
            }
        }
        size_t overlap = have < length ? have : length - 1;
        memmove(buf, buf + have - overlap, overlap);
        have = overlap;
    }
    return 0;
}

int archive_raw_profile(const struct archive_raw *raw, uint64_t ref, const atomic_bool *stop,
                        struct viewer_profile *profile) {
    off_t off, end;
    if (!line_bounds(raw, ref, &off, &end)) return -1;
    struct viewer_profile_builder builder = {0};
    char buf[8192];
    while (off < end && builder.profile.count < VIEWER_MAX_TERMS) {
        if (atomic_load_explicit(stop, memory_order_relaxed)) return -1;
        size_t size = end - off < (off_t)sizeof(buf) ? (size_t)(end - off) : sizeof(buf);
        if (read_exact(raw->fd, buf, size, off) != 0) return -1;
        viewer_profile_feed(&builder, buf, size);
        off += (off_t)size;
    }
    *profile = viewer_profile_finish(&builder);
    return 0;
}
