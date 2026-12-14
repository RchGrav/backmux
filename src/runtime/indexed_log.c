#include "backmux/config.h"
#include "backmux/core.h"
#include "backmux/runtime_internal.h"
#include "backmux/platform.h"
#include "backmux/store.h"
#include "indexed_log.h"

static ssize_t read_at(int fd, void *buf, size_t size, off_t at) {
    ssize_t rc;
    do rc = pread(fd, buf, size, at); while (rc < 0 && errno == EINTR);
    return rc;
}

int backmux_indexed_log_open(struct backmux_indexed_log *reader, const char *path, off_t start) {
    *reader = (struct backmux_indexed_log){.log = -1, .index = -1, .next = start, .until = UINT64_MAX,
                                       .line_start = {true, true, true, true}};
    reader->index = backmux_output_index_open(path, false);
    if (reader->index < 0) return -1;
    reader->log = backmux_open_owned_file_no_symlink(path, NULL);
    if (reader->log >= 0) return 0;
    int error = errno;
    backmux_indexed_log_close(reader);
    errno = error;
    return -1;
}

void backmux_indexed_log_close(struct backmux_indexed_log *reader) {
    if (reader->masker) (void)backmux_secret_mask_stream_finish(reader->masker, -1);
    if (reader->log >= 0) close(reader->log);
    if (reader->index >= 0) close(reader->index);
    reader->log = reader->index = -1;
}

static int print_time(uint64_t time, int fd) {
    struct tm utc;
    time_t seconds = (time_t)(time / UINT64_C(1000000000));
    char date[32], fraction[16];
    if (!gmtime_r(&seconds, &utc) || !strftime(date, sizeof(date), "%Y-%m-%dT%H:%M:%S", &utc)) return -1;
    int n = snprintf(fraction, sizeof(fraction), ".%09uZ ", (unsigned)(time % UINT64_C(1000000000)));
    if (backmux_write_all(fd, date, strlen(date)) != 0) return -1;
    return backmux_write_all(fd, fraction, (size_t)n);
}

static bool include_time(const struct backmux_indexed_log *reader, uint64_t time) {
    bool bounded = reader->since != 0 || reader->until != UINT64_MAX;
    return (!bounded || time) && time >= reader->since && time <= reader->until;
}

static int print_data(struct backmux_indexed_log *reader, const char *buf, size_t n, unsigned stream, uint64_t time) {
    if (!n) return 0;
    if (reader->sink) {
        reader->stopped = !reader->sink(reader->sink_context, stream == BACKMUX_OUTPUT_STDERR,
                                        (const unsigned char *)buf, n);
        return reader->stopped ? -1 : 0;
    }
    int fd = reader->merged_fd > 0 ? reader->merged_fd : stream == BACKMUX_OUTPUT_STDERR ? STDERR_FILENO : STDOUT_FILENO;
    if (!reader->timestamps || !time) {
        reader->line_start[stream] = buf[n - 1] == '\n';
        return backmux_secret_mask_stream_write(reader->masker, fd, buf, n);
    }
    const char *last = buf + n;
    for (const char *p = buf; p < last;) {
        const char *nl = memchr(p, '\n', (size_t)(last - p));
        const char *next = nl ? nl + 1 : last;
        if (reader->line_start[stream]) {
            if (print_time(time, fd) != 0) return -1;
        }
        if (backmux_secret_mask_stream_write(reader->masker, fd, p, (size_t)(next - p)) != 0) return -1;
        reader->line_start[stream] = nl != NULL;
        p = next;
    }
    return 0;
}

int backmux_indexed_log_copy(const char *path, int out) {
    struct backmux_indexed_log reader;
    if (backmux_indexed_log_open(&reader, path, 0) != 0) return errno == ENOENT ? 1 : -1;
    reader.merged_fd = out;
    struct stat st;
    char buf[8192];
    int rc = fstat(reader.index, &st);
    off_t end = rc == 0 ? st.st_size - st.st_size % BACKMUX_OUTPUT_EVENT_SIZE : 0;
    for (off_t at = 0; rc == 0 && at < end;) {
        size_t count = end - at < (off_t)sizeof(buf) ? (size_t)(end - at) : sizeof(buf);
        ssize_t got = read_at(reader.index, buf, count, at);
        if (got <= 0) { errno = EIO; rc = -1; break; }
        rc = backmux_indexed_log_consume(&reader, buf, (size_t)got);
        at += got;
    }
    backmux_indexed_log_close(&reader);
    return rc;
}

