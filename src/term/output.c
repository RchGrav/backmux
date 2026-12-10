/* Store output with a byte-range index for stream and observation time. */
#include "backmux/config.h"
#include "backmux/core.h"
#include "backmux/output.h"
#include "backmux/term.h"
#include "th.h"

#define COMPRESSED_FLAG UINT32_C(0x80000000)
#define COMPRESSED_CAP (BACKMUX_OUTPUT_BLOCK_SIZE + 256u)

static uint64_t unpack(const unsigned char *bytes, size_t count) {
    uint64_t value = 0;
    for (size_t i = 0; i < count; i++) value |= (uint64_t)bytes[i] << (8 * i);
    return value;
}

static void pack(unsigned char *bytes, size_t count, uint64_t value) {
    for (size_t i = 0; i < count; i++) bytes[i] = (unsigned char)(value >> (8 * i));
}

bool backmux_output_event_decode(const unsigned char bytes[BACKMUX_OUTPUT_EVENT_SIZE],
                              struct backmux_output_event *event) {
    event->offset = unpack(bytes, 8);
    event->time_ns = unpack(bytes + 8, 8);
    event->length = (uint32_t)unpack(bytes + 16, 4);
    uint32_t stream = (uint32_t)unpack(bytes + 20, 4);
    event->compressed = (stream & COMPRESSED_FLAG) != 0;
    event->stream = stream & ~COMPRESSED_FLAG;
    return event->offset <= (uint64_t)INT64_MAX - event->length && event->length > 0 &&
           event->stream >= BACKMUX_OUTPUT_STDOUT && event->stream <= BACKMUX_OUTPUT_TERMINAL &&
           (!event->compressed || event->length <= COMPRESSED_CAP);
}

int backmux_output_index_path(const char *log, char *out, size_t n) {
    size_t len = strlen(log);
    if (len < 4 || strcmp(log + len - 4, ".log") ||
        backmux_checked_snprintf(out, n, "%.*s.output", (int)(len - 4), log) != 0) {
        errno = EINVAL;
        return -1;
    }
    return 0;
}

int backmux_output_index_open(const char *log, bool write) {
    char path[BACKMUX_PATH_MAX];
    if (backmux_output_index_path(log, path, sizeof(path)) != 0) return -1;
    if (!write) return backmux_open_owned_file_no_symlink(path, NULL);
    int fd = backmux_open_append_no_symlink(path);
    if (fd < 0) return -1;
    struct stat st;
    if (fstat(fd, &st) == 0 && S_ISREG(st.st_mode) &&
        (!(st.st_size % BACKMUX_OUTPUT_EVENT_SIZE) ||
         ftruncate(fd, st.st_size - st.st_size % BACKMUX_OUTPUT_EVENT_SIZE) == 0))
        return fd;
    int error = errno ? errno : EINVAL;
    close(fd);
    errno = error;
    return -1;
}

int backmux_output_index_append(int fd, uint64_t offset, uint32_t stream, uint32_t length) {
    struct timespec now;
    uint64_t time = clock_gettime(CLOCK_REALTIME, &now) == 0 ?
                    (uint64_t)now.tv_sec * UINT64_C(1000000000) + (uint64_t)now.tv_nsec : 0;
    unsigned char bytes[BACKMUX_OUTPUT_EVENT_SIZE];
    pack(bytes, 8, offset);
    pack(bytes + 8, 8, time);
    pack(bytes + 16, 4, length);
    pack(bytes + 20, 4, stream);
    return backmux_write_all(fd, bytes, sizeof(bytes));
}

int backmux_output_index_for_writer(const char *path, int log) {
    int fd = backmux_output_index_open(path, true);
    if (fd < 0) return -1;
    struct stat owner, index;
    if (fstat(log, &owner) == 0 && fstat(fd, &index) == 0 &&
        (owner.st_uid == index.st_uid || fchown(fd, owner.st_uid, owner.st_gid) == 0))
        return fd;
    int error = errno;
    close(fd);
    errno = error;
    return -1;
}

/* The broker holds a shared index lock while it publishes output. A new
 * launch can trim an unpublished suffix once no broker holds that lock. */
off_t backmux_output_resume(const char *path, int log, off_t compressed_from) {
    if (compressed_from < 0) return lseek(log, 0, SEEK_END);
    int index = backmux_output_index_open(path, false);
    if (index < 0) return lseek(log, 0, SEEK_END);
    bool locked = flock(index, LOCK_EX | LOCK_NB) == 0;
    off_t end = lseek(log, 0, SEEK_END);
    struct stat st;
    if (locked && end > compressed_from && fstat(index, &st) == 0) {
        off_t complete = st.st_size - st.st_size % BACKMUX_OUTPUT_EVENT_SIZE;
        off_t published = compressed_from;
        if (complete > 0) {
            unsigned char bytes[BACKMUX_OUTPUT_EVENT_SIZE];
            struct backmux_output_event last;
            if (pread(index, bytes, sizeof(bytes), complete - sizeof(bytes)) != (ssize_t)sizeof(bytes) ||
                !backmux_output_event_decode(bytes, &last)) published = end;
            else if ((off_t)(last.offset + last.length) > published)
                published = (off_t)(last.offset + last.length);
        }
        if (published < end && ftruncate(log, published) == 0) end = published;
    }
    close(index);
    return end;
}

int backmux_output_write_compressed(int log, int index, uint64_t *offset, uint32_t stream, const char *bytes, size_t size) {
    char packed[COMPRESSED_CAP];
    size_t len = 0;
    if (!size || size > BACKMUX_OUTPUT_BLOCK_SIZE || *offset > (uint64_t)INT64_MAX - sizeof(packed) ||
        th_compress_output(bytes, size, packed, sizeof(packed), &len) != TH_OK) {
        errno = EIO;
        return -1;
    }
    off_t index_end = lseek(index, 0, SEEK_END);
    if (index_end < 0) return -1;
    if (backmux_write_all(log, packed, len) != 0 ||
        backmux_output_index_append(index, *offset, stream | COMPRESSED_FLAG, (uint32_t)len) != 0) {
        int error = errno;
        if (ftruncate(log, (off_t)*offset) != 0) *offset = UINT64_MAX;
        if (ftruncate(index, index_end) != 0) *offset = UINT64_MAX;
        errno = error;
        return -1;
    }
    *offset += len;
    return 0;
}

int backmux_output_read_compressed(int fd, const struct backmux_output_event *event, char bytes[BACKMUX_OUTPUT_BLOCK_SIZE], size_t *size) {
    char packed[COMPRESSED_CAP];
    if (!event->compressed || !event->length || event->length > sizeof(packed)) {
        errno = EINVAL;
        return -1;
    }
    size_t have = 0;
    while (have < event->length) {
        ssize_t n = pread(fd, packed + have, event->length - have, (off_t)(event->offset + have));
        if (n < 0 && errno == EINTR) continue;
        if (n < 0) return -1;
        if (n == 0) { errno = EIO; return -1; }
        have += (size_t)n;
    }
    if (th_decompress_output(packed, have, bytes, BACKMUX_OUTPUT_BLOCK_SIZE, size) == TH_OK && *size) return 0;
    errno = EINVAL;
    return -1;
}
