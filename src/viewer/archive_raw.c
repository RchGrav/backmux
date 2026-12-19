/* Index newline-delimited process output in memory.
 * Search workers share line offsets. Each worker owns only a read buffer. */
#include "backmux/config.h"
#include "backmux/core.h"
#include "archive.h"
#include "backmux/output.h"

struct archive_block {
    struct backmux_output_event event;
    off_t start;
};

static int read_exact(int fd, char *buf, size_t size, off_t off);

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

int archive_raw_open(struct archive_raw *raw, const char *path, bool indexed) {
    *raw = (struct archive_raw){.fd = backmux_open_owned_file_no_symlink(path, NULL)};
    raw->index = indexed ? backmux_output_index_open(path, false) : -1;
    return raw->fd < 0 || (indexed && raw->index < 0) ? -1 : 0;
}

void archive_raw_close(struct archive_raw *raw) {
    if (raw->fd >= 0) close(raw->fd);
    if (raw->index >= 0) close(raw->index);
    free(raw->blocks);
    free(raw->starts);
}

/* Uncompressed positions are local to the viewer. Retain only offsets
 * into existing log blocks, and decode requested blocks on demand. */
static int index_blocks(struct archive_raw *raw, off_t *end) {
    struct stat st;
    if (fstat(raw->index, &st)) return -1;
    size_t count = st.st_size / BACKMUX_OUTPUT_EVENT_SIZE;
    if (count < raw->nblocks) raw->nblocks = raw->count = raw->through = 0;
    if (count > raw->capacity) {
        if (count > SIZE_MAX / sizeof(*raw->blocks) / 2) return -1;
        struct archive_block *b = realloc(raw->blocks, 2 * count * sizeof(*b));
        if (!b) return -1;
        raw->blocks = b;
        raw->capacity = 2 * count;
    }
    *end = raw->through;
    for (; raw->nblocks < count; raw->nblocks++) {
        unsigned char bytes[BACKMUX_OUTPUT_EVENT_SIZE];
        struct archive_block *b = &raw->blocks[raw->nblocks];
        if (read_exact(raw->index, (char *)bytes, sizeof(bytes), raw->nblocks * sizeof(bytes)) ||
            !backmux_output_event_decode(bytes, &b->event)) return -1;
        b->start = *end;
        char buf[BACKMUX_OUTPUT_BLOCK_SIZE];
        size_t len = b->event.length;
        if (b->event.compressed && backmux_output_read_compressed(raw->fd, &b->event, buf, &len)) return -1;
        if (len > (size_t)(INT64_MAX - *end)) return -1;
        *end += (off_t)len;
    }
    return 0;
}

static size_t block_after(const struct archive_raw *raw, off_t at) {
    size_t lo = 0, hi = raw->nblocks;
    while (lo < hi) {
        size_t mid = lo + (hi - lo) / 2;
        if (raw->blocks[mid].start <= at) lo = mid + 1;
        else hi = mid;
    }
    return lo;
}

uint64_t archive_raw_time(const struct archive_raw *raw, uint64_t ref) {
    if (!ref || ref > raw->count) return 0;
    size_t next = block_after(raw, raw->starts[ref - 1]);
    return next ? raw->blocks[next - 1].event.time_ns : 0;
}

static int read_output(const struct archive_raw *raw, char *dst, size_t len, off_t at) {
    if (raw->index < 0) return read_exact(raw->fd, dst, len, at);
    size_t lo = block_after(raw, at);
    if (!lo) return -1;
    for (size_t i = lo - 1; len && i < raw->nblocks; i++) {
        const struct archive_block *b = &raw->blocks[i];
        size_t skip = (size_t)(at - b->start), n = b->event.length;
        char buf[BACKMUX_OUTPUT_BLOCK_SIZE];
        if (b->event.compressed && backmux_output_read_compressed(raw->fd, &b->event, buf, &n)) return -1;
        if (n < skip) return -1;
        n = n - skip < len ? n - skip : len;
        if (b->event.compressed) memcpy(dst, buf + skip, n);
        else if (read_exact(raw->fd, dst, n, b->event.offset + skip)) return -1;
        at += (off_t)n;
        len -= n;
        dst += n;
    }
    return len ? -1 : 0;
}

int archive_raw_refresh(struct archive_raw *raw, uint64_t *first, uint64_t *last) {
    struct stat st;
    if (fstat(raw->fd, &st) != 0) return -1;
    if (raw->index >= 0 && index_blocks(raw, &st.st_size)) return -1;
    if (st.st_size < raw->through) raw->through = 0, raw->count = 0;
    if (!raw->count && add_line(raw, 0) != 0) return -1;
    char buf[32768];
    while (raw->through < st.st_size) {
        off_t remain = st.st_size - raw->through;
        size_t want = remain < (off_t)sizeof(buf) ? (size_t)remain : sizeof(buf);
        size_t n = want;
        if (read_output(raw, buf, n, raw->through)) return -1;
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
    if (read_output(raw, buffer, size, off) != 0) return -1;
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
        if (read_output(raw, buf + have, want, off) != 0) return -1;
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
        if (read_output(raw, buf, size, off) != 0) return -1;
        viewer_profile_feed(&builder, buf, size);
        off += (off_t)size;
    }
    *profile = viewer_profile_finish(&builder);
    return 0;
}