static int print_span(struct backmux_indexed_log *reader, off_t end, unsigned stream, uint64_t time) {
    if (!include_time(reader, time)) {
        reader->next = end;
        reader->line_start[stream] = true;
        return 0;
    }
    char buf[8192];
    while (reader->next < end) {
        off_t remain = end - reader->next;
        size_t want = remain < (off_t)sizeof(buf) ? (size_t)remain : sizeof(buf);
        ssize_t n = read_at(reader->log, buf, want, reader->next);
        if (n == 0 && reader->sink) return errno = EIO, -1;
        if (n == 0) break;
        if (n < 0) return -1;
        if (print_data(reader, buf, (size_t)n, stream, time) != 0) return -1;
        reader->next += (off_t)n;
    }
    return 0;
}

static int print_compressed(struct backmux_indexed_log *reader, const struct backmux_output_event *event) {
    int rc = 0;
    if (!include_time(reader, event->time_ns)) reader->line_start[event->stream] = true;
    else {
        char buf[BACKMUX_OUTPUT_BLOCK_SIZE];
        size_t n = 0;
        if (backmux_output_read_compressed(reader->log, event, buf, &n) != 0 || reader->skip > n) return -1;
        rc = print_data(reader, buf + reader->skip, n - reader->skip, event->stream, event->time_ns);
    }
    reader->skip = 0;
    reader->next = (off_t)(event->offset + event->length);
    return rc;
}

int backmux_indexed_log_consume(struct backmux_indexed_log *reader, const char *data, size_t size) {
    while (size > 0) {
        size_t n = BACKMUX_OUTPUT_EVENT_SIZE - reader->pending;
        if (n > size) n = size;
        memcpy(reader->partial + reader->pending, data, n);
        reader->pending += n;
        data += n;
        size -= n;
        if (reader->pending < BACKMUX_OUTPUT_EVENT_SIZE) continue;
        reader->pending = 0;
        struct backmux_output_event entry;
        if (!backmux_output_event_decode(reader->partial, &entry)) {
            errno = EINVAL;
            return -1;
        }
        if (reader->sink && entry.offset + entry.length > (uint64_t)reader->limit) return errno = EIO, -1;
        if (reader->next < (off_t)entry.offset && print_span(reader, (off_t)entry.offset, 0, 0) != 0) return -1;
        off_t end = (off_t)(entry.offset + entry.length);
        if (reader->next < end &&
            (entry.compressed ? print_compressed(reader, &entry) : print_span(reader, end, entry.stream, entry.time_ns)) != 0)
            return -1;
    }
    return 0;
}

int backmux_indexed_log_drain_legacy(struct backmux_indexed_log *reader) {
    if (reader->compressed) return print_span(reader, reader->compressed_from, 0, 0);
    struct stat st;
    if (fstat(reader->log, &st) != 0) return -1;
    return print_span(reader, st.st_size, 0, 0);
}

struct tail_lines {
    long remaining;
    bool first;
};

static size_t count_from_end(struct tail_lines *tail, const char *bytes, size_t n) {
    while (n > 0) {
        char ch = bytes[--n];
        if (tail->first) {
            tail->first = false;
            if (ch == '\n') continue;
        }
        if (ch == '\n' && --tail->remaining == 0) return n + 1;
    }
    return 0;
}

static int find_raw_tail(struct backmux_indexed_log *reader, struct tail_lines *tail, off_t from, off_t end) {
    char buf[8192];
    while (end > from) {
        size_t n = end - from < (off_t)sizeof(buf) ? (size_t)(end - from) : sizeof(buf);
        end -= (off_t)n;
        if (read_at(reader->log, buf, n, end) != (ssize_t)n) return -1;
        size_t start = count_from_end(tail, buf, n);
        if (start) {
            reader->next = end + (off_t)start;
            return 1;
        }
    }
    return 0;
}

