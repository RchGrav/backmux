#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/core.h"
#include "backmux/recording.h"
#include "archive.h"

static int read_at(void *ctx, uint64_t offset, void *data, size_t len) {
    int fd = *(int *)ctx;
    char *p = data;
    while (len) {
        if (offset > INT64_MAX) return -1;
        ssize_t n = pread(fd, p, len, (off_t)offset);
        if (n < 0 && errno == EINTR) continue;
        if (n <= 0) return -1;
        p += n;
        len -= (size_t)n;
        offset += (uint64_t)n;
    }
    return 0;
}

static int archive_size(void *ctx, uint64_t *size) {
    struct stat st;
    if (fstat(*(int *)ctx, &st) != 0) return -1;
    *size = (uint64_t)st.st_size;
    return 0;
}

static int read_only(void *ctx, const void *data, size_t len, uint64_t *offset) {
    (void)ctx;
    (void)data;
    (void)len;
    (void)offset;
    return -1;
}

static int noop(void *ctx) {
    (void)ctx;
    return 0;
}

static int io_read(void *ctx, uint64_t offset, void *data, size_t len) {
    const struct backmux_recording_io *io = ctx;
    return io->read_at(io->ctx, BACKMUX_RECORDING_RUNS, offset, data, len);
}

static int io_size(void *ctx, uint64_t *size) {
    const struct backmux_recording_io *io = ctx;
    return io->size(io->ctx, BACKMUX_RECORDING_RUNS, size);
}

th_reader *backmux_archive_open_io(const struct backmux_recording_io *io) {
    th_reader *reader = NULL;
    th_io calls = {.ctx = (void *)io, .read_at = io_read, .size = io_size, .append = read_only, .flush = noop, .sync = noop};
    return th_reader_open(&reader, &calls) == TH_OK ? reader : NULL;
}

/* The fd lives in the caller's reader state until th_reader_close. */
th_reader *viewer_open_archive(const char *log_path, int *fd) {
    char path[BACKMUX_PATH_MAX];
    size_t len = strlen(log_path);
    *fd = -1;
    if (len < 5 || strcmp(log_path + len - 4, ".log") ||
        backmux_checked_snprintf(path, sizeof(path), "%.*s.runs", (int)(len - 4), log_path) != 0) return NULL;
    return viewer_open_archive_file(path, fd);
}

th_reader *viewer_open_archive_file(const char *path, int *fd) {
    *fd = open(path, O_RDONLY | O_NONBLOCK | O_CLOEXEC | O_NOFOLLOW);
    if (*fd < 0) return NULL;
    struct stat st;
    th_reader *reader = NULL;
    th_io io = {.ctx = fd, .read_at = read_at, .size = archive_size, .append = read_only, .flush = noop, .sync = noop};
    int error = EINVAL;
    if (fstat(*fd, &st) != 0) error = errno;
    else if (S_ISREG(st.st_mode)) {
        th_status status = th_reader_open(&reader, &io);
        if (status == TH_OK) return reader;
        if (status == TH_ERR_UNSUPPORTED) error = EPROTONOSUPPORT;
        else if (status == TH_ERR_IO) error = EIO;
    }
    close(*fd);
    errno = error;
    *fd = -1;
    return NULL;
}