/* Find the byte or compressed block that contains the first requested line. */
int backmux_indexed_log_seek_tail(struct backmux_indexed_log *reader, long lines) {
    struct stat log, index;
    if (fstat(reader->log, &log) != 0 || fstat(reader->index, &index) != 0) return -1;
    struct tail_lines tail = {.remaining = lines, .first = true};
    off_t end = reader->compressed ? reader->compressed_from : log.st_size;
    off_t position = index.st_size - index.st_size % BACKMUX_OUTPUT_EVENT_SIZE;
    while (position > 0) {
        unsigned char wire[BACKMUX_OUTPUT_EVENT_SIZE];
        struct backmux_output_event event;
        position -= BACKMUX_OUTPUT_EVENT_SIZE;
        if (read_at(reader->index, wire, sizeof(wire), position) != (ssize_t)sizeof(wire) ||
            !backmux_output_event_decode(wire, &event)) {
            errno = EINVAL;
            return -1;
        }
        off_t from = (off_t)event.offset, through = (off_t)(event.offset + event.length);
        if (lines == 0) {
            if (through > end) end = through;
            break;
        }
        int found = find_raw_tail(reader, &tail, through, end);
        if (found) return found < 0 ? -1 : 0;
        if (event.compressed) {
            char decoded[BACKMUX_OUTPUT_BLOCK_SIZE];
            size_t n;
            if (backmux_output_read_compressed(reader->log, &event, decoded, &n) != 0) return -1;
            size_t skip = count_from_end(&tail, decoded, n);
            if (skip) {
                reader->next = from;
                reader->skip = skip;
                return 0;
            }
        } else {
            found = find_raw_tail(reader, &tail, from, through);
            if (found) return found < 0 ? -1 : 0;
        }
        end = from;
    }
    if (lines == 0) reader->next = end;
    else if (find_raw_tail(reader, &tail, 0, end) < 0) return -1;
    return 0;
}

/* The ordinary CLI follows the output index as it grows. A search can
 * make several passes, so pin the files and both ends for this request. */
struct bm_log_snapshot {
    int log, index;
    off_t index_size, log_size, legacy_end;
};

void bm_log_close(struct bm_log_snapshot *s) {
    if (!s) return;
    if (s->log >= 0) close(s->log);
    if (s->index >= 0) close(s->index);
    free(s);
}

static int open_snapshot(struct bm_log_snapshot *s, const struct backmux_run_record *r) {
    char boot[128];
    enum run_state state = backmux_eval_state(r, backmux_boot_id_or_null(boot));
    struct stat st;
    s->index = backmux_output_index_open(r->log_path, false);
    if (s->index >= 0) {
        if (fstat(s->index, &st) != 0) return errno;
        s->index_size = st.st_size - st.st_size % BACKMUX_OUTPUT_EVENT_SIZE;
    } else if (errno != ENOENT || r->recipe.compressed_output) {
        return errno == ENOENT ? EIO : errno;
    } else if (state == STATE_CREATED) {
        return 0;
    }
    s->log = backmux_open_owned_file_no_symlink(r->log_path, &st);
    if (s->log < 0) return errno;
    s->log_size = st.st_size;
    if (s->index < 0 || state != STATE_RUNNING) {
        s->legacy_end = r->recipe.compressed_output ? (off_t)r->log_start : st.st_size;
        if (s->legacy_end < 0 || s->legacy_end > s->log_size) return EINVAL;
    }
    return 0;
}

int bm_log_open(const char *directory, const char *id, struct bm_log_snapshot **out) {
    if (!out || !directory || !*directory || !backmux_valid_id(id)) return EINVAL;
    *out = NULL;
    char path[BACKMUX_PATH_MAX], expected[BACKMUX_PATH_MAX];
    if (backmux_checked_snprintf(expected, sizeof(expected), "%s/%s.log", directory, id) != 0) return ENAMETOOLONG;
    struct backmux_run_record r;
    if (backmux_load_record_by_id(directory, id, &r, path, sizeof(path)) != 0) return ENOENT;
    struct bm_log_snapshot *s = NULL;
    int error = ENOENT;
    if (r.has_log && !strcmp(r.id, id) && !strcmp(expected, r.log_path)) {
        s = calloc(1, sizeof(*s));
        if (s) {
            s->log = s->index = -1;
            error = open_snapshot(s, &r);
        } else error = ENOMEM;
    }
    backmux_free_run_record(&r);
    if (error) bm_log_close(s);
    else *out = s;
    return error;
}

int bm_log_visit(const struct bm_log_snapshot *s, bm_log_sink sink, void *ctx) {
    if (!s || !sink) return EINVAL;
    struct backmux_indexed_log reader = {
        .log = s->log, .index = s->index, .until = UINT64_MAX, .limit = s->log_size,
        .sink = sink, .sink_context = ctx,
    };
    char block[BACKMUX_OUTPUT_EVENT_SIZE * 512];
    for (off_t offset = 0; offset < s->index_size;) {
        off_t left = s->index_size - offset;
        size_t want = left < (off_t)sizeof(block) ? (size_t)left : sizeof(block);
        ssize_t n = read_at(s->index, block, want, offset);
        if (n <= 0) return n < 0 ? errno : EIO;
        if (backmux_indexed_log_consume(&reader, block, (size_t)n) != 0) return reader.stopped ? 0 : errno;
        offset += n;
    }
    if (print_span(&reader, s->legacy_end, 0, 0) != 0 && !reader.stopped) return errno;
    return 0;
}
